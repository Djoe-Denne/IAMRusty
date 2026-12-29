"""Offline admission, restoration and cleanup boundaries of the hosted parent."""
from contextlib import nullcontext
import copy
import json
import re
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import zipfile

CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import binaries as b
import campaign as c
import image_input as i
import runtime as r
import browser as browser_profile
import yaml

SHA, SDK, H = "a" * 40, "b" * 40, "c" * 40


class EnvoyIngressTests(unittest.TestCase):
    def test_enterprise_callbacks_require_an_exact_registered_get(self):
        config = yaml.safe_load((CI / "config/envoy.yaml").read_text(encoding="utf-8"))
        routes = c.recovery_mesh.routes(config, "ci_browser")

        def admitted(method, path):
            for route in routes:
                match = route["match"]
                if "safe_regex" in match:
                    if not re.fullmatch(match["safe_regex"]["regex"], path):
                        continue
                elif not (path == match.get("path") or "prefix" in match and path.startswith(match["prefix"])):
                    continue
                if any(h["name"] == ":method" and h["string_match"].get("exact") != method
                       for h in match.get("headers", [])):
                    continue
                return (route.get("route", {}).get("cluster") == "iam"
                        and route.get("typed_per_filter_config", {}).get("envoy.filters.http.ext_authz", {}).get("disabled") is True)
            return False

        for action in ("callback", "test-callback", "signup-callback"):
            for slug in ("orion", "nova", "lyra", "vega", "altair"):
                path = f"/iam/api/auth/{slug}/{action}"
                self.assertTrue(admitted("GET", path), path)
                for method in ("HEAD", "POST", "PUT"):
                    self.assertFalse(admitted(method, path))
                self.assertFalse(admitted("GET", path + "/another"))
            self.assertFalse(admitted("GET", f"/iam/api/auth/unknown/{action}"))

    def test_gateway_supplies_the_transport_peer_without_trusting_incoming_hops(self):
        config = yaml.safe_load((CI / "config/envoy.yaml").read_text(encoding="utf-8"))
        listener, = (item for item in config["static_resources"]["listeners"] if item["name"] == "ci_browser")
        chain, = listener["filter_chains"]
        manager, = chain["filters"]
        hcm = manager["typed_config"]
        self.assertIs(hcm.get("use_remote_address"), True)
        self.assertEqual(hcm.get("xff_num_trusted_hops"), 0)
        self.assertIs(hcm.get("skip_xff_append"), False)


class OAuthForwardTests(unittest.TestCase):
    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        root = Path(private.name)
        (root / "private").mkdir()
        self.log = root / "private/forward-18443.log"
        self.log.write_bytes(b"private-sentinel\nerror: lost connection to pod\n")
        runtime = Mock(directory=root)
        runtime.state = dict(completed_cases=["auth-envoy-san-restored", "edge-request-limits"],
                             restoration="PASS", edge_identity=["uid", "envoy", 0, "web", 0])
        self.parent = c.Campaign(runtime)
        self.parent.identity = Mock(return_value=tuple(runtime.state["edge_identity"]))
        self.parent.ingress = Mock()
        self.parent.ingress.poll.return_value = 1
        self.parent.forward = Mock()
        self.parent.forward.return_value.poll.return_value = None
        self.parent.http = Mock(return_value=(200, b"fixture"))
        self.parent.scenario = Mock()

    def test_only_a_proven_lost_forward_can_be_replaced_before_oauth(self):
        self.parent.prepare_oauth_forward()
        self.parent.forward.assert_called_once_with("envoy", 18443, 10000, phase="oauth")
        self.parent.http.assert_called_once_with("https://127.0.0.1:18443/login")
        self.assertEqual(self.parent.state["oauth_forward"], "replaced_lost_tunnel")
        self.assertNotIn("private-sentinel", json.dumps(self.parent.state))
        self.parent.scenario.assert_not_called()
        with self.assertRaises(b.Refused):
            self.parent.prepare_oauth_forward()
        self.assertEqual(self.parent.forward.call_count, 1)

    def live_ingress(self):
        child = self.parent.ingress
        child.pid = 781
        child.poll.return_value = None
        child.wait.return_value = -c.signal.SIGTERM
        self.parent.state["processes"] = [
            {"purpose": "port-forward-18443", "pid": child.pid, "uid": 1000, "start": 111},
        ]
        return child

    def test_oauth_uses_a_fresh_forward_even_when_the_old_child_still_looks_alive(self):
        old = self.live_ingress()
        with patch.object(c, "same", return_value={"ppid": c.os.getpid(), "zombie": False}) as verify:
            self.parent.prepare_oauth_forward()
        verify.assert_called_once_with(self.parent.state["processes"][0])
        old.terminate.assert_called_once_with()
        old.wait.assert_called_once_with(timeout=5)
        self.parent.forward.assert_called_once_with("envoy", 18443, 10000, phase="oauth")
        self.parent.http.assert_called_once_with("https://127.0.0.1:18443/login")
        self.assertIs(self.parent.ingress, self.parent.forward.return_value)
        self.assertEqual(self.parent.state["oauth_forward"], "fresh_after_ingress")

    def test_no_signal_or_rebind_without_a_unique_owned_child(self):
        old = self.live_ingress()
        for observed in (None, {"ppid": c.os.getpid() + 1, "zombie": False}):
            with self.subTest(observed=observed), patch.object(c, "same", return_value=observed):
                with self.assertRaisesRegex(b.Refused, "E2E_FORWARD_OWNERSHIP"):
                    self.parent.prepare_oauth_forward()
        self.parent.state["processes"] *= 2
        with self.assertRaisesRegex(b.Refused, "E2E_FORWARD_OWNERSHIP"):
            self.parent.prepare_oauth_forward()
        old.terminate.assert_not_called()
        self.parent.forward.assert_not_called()

    def test_unconfirmed_stop_does_not_open_a_second_forward(self):
        old = self.live_ingress()
        old.wait.side_effect = c.subprocess.TimeoutExpired("kubectl", 5)
        with patch.object(c, "same", return_value={"ppid": c.os.getpid(), "zombie": False}):
            with self.assertRaisesRegex(b.Refused, "E2E_FORWARD_STOP_TIMEOUT"):
                self.parent.prepare_oauth_forward()
        self.parent.forward.assert_not_called()

    def test_foreign_pid_or_different_purpose_is_never_signalled(self):
        old = self.live_ingress()
        receipt, = self.parent.state["processes"]
        for change in ({"pid": old.pid + 1}, {"purpose": "port-forward-19901"}):
            self.parent.state["processes"] = [receipt | change]
            with self.subTest(change=change), patch.object(c, "same") as verify:
                with self.assertRaisesRegex(b.Refused, "E2E_FORWARD_OWNERSHIP"):
                    self.parent.prepare_oauth_forward()
                verify.assert_not_called()
        old.terminate.assert_not_called()
        self.parent.forward.assert_not_called()

    def test_loss_during_handoff_requires_the_terminal_diagnostic(self):
        old = self.live_ingress()
        old.wait.return_value = 1
        with patch.object(c, "same", return_value={"ppid": c.os.getpid(), "zombie": False}):
            self.parent.prepare_oauth_forward()
        self.assertEqual(self.parent.state["oauth_forward"], "replaced_lost_tunnel")
        self.assertEqual(self.parent.forward.call_count, 1)

    def test_unknown_exit_missing_restoration_and_replaced_edge_are_not_recovered(self):
        for condition in ("exit", "cause", "restoration", "identity", "replay"):
            with self.subTest(condition=condition):
                self.parent.ingress.poll.return_value = -15 if condition == "exit" else 1
                self.log.write_bytes(b"foreign failure" if condition == "cause" else b"error: lost connection to pod\n")
                state = self.parent.state
                state.pop("oauth_forward", None)
                state["restoration"] = "PENDING" if condition == "restoration" else "PASS"
                self.parent.identity.return_value = ("other",) if condition == "identity" else tuple(state["edge_identity"])
                if condition == "replay":
                    state["completed_cases"].append("auth-oauth-browser")
                with self.assertRaises(b.Refused):
                    self.parent.prepare_oauth_forward()
                self.parent.forward.assert_not_called()

    def test_replacement_does_not_mask_an_unhealthy_service(self):
        self.parent.http.return_value = (503, b"private-sentinel")
        with self.assertRaisesRegex(b.Refused, "E2E_OAUTH_ENTRY_UNAVAILABLE"):
            self.parent.prepare_oauth_forward()
        self.parent.scenario.assert_not_called()

    def test_incomplete_ingress_or_existing_oauth_attempt_prevents_replacement(self):
        cases = self.parent.state["completed_cases"]
        cases.remove("edge-request-limits")
        with self.assertRaisesRegex(b.Refused, "E2E_OAUTH_FORWARD_ORDER"):
            self.parent.prepare_oauth_forward()
        cases.append("edge-request-limits")
        marker = self.parent.root / "private/cases/auth-oauth-browser.attempt"
        marker.parent.mkdir()
        marker.touch()
        with self.assertRaisesRegex(b.Refused, "E2E_OAUTH_FORWARD_ORDER"):
            self.parent.prepare_oauth_forward()
        self.parent.forward.assert_not_called()

    def test_replacement_must_prove_its_own_bind_before_connecting(self):
        parent = self.parent
        parent.pod = Mock(return_value={"metadata": {"uid": "uid", "name": "edge"}})
        parent.state.update(tools={"kubectl": {"path": "kubectl"}}, kubeconfig="fixture", cluster="run")
        child = Mock()
        child.poll.return_value = None

        def launch(_args, *, stdout, **_kwargs):
            stdout.write(binding)
            return child

        binding = b"Forwarding from 127.0.0.1:18443 -> 9999\n"
        with patch.object(c.subprocess, "Popen", side_effect=launch), \
                patch.object(c.socket, "create_connection") as connect, \
                patch.object(c.time, "sleep"), \
                patch.object(c.time, "monotonic", side_effect=[0, 1, 21, 22, 23]):
            with self.assertRaisesRegex(b.Refused, "E2E_FORWARD_TIMEOUT"):
                c.Campaign.forward(parent, "envoy", 18443, 10000, phase="oauth")
            connect.assert_not_called()
            (parent.root / "private/forward-18443-oauth.log").unlink()
            binding = b"Forwarding from 127.0.0.1:18443 -> 10000\n"
            self.assertIs(c.Campaign.forward(parent, "envoy", 18443, 10000, phase="oauth"), child)
            connect.assert_called_once_with(("127.0.0.1", 18443), timeout=0.3)
            parent.r.track_process.assert_called_with(child, "port-forward-18443-oauth")


class SanResponseTests(unittest.TestCase):
    def test_editor_observation_accepts_only_status_and_fixed_boolean_flags(self):
        run = "a" * 32
        case = c.evidence.CUSTODY_CASE
        observation = dict(status=403, empty=True, no_store=True, tokenless=False, content_free=True)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.editor.json"
            for change in ({}, {"run_id": "stale"}, {"status": True}, {"empty": 1},
                           {"tokenless": "false"}, {"body": "private"}, {"content_free": 1}):
                path.write_text(json.dumps(dict(case=case, run_id=run) | observation | change))
                self.assertEqual(c.read_editor_observation(path, run, case), None if change else observation)

    def test_only_run_bound_closed_response_data_is_retained(self):
        run = "a" * 32
        case = "auth-envoy-san-good"
        receipt = {"run_id": run, "case": case, "status": 503, "error": "oauth_transaction_unavailable"}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.san.json"
            path.write_text(json.dumps(receipt), encoding="utf-8")
            self.assertEqual(c.read_san_response(path, run, case),
                             {"status": 503, "error": "oauth_transaction_unavailable"})
            for delta in ({"run_id": "b" * 32}, {"case": "auth-envoy-san-bad"}, {"status": False},
                          {"status": 600}, {"error": "arbitrary"}, {"location": "not-allowed"}):
                with self.subTest(delta=delta):
                    path.write_text(json.dumps(receipt | delta), encoding="utf-8")
                    self.assertIsNone(c.read_san_response(path, run, case))

    def test_factor_logout_receipt_contains_only_typed_response_metadata(self):
        run = "a" * 32
        case = "auth-browser-totp"
        observation = {"status": 503, "duration_ms": 203, "no_store": True, "sets_cookie": False}
        receipt = {"run_id": run, "case": case} | observation
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.factor-logout.json"
            path.write_text(json.dumps(receipt), encoding="utf-8")
            self.assertEqual(c.read_factor_logout_response(path, run, case), observation)
            for delta in ({"run_id": "b" * 32}, {"case": "auth-browser-logout"}, {"status": True},
                          {"duration_ms": 30_001}, {"no_store": "true"}, {"sets_cookie": 0},
                          {"cookie": "not-allowed"}, {"body": "not-allowed"}):
                with self.subTest(delta=delta):
                    path.write_text(json.dumps(receipt | delta), encoding="utf-8")
                    self.assertIsNone(c.read_factor_logout_response(path, run, case))

    def test_cutoff_observation_separates_late_delivery_from_a_wrong_refusal(self):
        run = "a" * 32
        case = c.BROWSER_RECOVERY_CASE
        observation = dict(status=403, confirmation_ms=402, probe_start_ms=4001, probe_end_ms=5102,
                           valid_proof=True, edge_refused=True)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.cutoff.json"
            for change in ({}, {"status": 503, "probe_end_ms": 4030, "edge_refused": False}):
                path.write_text(json.dumps(dict(run_id=run, case=case) | observation | change), encoding="utf-8")
                self.assertEqual(c.read_cutoff_observation(path, run, case), observation | change)
            for change in ({"run_id": "b" * 32}, {"status": False}, {"body": "unexpected"},
                           {"confirmation_ms": -1}, {"probe_start_ms": True}, {"probe_end_ms": 55_001},
                           {"probe_end_ms": 3999}, {"confirmation_ms": 4002}, {"edge_refused": 1},
                           {"valid_proof": 0}):
                path.write_text(json.dumps(dict(run_id=run, case=case) | observation | change), encoding="utf-8")
                self.assertIsNone(c.read_cutoff_observation(path, run, case))

    def test_failed_activation_only_publishes_the_current_childs_account_status(self):
        self._check_child_status("auth-browser-totp", "existing-session-survives-activation",
                                 "activation-account", "activation_account_status")

    def test_failed_custody_only_publishes_the_current_childs_invalid_status(self):
        self._check_child_status(c.evidence.CUSTODY_CASE, "distinct-current-and-history",
                                 "custody", "custody_invalid_status", passed=True)

    def _check_child_status(self, case, check, suffix, field, passed=False):
        run = "a" * 32
        summary = dict(version=1, run_id=run, phase="HTTP", cases=[case], expected=1,
                       started=1, completed=0, iterations=1, requests=28,
                       checks={check: dict(passes=int(passed), fails=int(not passed))})
        for delta in ({}, {"run_id": "b" * 32}, {"case": "iam-health"}, {"body": "private"},
                      {"status": True}, {"status": 600}):
            with self.subTest(delta=delta), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                output = root / "private/cases" / case
                (output / "private").mkdir(parents=True)
                (output / "private/summary.json").write_text(json.dumps(summary))
                receipt = {"run_id": run, "case": case, "status": 503} | delta
                (output / f"private/summary.json.{suffix}.json").write_text(json.dumps(receipt))
                state = dict(run_id=run, tools=dict(k6=dict(path="/unexecuted/k6", sha256="tool")),
                             completed_cases=[], process_evidence={})
                parent = c.Campaign(Mock(directory=root, state=state))
                parent.public.mkdir()
                child = Mock(code=99, cleanup=True)
                child.execute.return_value = 99
                with patch.object(c, "new_output", return_value=output), patch.object(c, "Child", return_value=child), \
                     patch("custody_lab.failure_observation", return_value="enterprise|backup|passed"), \
                     patch.object(c, "sha", side_effect=lambda path: b.sha(path) if Path(path) == c.evidence.CATALOG_PATH else "tool"):
                    with self.assertRaises(c.evidence.EvidenceError):
                        parent.scenario(case, browser_account={})
                process = json.loads((parent.public / "processes.json").read_text())[case]
                self.assertEqual(process["failed_summary"], summary)
                self.assertEqual(process.get(field), None if delta else 503)
                self.assertFalse((parent.public / "cases").exists())


def provenance():
    return dict(schema="aiforall.k6-images/v1", target_sha=SHA, harness_sha=H, sdk_sha=SDK,
                cargo_profile="dev", instrumentation="none", qualification="PACKAGING_AND_ABI_ONLY_NOT_E2E",
                archive_sha256="d" * 64, roles={role: dict(image_id="sha256:" + str(index + 1) * 64,
                     tag=f"local/k6-{role}:k6-123-1", abi=dict(resolution="PASS", paths=i.runtime_paths(role)),
                    manifest=dict(source_sha=SHA, sdk_sha=SDK, instrumentation="none", role=role))
                    for index, role in enumerate(b.ROLES)})


class ImageAdmissionTests(unittest.TestCase):
    def test_saved_images_are_not_mistaken_for_e2e_qualification(self):
        value = provenance()
        cleanup = dict(schema="aiforall.k6-packaging-cleanup/v1", status="PASS", owned_running=0)
        self.assertEqual(i.provenance(value, cleanup, SHA, H), value)
        for field, invalid in (("target_sha", H), ("harness_sha", SHA), ("instrumentation", "llvm"),
                               ("cargo_profile", "release"), ("qualification", "E2E_PASS")):
            with self.subTest(field=field), self.assertRaises(b.Refused):
                i.provenance({**value, field: invalid}, cleanup, SHA, H)
        for invalid in (True, 1, None):
            with self.assertRaises(b.Refused):
                i.provenance(value, {**cleanup, "owned_running": invalid}, SHA, H)
        without_companions = copy.deepcopy(value)
        del without_companions["roles"]["recovery"]
        with self.assertRaisesRegex(b.Refused, "IMAGE_ROLES"):
            i.provenance(without_companions, cleanup, SHA, H)

    def test_exact_abi_paths_and_binary_provenance_required(self):
        cleanup = dict(schema="aiforall.k6-packaging-cleanup/v1", status="PASS", owned_running=0)
        for field, invalid in (("tag", "foreign:latest"), ("image_id", "latest"),
                               ("abi", dict(resolution="PASS", paths=["/app/iam-service"])),
                               ("manifest", dict(source_sha=H, sdk_sha=SDK, instrumentation="none", role="iam"))):
            value = provenance()
            value["roles"]["iam"][field] = invalid
            with self.assertRaises(b.Refused):
                i.provenance(value, cleanup, SHA, H)

    def test_manual_success_same_repository_attempt_only(self):
        run = dict(id=123, run_attempt=1, workflow_id=456, path=".github/workflows/k6-images.yml",
                   event="workflow_dispatch", head_branch="master", status="completed", conclusion="success",
                   repository=dict(id=789, full_name="o/r"), head_repository=dict(id=789, full_name="o/r"))
        i.admit(run, 456, "o/r", 789, 123, 1)
        for changes in (dict(event="push"), dict(head_branch="feature"), dict(conclusion="failure"),
                        dict(run_attempt=2), dict(workflow_id=999), dict(head_repository=dict(id=111, full_name="fork/r"))):
            with self.assertRaises(b.Refused):
                i.admit({**run, **changes}, 456, "o/r", 789, 123, 1)

    def test_pr_local_packaging_cannot_admit_a_different_target_or_attempt(self):
        repo, ref = "o/r", "refs/heads/master"
        env = dict(GITHUB_ACTIONS="true", GITHUB_JOB="e2e", GITHUB_EVENT_NAME="issue_comment",
                   GITHUB_REPOSITORY=repo, GITHUB_REF=ref, GITHUB_SHA=H, RUNNER_ENVIRONMENT="github-hosted",
                   GITHUB_WORKFLOW_REF=f"{repo}/.github/workflows/k6-e2e-pr.yml@{ref}",
                   K6_PR_MODE="true", K6_PR_TARGET_SHA=SHA, GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source = root / "packaged"
            source.mkdir()
            archive = source / "images.tar.gz"
            archive.write_bytes(b"synthetic archive")
            (source / "provenance.json").write_text(json.dumps({**provenance(), "archive_sha256": b.sha(archive)}))
            (source / "cleanup.json").write_text(json.dumps(dict(schema="aiforall.k6-packaging-cleanup/v1",
                status="PASS", owned_running=0, run_id="123", run_attempt="1")))
            (source / "docker-resources.jsonl").write_text("{}\n")
            output = root / "images"
            for run, attempt, target in (("123", "1", H), ("123", "2", SHA), ("456", "1", SHA)):
                with self.subTest(attempt=attempt, target=target), self.assertRaisesRegex(b.Refused, "IMAGE_CURRENT_CI_ONLY"):
                    i.from_packaging(source, output, run, attempt, target, env)
                self.assertFalse(output.exists())
            i.from_packaging(source, output, "123", "1", SHA, env)
            receipt = json.loads((output / "admission.json").read_bytes())
            self.assertEqual((receipt["mode"], receipt["target_sha"], receipt["packaging_sha"]), ("pr-ci-binaries", SHA, H))

    def test_closed_zip_refuses_paths_extras_duplicates_and_symlinks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            for index, extra in enumerate((None, "../escape", "secrets.pem", "report.json")):
                path = root / "archive.zip"
                with zipfile.ZipFile(path, "w") as archive:
                    for name in i.FILES:
                        archive.writestr(name, b"payload")
                    if extra:
                        archive.writestr(extra, b"private")
                if extra:
                    with self.assertRaises(b.Refused):
                        i.extract(path, root / str(index))
                else:
                    i.extract(path, root / str(index))
                    self.assertEqual({p.name for p in (root / str(index)).iterdir()}, i.FILES)


class WorkConnectTests(unittest.TestCase):
    def test_browser_success_needs_a_fresh_writer_and_both_saml_reservations(self):
        run = "a" * 32
        empty = dict(outstanding=0, reservations=0)
        used = dict(outstanding=0, reservations=2)
        for before, after, accepted in (
            (empty, used, True),
            (used, used, False),
            (empty, dict(outstanding=1, reservations=2), False),
            (empty, dict(outstanding=0, reservations=1), False),
            (empty, dict(outstanding=False, reservations=2), False),
        ):
            with self.subTest(before=before, after=after), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                private = root / "private"
                private.mkdir()
                state = dict(run_id=run, values=dict(database="k6_" + run))
                parent = c.Campaign(Mock(directory=root, state=state))
                parent.sql = Mock(side_effect=[json.dumps(before), json.dumps(after)])
                parent.scenario = Mock()
                peers, bridge = Mock(), Mock()
                with patch.dict(sys.modules, work_connect_peers=peers, work_connect_bridge=bridge):
                    if not accepted:
                        with self.assertRaises(b.Refused):
                            parent.run_work_connect()
                        if before != empty:
                            parent.scenario.assert_not_called()
                        continue
                    self.assertEqual(parent.run_work_connect(), used)
                    parent.scenario.assert_called_once_with("work-connect-browser")
                    for call in parent.sql.call_args_list:
                        self.assertEqual(call.args[1], "k6_" + run + "_work")
                    target = json.loads((private / "work-connect-target.json").read_bytes())
                    self.assertEqual(target["origin"], "https://127.0.0.1:18446")
                    self.assertEqual(target["run_id"], run)
                    self.assertEqual(set(target), {"version", "profile", "run_id", "origin"})
                    fixture = json.loads((private / "work-connect-fixture.json").read_bytes())
                    self.assertEqual(fixture["password"], peers.create_peers.call_args.kwargs["password"])
                    self.assertEqual(peers.create_peers.call_args.kwargs["saml_origin"], "https://localhost:18447")
                    self.assertNotEqual(fixture["northwind"], fixture["northwindsso"])
                    self.assertEqual(bridge.create_bridge.call_args.kwargs["clients"],
                                     {slug: fixture[slug] for slug in ("northwind", "northwindsso")})
                    with self.assertRaisesRegex(b.Refused, "E2E_WORK_REPLAY"):
                        parent.run_work_connect()
                    peers.create_peers.assert_called_once()


class RestorationTests(unittest.TestCase):
    def test_standard_pki_id_cannot_collide_with_harness_pki_or_publish_unclean_child(self):
        case = "pki"
        record = dict(id=case, script="smoke/pki.js", phase="HTTP", lifecycle="standard",
                      timeout_seconds=47, requests=3, checks={"probe": "functional", "cleanup": "cleanup"})
        for code, clean in ((0, True), (99, True), (0, False)):
            with self.subTest(code=code, clean=clean), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                output = root / "private" / "cases" / case
                (output / "private").mkdir(parents=True)
                (root / "private/pki").mkdir()
                state = dict(run_id="a" * 32, tools=dict(k6=dict(path="/unexecuted/k6", sha256="tool")),
                             completed_cases=[], process_evidence={})
                parent = c.Campaign(Mock(directory=root, state=state))
                parent.public.mkdir()
                value = dict(version=1, run_id=state["run_id"], phase="HTTP", cases=[case], expected=1,
                             started=1, completed=1, iterations=1, requests=3,
                             checks={name: dict(passes=1, fails=0) for name in record["checks"]})
                (output / "private/summary.json").write_text(json.dumps(value))
                child = Mock(code=code, cleanup=clean)
                child.execute.return_value = code
                catalog = {**c.evidence.CATALOG, case: record}
                cases = {**c.evidence.CASES, case: ("HTTP", frozenset(record["checks"]), 3)}
                with patch.object(c.evidence, "CATALOG", catalog), patch.object(c.evidence, "CASES", cases), \
                     patch.object(c, "new_output", return_value=output) as allocate, patch.object(c, "Child", return_value=child), \
                     patch.object(c, "sha", side_effect=lambda path: b.sha(path) if Path(path) == c.evidence.CATALOG_PATH else "tool"):
                    if code == 0 and clean:
                        parent.scenario(case)
                        self.assertEqual(json.loads((parent.public / "cases" / (case + ".json")).read_text()), value)
                    else:
                        with self.assertRaises((b.Refused, c.evidence.EvidenceError)):
                            parent.scenario(case)
                        self.assertFalse((parent.public / "cases").exists())
                        self.assertEqual(state["completed_cases"], [])
                args, kwargs = child.execute.call_args
                allocate.assert_called_once_with(str(output))
                self.assertTrue((root / "private/cases/pki.attempt").is_file())
                self.assertTrue((root / "private/pki").is_dir())
                self.assertEqual(Path(args[0][-1]), b.ROOT / "ops/tests/k6/scenarios" / record["script"])
                self.assertEqual(kwargs["timeout"], 47)
                self.assertEqual(kwargs["env"]["K6_CASE_ID"], case)

    def test_catalogue_drift_refuses_before_any_child_or_attempt(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = c.Campaign(Mock(directory=Path(directory), state={}))
            with patch.object(c, "sha", return_value="0" * 64), patch.object(c, "Child") as child:
                with self.assertRaises(b.Refused):
                    parent.scenario("iam-health")
            child.assert_not_called()
            self.assertFalse((parent.root / "private").exists())

    def test_catalogue_dispatches_added_ordinary_case_in_order_without_new_branch(self):
        runtime = Mock(directory=Path("unused"), state=dict(run_id="a" * 32, completed_cases=[], restoration="PASS"))
        parent = c.Campaign(runtime)
        parent.admit_services = Mock()
        parent.publish = Mock()
        order = []
        transitions = []

        def scenario(case, **kwargs):
            order.append(case)
            if case in c.BROWSER_PASSWORD_CASES:
                self.assertEqual(kwargs, {"browser_account": {"email": case}})
                transitions.append(case)
            elif case in c.PROFILE_CASES:
                expected = {"browser_account": {"email": "owner-omitted"}}
                if case == c.PROFILE_CONFIRM_CASE:
                    expected["delivery"] = {"run_id": "a" * 32, "token": "x" * 43}
                self.assertEqual(kwargs, expected)
            elif case == c.INSTANT_REVOCATION_CASE:
                self.assertEqual(
                    kwargs,
                    {
                        "browser_account": {
                            "run_id": "a" * 32,
                            "owner": {"email": "auth-browser-logout"},
                            "other": {"email": "owner-attested"},
                        }
                    },
                )
            elif case == c.ACCOUNT_LIFECYCLE_CASE:
                self.assertEqual(
                    kwargs,
                    {
                        "browser_account": {
                            "run_id": "a" * 32,
                            "owner": {"email": "auth-browser-logout"},
                            "other": {"email": "owner-attested"},
                            "organization": "org-1",
                        }
                    },
                )
            else:
                self.assertEqual(kwargs, {})

        def prepare_accounts(cases):
            self.assertEqual(order[-1], "auth-oauth-browser")
            self.assertEqual(cases, list(c.BROWSER_SIGNUP_ACCOUNTS))
            transitions.append("prepare")
            order.append(c.BROWSER_SIGNUP_CASE)
            return {case: {"email": case} for case in cases}

        parent.scenario = Mock(side_effect=scenario)
        parent.prepare_browser_accounts = Mock(side_effect=prepare_accounts)
        parent.verify_address_record = Mock()
        parent.profile_owner = Mock(return_value=("subject", "target"))
        parent.mailbox = Mock()
        parent.mailbox.capture.return_value = nullcontext(Mock(return_value={"target": "x" * 43}))
        parent.run_invitation_create = Mock(side_effect=lambda _: (order.append("auth-invitation-create"), {}))
        parent.run_invitation_accept = Mock(side_effect=lambda *_: order.append("auth-invitation-accept"))
        def recovery(account):
            scenario(c.BROWSER_RECOVERY_CASE, browser_account=account)
            return c.evidence.BROWSER_RECOVERY_CORRELATION

        parent.run_browser_recovery = Mock(side_effect=recovery)
        parent.run_shared_nat_admission = Mock(side_effect=lambda _: order.append(c.SHARED_NAT_ADMISSION_CASE))

        def logout(account):
            scenario("auth-browser-logout", browser_account=account)
            return c.evidence.BROWSER_LOGOUT_CORRELATION

        parent.run_browser_logout = Mock(side_effect=logout)

        def san():
            order.extend(("auth-envoy-san-good", "auth-envoy-san-bad", "auth-envoy-san-restored"))
            return {}, {}, {}

        parent.run_san = Mock(side_effect=san)
        def oauth():
            order.append("auth-oauth-browser")
            return c.evidence.OAUTH_CORRELATION

        parent.run_oauth = Mock(side_effect=oauth)

        def bridge():
            order.append(c.evidence.WORK_CONNECT_CASE)
            return c.evidence.WORK_CONNECT_CORRELATION

        parent.run_work_connect = Mock(side_effect=bridge)
        def work_orgs(_):
            parent.work_tenants = ("org-1", "org-2", "org-3")
            order.append(c.WORK_ORGANIZATIONS)

        parent.run_work_organizations = Mock(side_effect=work_orgs)
        def custody(owner):
            self.assertEqual(owner, {"email": "auth-browser-logout"})
            order.append(c.evidence.CUSTODY_CASE)
            return c.evidence.CUSTODY_CORRELATION
        parent.run_custody = Mock(side_effect=custody)
        def ldap(owner):
            self.assertEqual(owner, {"email": "auth-browser-logout"})
            order.append(c.evidence.LDAP_CASE)
            return c.evidence.LDAP_CORRELATION
        parent.run_work_ldap = Mock(side_effect=ldap)
        def ad(accounts):
            self.assertEqual(accounts["owner-attested"], {"email": "owner-attested"})
            order.append(c.evidence.AD_CASE)
            return c.evidence.AD_CORRELATION
        parent.run_work_ad = Mock(side_effect=ad)

        def link_email(owners):
            self.assertEqual(owners, {profile: {"email": f"owner-{profile}"} for profile in c.LINK_PROFILES})
            order.append(c.evidence.LINK_EMAIL_CASE)
            return c.evidence.LINK_EMAIL_CORRELATION

        parent.run_link_email = Mock(side_effect=link_email)
        catalog = copy.deepcopy(c.evidence.CATALOG)
        extra = {**catalog["iam-health"], "id": "ordinary-added", "script": "smoke/ordinary-added.js"}
        catalog = dict(list(catalog.items())[:1] + [(extra["id"], extra)] + list(catalog.items())[1:])
        parent.state["completed_cases"] = order
        def binding(campaign, account, case):
            self.assertIs(campaign, parent)
            self.assertEqual(case, c.BROWSER_BINDING_CASE)
            scenario(case, browser_account=account)
            return c.evidence.PASSWORD_BINDING_CORRELATION
        with patch.object(c.evidence, "CATALOG", catalog), patch("custody_lab.run_binding", side_effect=binding):
            parent.run_cases()
        self.assertEqual(order, list(catalog))
        parent.scenario.assert_any_call("ordinary-added")
        parent.run_san.assert_called_once()
        parent.run_oauth.assert_called_once()
        parent.run_work_connect.assert_called_once()
        parent.run_work_organizations.assert_called_once()
        parent.run_custody.assert_called_once()
        self.assertEqual(parent.publish.call_args.args[1]["custody"], c.evidence.CUSTODY_CORRELATION)
        parent.run_link_email.assert_called_once()
        self.assertEqual([call.kwargs["confirmed"] for call in parent.verify_address_record.call_args_list],
                         [False, True])
        parent.publish.assert_called_once()
        self.assertEqual(parent.publish.call_args.args[1]["link_email"], c.evidence.LINK_EMAIL_CORRELATION)
        self.assertEqual(parent.publish.call_args.args[1]["browser_logout"], c.evidence.BROWSER_LOGOUT_CORRELATION)
        self.assertEqual(parent.publish.call_args.args[1]["password_binding"], c.evidence.PASSWORD_BINDING_CORRELATION)
        self.assertEqual(parent.publish.call_args.args[1]["browser_recovery"], c.evidence.BROWSER_RECOVERY_CORRELATION)
        browser_cases = [case for case in catalog if case in c.BROWSER_PASSWORD_CASES]
        self.assertEqual(transitions, ["prepare", *browser_cases])
        parent.run_browser_recovery.assert_called_once_with({"email": c.BROWSER_RECOVERY_CASE})
        parent.run_shared_nat_admission.assert_called_once()

    def test_link_correlation_brackets_real_case_and_keeps_observations_private(self):
        state = dict(run_id="a" * 32)
        parent = c.Campaign(Mock(directory=Path("unused"), state=state))
        trace = Mock()
        trace.snapshot.side_effect = [{"edge-before": 0}, {"edge-after": 1}]
        trace.http.side_effect = [(200, b'{"provider-before":0}'), (200, b'{"provider-after":1}')]
        trace.database.side_effect = [{"db-before": 0}, {"db-after": 1}]
        owners = {"attested": {"email": "private fixture sentinel"}}
        parent.snapshot, parent.http, parent.link_email_state, parent.scenario = (
            trace.snapshot, trace.http, trace.database, trace.scenario)
        with patch.object(c.evidence, "accept_link_email", return_value={"public": 1}) as receiver:
            self.assertEqual(parent.run_link_email(owners), {"public": 1})
        self.assertEqual([call[0] for call in trace.mock_calls],
                         ["snapshot", "http", "database", "scenario", "http", "database", "snapshot"])
        trace.scenario.assert_called_once_with(c.evidence.LINK_EMAIL_CASE, browser_account={
            "run_id": state["run_id"], "accounts": owners})
        receiver.assert_called_once_with({"edge-before": 0}, {"edge-after": 1},
                                         {"provider-before": 0}, {"provider-after": 1},
                                         {"db-before": 0}, {"db-after": 1}, state["run_id"])

    def test_profile_link_requires_a_unique_run_scoped_owner_and_exact_saved_row(self):
        run = "a" * 32
        account = {"id": "00000000-0000-4000-8000-000000000001", "email": f"{run}-owner-omitted@example.invalid"}
        parent = c.Campaign(Mock(directory=Path("unused"), state={"run_id": run}))
        parent.session_replica = Mock(writer=f"k6_{run}")
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.create_collation("C", lambda x, y: (x > y) - (x < y))
        db.executescript("""
            CREATE TABLE user_emails (id, user_id, email, is_primary, is_verified);
            CREATE TABLE profile_email_verifications (address_id, user_id, email, confirmed_at);
            CREATE TABLE rustycog_outbox_events (aggregate_id, event_type, payload_json);
        """)
        target = f"{run}-link-omitted@example.invalid"
        parent.scenario = Mock()
        parent.mailbox = Mock()
        receive = Mock(return_value={target: "x" * 43})
        parent.mailbox.capture.return_value = nullcontext(receive)
        db.execute("INSERT INTO user_emails VALUES (1,?,?,0,0)", (account["id"], target))
        db.execute("INSERT INTO profile_email_verifications VALUES (1,?,?,NULL)", (account["id"], target))
        db.execute("INSERT INTO rustycog_outbox_events VALUES (?, 'profile_email_verification_requested', ?)",
                   (account["id"], json.dumps({"email": target, "delivery": {"version": 1}})))

        def sql(query, database):
            self.assertEqual(database, parent.session_replica.writer)
            self.assertTrue(query.startswith("SELECT "))
            return "\n".join(str(row[0]) for row in db.execute(query.replace("public.", "")))

        parent.sql = sql
        parent.verify_address_record(account, confirmed=False)
        self.assertEqual(parent.request_profile_confirmation(account), {"run_id": run, "token": "x" * 43})
        parent.scenario.assert_called_once_with(c.PROFILE_REQUEST_CASE, browser_account=account)
        parent.mailbox.capture.assert_called_once_with("profile_email_verification_requested", [target])
        receive.assert_called_once_with({target: account["id"]})
        with self.assertRaisesRegex(b.Refused, "SAVED_ROW"):
            parent.verify_address_record(account, confirmed=True)
        db.execute("UPDATE profile_email_verifications SET confirmed_at=1")
        parent.verify_address_record(account, confirmed=True)
        for mutation in ("UPDATE user_emails SET is_verified=1", "UPDATE user_emails SET is_primary=1",
                         "UPDATE profile_email_verifications SET email=upper(email)",
                         "UPDATE profile_email_verifications SET address_id=2",
                         "INSERT INTO rustycog_outbox_events SELECT * FROM rustycog_outbox_events"):
            with self.subTest(mutation=mutation):
                db.execute("SAVEPOINT baseline")
                db.execute(mutation)
                with self.assertRaisesRegex(b.Refused, "SAVED_ROW"):
                    parent.verify_address_record(account, confirmed=True)
                db.execute("ROLLBACK TO baseline")
        with self.assertRaisesRegex(b.Refused, "PROFILE_OWNER"):
            parent.request_profile_confirmation({**account, "email": target})
        parent.mailbox.capture.assert_called_once()

    def test_link_database_projection_is_read_only_and_discriminating(self):
        # In-memory rows exercise the SELECT and its negative witnesses only.
        # The hosted case creates its accounts exclusively through IAM's API.
        run = "a" * 32
        database = "k6_" + run
        state = dict(run_id=run, values=dict(database=database))
        owners = {
            profile: {"id": f"00000000-0000-4000-8000-{index:012d}",
                      "email": f"{run}-owner-{profile}@example.invalid"}
            for index, profile in enumerate(c.LINK_PROFILES, 1)
        }
        parent = c.Campaign(Mock(directory=Path("unused"), state=state))
        with sqlite3.connect(":memory:") as db:
            self.addCleanup(db.close)
            db.create_function("json_build_object", -1, lambda *parts: json.dumps(dict(zip(parts[::2], parts[1::2]))))
            db.executescript("""
                CREATE TABLE users (id TEXT PRIMARY KEY, password_hash TEXT);
                CREATE TABLE user_emails (user_id TEXT, email TEXT, is_primary BOOLEAN, is_verified BOOLEAN);
                CREATE TABLE provider_tokens (user_id TEXT, provider TEXT, provider_user_id TEXT);
                CREATE TABLE refresh_tokens (user_id TEXT);
                CREATE TABLE iam_browser_states (user_id TEXT, kind TEXT, terminated BOOLEAN);
                CREATE TABLE rustycog_outbox_events (id INTEGER);
                INSERT INTO users VALUES (99, 'earlier-browser-account');
            """)

            def read(statement, selected):
                self.assertEqual(selected, database)
                self.assertTrue(statement.lstrip().startswith("WITH examples"))
                db.execute("PRAGMA query_only = ON")
                try:
                    return db.execute(statement).fetchone()[0]
                finally:
                    db.execute("PRAGMA query_only = OFF")

            parent.sql = read
            for account in owners.values():
                db.execute("INSERT INTO users VALUES (?, 'test-password-hash')", (account["id"],))
                db.execute("INSERT INTO user_emails VALUES (?, ?, TRUE, TRUE)", (account["id"], account["email"]))
            self.assertEqual(parent.link_email_state(owners), c.evidence.LINK_EMAIL_BASELINE | dict(users=4, outbox=0))
            # The attested owner ends the stale session before signing in again.
            db.execute("INSERT INTO iam_browser_states VALUES (?, 'session', TRUE)", (owners["attested"]["id"],))
            for kind, account in owners.items():
                member, link = account["id"], f"{run}-link-{kind}"
                db.execute("INSERT INTO user_emails VALUES (?, ?, FALSE, ?)",
                           (member, link + "@example.invalid", kind == "attested"))
                db.execute("INSERT INTO provider_tokens VALUES (?, 'github', ?)", (member, link))
                db.execute("INSERT INTO iam_browser_states VALUES (?, 'session', TRUE)", (member,))
            expected = c.evidence.LINK_EMAIL_STATE | dict(users=4, outbox=0, closed_sessions=4)
            self.assertEqual(parent.link_email_state(owners), expected)
            for profile, query, changed in (
                ("attested", "UPDATE user_emails SET is_verified = FALSE WHERE user_id = ? AND NOT is_primary", "attested_secondary"),
                ("false", "UPDATE user_emails SET is_verified = TRUE WHERE user_id = ? AND NOT is_primary", "unproved_secondary"),
                ("omitted", "UPDATE user_emails SET is_verified = TRUE WHERE user_id = ? AND NOT is_primary", "unproved_secondary"),
                ("false", "UPDATE user_emails SET is_primary = FALSE WHERE user_id = ? AND is_primary", "primary_preserved"),
                ("omitted", "UPDATE user_emails SET user_id = 99 WHERE user_id = ? AND NOT is_primary", "unproved_secondary"),
                ("attested", "UPDATE users SET password_hash = NULL WHERE id = ?", "password_owners"),
                ("false", "DELETE FROM provider_tokens WHERE user_id = ? AND provider = 'github'", "new_method"),
                ("attested", "INSERT INTO user_emails VALUES (?, 'extra@example.invalid', FALSE, FALSE)", "extra_rows"),
                ("attested", "DELETE FROM iam_browser_states WHERE rowid = "
                             "(SELECT min(rowid) FROM iam_browser_states WHERE user_id = ?)", "closed_sessions"),
                ("omitted", "UPDATE iam_browser_states SET terminated = FALSE WHERE user_id = ?", "active_sessions"),
                ("false", "INSERT INTO refresh_tokens VALUES (?)", "refreshes"),
            ):
                with self.subTest(changed=changed):
                    db.execute("SAVEPOINT mutation")
                    db.execute(query, (owners[profile]["id"],))
                    self.assertNotEqual(parent.link_email_state(owners)[changed], expected[changed])
                    db.execute("ROLLBACK TO mutation")
                    db.execute("RELEASE mutation")
        for invalid in ({"run_id": "a" * 31 + "'"}, {"values": {"database": "postgres"}}):
            with patch.object(parent, "sql") as read, patch.dict(state, invalid):
                with self.assertRaisesRegex(b.Refused, "E2E_LINK_EMAIL_DB_SCOPE"):
                    parent.link_email_state(owners)
                read.assert_not_called()

    def test_bad_san_failure_always_attempts_patch_and_positive_restored_stimulus(self):
        parent = self.campaign()
        parent.state["edge_identity"] = ["edge"]
        parent.snapshot = Mock(return_value={})

        def scenario(case):
            if case == "auth-envoy-san-bad":
                raise b.Refused("INJECTED_BAD_FAILURE")

        parent.scenario.side_effect = scenario
        with self.assertRaises(b.Refused):
            parent.run_san()
        self.assertEqual([call.args[0] for call in parent.scenario.call_args_list],
                         ["auth-envoy-san-good", "auth-envoy-san-bad", "auth-envoy-san-restored"])
        self.assertEqual([call.args[0] for call in parent.certificate.call_args_list], ["bad", "restored"])
        self.assertEqual(parent.state["restoration"], "PASS")

    def test_only_validated_summary_enters_fixed_case_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            runtime = Mock(directory=Path(directory), state=dict(run_id="a" * 32))
            parent = c.Campaign(runtime)
            parent.public.mkdir()
            record = c.evidence.CATALOG["iam-health"]
            value = dict(version=1, run_id="a" * 32, phase="HTTP", cases=["iam-health"],
                         expected=1, started=1, completed=1, iterations=1, requests=1,
                         checks={name: dict(passes=1, fails=0) for name in record["checks"]})
            with self.assertRaises(c.evidence.EvidenceError):
                parent.publish_case("iam-health", {**value, "checks": {}})
            self.assertFalse((parent.public / "cases").exists())
            parent.publish_case("iam-health", value)
            self.assertEqual(list((parent.public / "cases").iterdir()), [parent.public / "cases/iam-health.json"])
            with self.assertRaises(b.Refused):
                parent.publish_case("iam-health", value)

    def test_browser_environment_carries_pinned_version_and_keeps_sandbox_tls(self):
        state = dict(run_id="a" * 32, tools=dict(chromium=dict(path="/private/chrome", version="159.0.8154.112")))
        env = c.stimulus_environment(Path("/private/case"), Path("/private/campaign"), state, True)
        self.assertEqual(env["K6_EXPECTED_BROWSER_VERSION"], "159.0.8154.112")
        self.assertEqual(env["K6_BROWSER_EXECUTABLE_PATH"], "/private/chrome")
        self.assertEqual(env["K6_BROWSER_ARGS"], "enable-logging,log-level=2,log-file=" + str(Path("/private/case/private/chromium.log")))
        self.assertEqual(env["K6_BROWSER_DEBUG"], "false")
        self.assertNotIn("K6_INSECURE_SKIP_TLS_VERIFY", env)
        self.assertEqual(env["SSL_CERT_FILE"], str(Path("/private/campaign/private/pki/ca-bundle.crt")))
        self.assertNotIn("K6_EXPECTED_BROWSER_VERSION", c.stimulus_environment(Path("/private/case"), Path("/private/campaign"), state, False))

    def test_dns_oracle_binds_clusterip_to_ready_current_pod_not_podip_to_dns(self):
        service = dict(metadata=dict(uid="service-uid"), spec=dict(clusterIP="10.96.0.10"))
        pod = dict(metadata=dict(uid="current-pod"), status=dict(podIP="10.244.0.20"))
        slices = [dict(metadata=dict(ownerReferences=[dict(kind="Service", uid="service-uid")]), ports=[dict(port=8443)],
                       endpoints=[dict(conditions=dict(ready=True), targetRef=dict(uid="current-pod"), addresses=["10.244.0.20"])])]
        clusters = [dict(name="iam", host_statuses=[dict(address=dict(socket_address=dict(address="10.96.0.10")))])]
        self.assertTrue(c.iam_endpoint_ready(service, slices, pod, clusters))
        wrong_dns = copy.deepcopy(clusters)
        wrong_dns[0]["host_statuses"][0]["address"]["socket_address"]["address"] = "10.244.0.20"
        self.assertFalse(c.iam_endpoint_ready(service, slices, pod, wrong_dns))
        for key, value in (("conditions", dict(ready=False)), ("targetRef", dict(uid="old-pod")), ("addresses", ["10.244.0.99"])):
            changed = copy.deepcopy(slices)
            changed[0]["endpoints"][0][key] = value
            self.assertFalse(c.iam_endpoint_ready(service, changed, pod, clusters))
        changed = copy.deepcopy(slices)
        changed[0]["metadata"]["ownerReferences"][0]["uid"] = "foreign-service"
        self.assertFalse(c.iam_endpoint_ready(service, changed, pod, clusters))

    def test_sql_socket_invocation_does_not_inherit_readiness_tcp_address(self):
        runtime = Mock()
        runtime.directory = Path("unused")
        runtime.state = dict(values=dict(database="k6_" + "a" * 32))
        runtime.k.return_value = b"1\n"
        parent = c.Campaign(runtime)
        parent.postgres_pod = Mock(return_value="postgres-owned-pod")
        self.assertEqual(parent.sql("SELECT 1"), "1")
        args = runtime.k.call_args.args[0]
        self.assertEqual(args[:12], ["exec", "-i", "postgres-owned-pod", "-c", "postgres", "--",
                                     "env", "-u", "PGHOSTADDR", "-u", "PGHOST", "psql"])
        self.assertEqual(args[args.index("--host") + 1], "/var/run/postgresql")
        self.assertEqual(args[-2:], ["--file", "-"])
        self.assertNotIn("SELECT 1", args)
        self.assertEqual(runtime.k.call_args.kwargs["stdin"], b"SELECT 1;\n")
        self.assertNotIn("PGSSLMODE=disable", args)

    def campaign(self):
        runtime = Mock()
        runtime.directory = Path("unused")
        runtime.state = dict(certificate_phase="uncertain", restoration="NOT_REQUIRED")
        parent = c.Campaign(runtime)
        parent.certificate = Mock()
        parent.scenario = Mock()
        return parent

    def test_restoration_requires_positive_scenario_not_only_a_patch(self):
        parent = self.campaign()
        parent.restore()
        parent.certificate.assert_called_once_with("restored")
        parent.scenario.assert_called_once_with("auth-envoy-san-restored")
        self.assertEqual(parent.state["restoration"], "PASS")

    def test_restoration_patch_or_positive_proof_failure_not_pass(self):
        for operation in ("certificate", "scenario"):
            parent = self.campaign()
            getattr(parent, operation).side_effect = b.Refused("TEST_FAILURE")
            with self.assertRaises(b.Refused):
                parent.restore()
            self.assertNotEqual(parent.state["restoration"], "PASS")

    def test_already_restored_is_not_replayed(self):
        parent = self.campaign()
        parent.state["restoration"] = "PASS"
        parent.restore()
        parent.certificate.assert_not_called()

    def test_cleanup_exception_still_publishes_failure_and_no_zero_leak_claim(self):
        parent = self.campaign()
        parent.restore = Mock(side_effect=b.Refused("RESTORE_FAILED"))
        parent.r.close.side_effect = b.Refused("CLOSE_FAILED")
        parent.r.receipts.return_value = []
        parent.state.update(run_id="a" * 32, verdict="PASS", completed_cases=[], images=provenance(), tools={})
        with tempfile.TemporaryDirectory() as directory:
            parent.public = Path(directory)
            parent.root = Path(directory)
            (parent.root / "private").mkdir()
            with patch.dict(c.os.environ, {"GITHUB_SHA": H}):
                c.finish(parent)
            report = json.loads((parent.public / "report.json").read_text())
            cleanup = json.loads((parent.public / "cleanup.json").read_text())
            self.assertEqual(report["verdict"], "FAIL")
            self.assertEqual(report["restoration"], "FAIL")
            self.assertIsNone(cleanup["owned_running"])

    def test_hard_interruption_without_child_receipt_never_claims_zero_leaks(self):
        parent = self.campaign()
        parent.restore = Mock()
        parent.r.close.return_value = dict(status="PASS", owned_running=0, errors=[])
        parent.r.receipts.return_value = []
        parent.state.update(run_id="a" * 32, verdict="PASS", completed_cases=[], images=provenance(), tools={})
        with tempfile.TemporaryDirectory() as directory:
            parent.root = Path(directory)
            parent.public = parent.root / "public"
            parent.public.mkdir()
            (parent.root / "private").mkdir()
            (parent.root / "private/cases").mkdir()
            (parent.root / "private/cases/auth-oauth-browser.attempt").write_text("attempted")
            with patch.dict(c.os.environ, {"GITHUB_SHA": H}):
                c.finish(parent)
            cleanup = json.loads((parent.public / "cleanup.json").read_text())
            self.assertEqual(cleanup["status"], "FAIL")
            self.assertIn("CHILD_CLEANUP_UNPROVEN", cleanup["errors"])
            self.assertIsNone(cleanup["owned_running"])


class WorkflowTests(unittest.TestCase):
    def test_manual_and_reusable_workflow_keep_always_cleanup_before_raw_allowlisted_upload(self):
        value = yaml.load((b.ROOT / ".github/workflows/k6-e2e.yml").read_text(), Loader=yaml.BaseLoader)
        self.assertEqual(set(value["on"]), {"workflow_dispatch", "workflow_call"})
        self.assertEqual(value["permissions"], {"contents": "read", "actions": "read", "pull-requests": "read"})
        self.assertEqual(value["jobs"]["e2e"]["strategy"]["matrix"]["shard"], list(c.SHARDS))
        steps = value["jobs"]["e2e"]["steps"]
        clean = next(n for n, step in enumerate(steps) if "campaign.py clean" in step.get("run", ""))
        self.assertEqual(steps[clean]["if"], "${{ always() }}")
        self.assertIn("upload-artifact@", steps[clean + 1]["uses"])
        self.assertTrue(steps[clean + 1]["with"]["name"].startswith("k6-e2e-shard-${{ matrix.shard }}-"))
        for job_name in ("e2e", "report"):
            for step in value["jobs"][job_name]["steps"]:
                command = step.get("run", "")
                self.assertNotIn("${{", command)
                for forbidden in ("cargo ", "docker build", "no-sandbox", "sysctl", "apparmor", "ignore-certificate-errors"):
                    self.assertNotIn(forbidden, command)
                if "uses" in step:
                    self.assertRegex(step["uses"], r"@[a-f0-9]{40}$")
        for path in steps[clean + 1]["with"]["path"].splitlines():
            self.assertTrue(path.startswith("${{ runner.temp }}/k6-e2e-private/campaign/public/"))
            if "*" in path:
                self.assertEqual(path, "${{ runner.temp }}/k6-e2e-private/campaign/public/cases/*.json")
        self.assertEqual({Path(path).name for path in steps[clean + 1]["with"]["path"].splitlines()},
                         {"report.json", "provenance.json", "cleanup.json", "admission.json", "startup.json",
                          "processes.json", "browser.json", "browser-docker-resources.jsonl", "correlation.json",
                          "selection.json", "*.json", "docker-resources.jsonl"})
        self.assertTrue(steps[-1]["with"]["name"].startswith("k6-packaging-evidence-${{ matrix.shard }}-"))
        report_job = value["jobs"]["report"]
        self.assertEqual(report_job["needs"], "e2e")
        report_steps = report_job["steps"]
        self.assertTrue(any("reporting.py merge-shards" in step.get("run", "") for step in report_steps))
        self.assertTrue(any("reporting.py project" in step.get("run", "") for step in report_steps))
        self.assertEqual(report_steps[-2]["with"]["path"], "${{ runner.temp }}/k6-e2e-site/")
        self.assertEqual(report_steps[-1]["run"], "exit 1")
        self.assertIn("needs.e2e.result != 'success'", report_steps[-1]["if"])
        self.assertIn("steps.report.outputs.e2e_status != 'passed'", report_steps[-1]["if"])

    def test_shard_cases_forms_disjoint_complete_partition_including_new_standard_cases(self):
        for extra in ({}, {"future-standard-api": {"execution": "standard", "timeout_seconds": 30}}):
            catalog = {**c.evidence.CATALOG, **extra}
            assigned = [c.shard_cases(catalog, shard) for shard in c.SHARDS]
            flat = [case for bucket in assigned for case in bucket]
            self.assertEqual(len(flat), len(set(flat)))
            self.assertEqual(set(flat), set(catalog))
            self.assertTrue(all(bucket for bucket in assigned))
            owners = dict(zip(c.SHARDS, assigned, strict=True))
            self.assertIn(c.BROWSER_BINDING_CASE, owners["browser-protection"])
            self.assertIn(c.evidence.WORK_CONNECT_CASE, owners["transport-oauth"])
            self.assertEqual(owners["enterprise-custody"], [
                "auth-browser-logout", c.WORK_ORGANIZATIONS, c.evidence.CUSTODY_CASE, c.INSTANT_REVOCATION_CASE,
            ])
            self.assertEqual(owners["enterprise-ldap"], [c.evidence.LDAP_CASE])
            self.assertEqual(owners["enterprise-ad"], [c.evidence.AD_CASE])
            self.assertEqual(owners["account-lifecycle"], [c.ACCOUNT_LIFECYCLE_CASE])
            self.assertTrue(c.shard_needs_companions(catalog, "account-lifecycle"))
            self.assertFalse(c.shard_needs_browser(catalog, "account-lifecycle"))
            self.assertTrue(c.shard_needs_companions(catalog, "enterprise-ad"))
            self.assertTrue(c.shard_needs_browser(catalog, "enterprise-ad"))
            self.assertFalse(c.shard_needs_companions(catalog, "transport-oauth"))
            self.assertEqual(c.shard_needs_companions(catalog, "browser-account"),
                             "auth-invitation-create" in owners["browser-account"])
            self.assertFalse(c.shard_needs_companions(catalog, "browser-protection"))
            self.assertTrue(c.shard_needs_companions(catalog, "enterprise-custody"))
            self.assertTrue(c.shard_needs_companions(catalog, "enterprise-ldap"))
            self.assertTrue(c.shard_needs_browser(catalog, "transport-oauth"))
            self.assertFalse(c.shard_needs_browser(catalog, "browser-account"))
            self.assertFalse(c.shard_needs_browser(catalog, "browser-protection"))
            self.assertFalse(c.shard_needs_browser(catalog, "enterprise-custody"))
            self.assertTrue(c.shard_needs_browser(catalog, "enterprise-ldap"))

    def test_local_daemon_mode_verifies_docker_image_ids_without_tar_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "packaged"
            source.mkdir()
            prov = {**provenance(), "target_sha": H, "harness_sha": H, "archive_mode": "local_daemon", "archive_sha256": None}
            for item in prov["roles"].values():
                item["manifest"]["source_sha"] = H
            (source / "provenance.json").write_text(json.dumps(prov), encoding="utf-8")
            (source / "cleanup.json").write_text(json.dumps({
                "schema": "aiforall.k6-packaging-cleanup/v1", "status": "PASS",
                "owned_running": 0, "run_id": "123", "run_attempt": "1",
            }), encoding="utf-8")
            (source / "docker-resources.jsonl").write_text("{}\n", encoding="utf-8")
            env = {
                "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "push", "GITHUB_REF": "refs/heads/master",
                "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1", "GITHUB_SHA": H,
                "GITHUB_JOB": "e2e", "GITHUB_REPOSITORY": "Djoe-Denne/IAMRusty", "GITHUB_REPOSITORY_ID": "1",
            }

            def fake_inspect(argv, **_kwargs):
                tag = argv[-1]
                role = tag.removeprefix("local/k6-").split(":")[0]
                return json.dumps([{
                    "Id": prov["roles"][role]["image_id"], "Architecture": "amd64", "Os": "linux",
                    "Config": {"Labels": {
                        "org.opencontainers.image.revision": H,
                        "aiforall.dev.sdk-revision": prov["sdk_sha"],
                    }},
                }])

            with patch.object(i, "command", side_effect=fake_inspect):
                admitted = i.from_packaging(source, root / "admitted", "123", "1", H, environment=env)
            self.assertEqual(admitted["archive_mode"], "local_daemon")
            self.assertFalse((root / "admitted/verified/images.tar.gz").exists())
            with patch.object(i, "command", return_value=json.dumps([{"Id": "sha256:" + "0" * 64, "Architecture": "amd64", "Os": "linux"}])):
                with self.assertRaisesRegex(b.Refused, "IMAGE_DAEMON_ID"):
                    i.from_packaging(source, root / "tampered", "123", "1", H, environment=env)
            with self.assertRaisesRegex(b.Refused, "IMAGE_ARCHIVE_HASH"):
                i.provenance(prov, {"schema": "aiforall.k6-packaging-cleanup/v1", "status": "PASS", "owned_running": 0}, H, H)

    def test_private_hosted_cluster_only(self):
        with self.assertRaises(b.Refused):
            r.hosted({})
        text = (CI / "runtime.py").read_text()
        self.assertNotIn("activate_project", text)
        self.assertNotIn('"prune"', text)
        self.assertNotIn('"--force"', text)
        self.assertNotIn('"rm"', text)


class NodeOwnershipTests(unittest.TestCase):
    def test_cli_diagnostic_never_contains_private_error_content(self):
        raw = b'Error from server (Invalid): secret invalid password=DO_NOT_EXPORT'
        self.assertEqual(r.cli_failure("kubectl", raw), "E2E_CLI_FAILED_KUBECTL_INVALID")
        self.assertNotIn("DO_NOT_EXPORT", r.cli_failure("kubectl", raw))
        self.assertEqual(r.cli_failure("kubectl", b"unrecognized private output"), "E2E_CLI_FAILED_KUBECTL_UNCLASSIFIED")

    def test_name_or_label_does_not_grant_cleanup_authority(self):
        state = dict(job_run_id="123", job_attempt="1", run_id="a" * 32, cluster="k6-e2e-123-1", before_containers=[])
        row = dict(event="created", kind="container", id="b" * 64, owner=r.OWNER, run_id="123", run_attempt="1",
                   campaign="a" * 32, source="docker-engine-create-event", name="k6-e2e-123-1-control-plane", safe_to_delete="no")
        self.assertEqual(r.owned_nodes([row], state), {"b" * 64})
        for changed in (dict(source="label"), dict(run_attempt="2"), dict(campaign="c" * 32), dict(owner="foreign"),
                        dict(safe_to_delete="ask"), dict(name="other-control-plane")):
            with self.subTest(changed=changed), self.assertRaises(b.Refused):
                r.owned_nodes([{**row, **changed}], state)
        with self.assertRaises(b.Refused):
            r.owned_nodes([row], {**state, "before_containers": ["b" * 64]})
        with self.assertRaises(b.Refused):
            r.owned_nodes([row, row], state)
        self.assertEqual(r.owned_nodes([], state), set())


class NativeBrowserDiagnosticTests(unittest.TestCase):
    def test_private_fatal_projection_never_exports_urls_or_secrets(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "chromium.log"
            path.write_text('[FATAL:zygote] No usable sandbox! https://private.invalid/?token=SENTINEL\n')
            result = browser_profile.private_log_diagnostic(path)
            self.assertEqual(result, dict(log="CLASSIFIED", causes=["NO_USABLE_SANDBOX"]))
            self.assertNotIn("SENTINEL", json.dumps(result))

    def test_multiple_causes_unknown_empty_absent_invalid_or_large_are_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "chromium.log"
            self.assertEqual(browser_profile.private_log_diagnostic(path)["log"], "ABSENT")
            for raw, expected in ((b"", "EMPTY"), (b"private unknown", "UNCLASSIFIED"),
                                  (b"\xff", "WITHHELD"), (b"a" * 65537, "WITHHELD")):
                path.write_bytes(raw)
                self.assertEqual(browser_profile.private_log_diagnostic(path)["log"], expected)
            path.write_text('chrome_crashpad_handler: --database is required\nFailed to move to new namespace: Operation not permitted')
            self.assertEqual(browser_profile.private_log_diagnostic(path)["causes"], ["CRASHPAD", "NAMESPACE_DENIED"])

    def test_special_file_is_withheld(self):
        with tempfile.TemporaryDirectory() as directory:
            self.assertEqual(browser_profile.private_log_diagnostic(Path(directory))["log"], "WITHHELD")


class ContinueOnFailureAndDiagnosticsTests(unittest.TestCase):
    def test_read_failure_statuses_is_bounded_and_rejects_untrusted_values(self):
        run_id = "a" * 32
        case = c.ACCOUNT_LIFECYCLE_CASE
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.failures.json"
            path.write_text(json.dumps({
                "case": case, "run_id": run_id,
                "statuses": {"org-and-projects-created": 422, "org-archive-cascades-and-clears-blocker": 0},
            }), encoding="utf-8")
            self.assertEqual(
                c.read_failure_statuses(path, run_id, case),
                {"org-and-projects-created": 422, "org-archive-cascades-and-clears-blocker": 0},
            )
            for bad in (
                {"case": case, "run_id": "b" * 32, "statuses": {"org-and-projects-created": 422}},
                {"case": case, "run_id": run_id, "statuses": {"undeclared": 500}},
                {"case": case, "run_id": run_id, "statuses": {"org-and-projects-created": "SECRET"}},
                {"case": case, "run_id": run_id, "statuses": {"org-and-projects-created": 999}},
                {"case": case, "run_id": run_id, "statuses": {}},
                {"case": case, "run_id": run_id, "statuses": {"org-and-projects-created": 500}, "extra": 1},
            ):
                path.write_text(json.dumps(bad), encoding="utf-8")
                self.assertIsNone(c.read_failure_statuses(path, run_id, case))

    def test_run_cases_continues_independent_cases_and_skips_only_failed_prerequisites(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "public").mkdir()
            runtime = Mock(directory=root, state=dict(
                run_id="a" * 32, shard="enterprise-custody",
                completed_cases=[], process_evidence={}, restoration="NOT_REQUIRED",
            ))
            parent = c.Campaign(runtime)
            accounts = {
                "auth-browser-logout": {"id": "00000000-0000-4000-8000-000000000001"},
                "owner-attested": {"id": "00000000-0000-4000-8000-000000000002"},
            }
            executed = []

            def fail_logout(_account):
                executed.append("auth-browser-logout")
                raise c.evidence.EvidenceError("CHILD_FAILED")

            def run_instant_revocation(case, **_kwargs):
                executed.append(case)
                parent.state["completed_cases"].append(case)

            with patch.object(parent, "admit_services"), \
                 patch.object(parent, "seed_browser_accounts_fixture", return_value=accounts), \
                 patch.object(parent, "run_browser_logout", side_effect=fail_logout), \
                 patch.object(parent, "scenario", side_effect=run_instant_revocation):
                with self.assertRaisesRegex(c.evidence.EvidenceError, "CHILD_FAILED"):
                    parent.run_cases(shard="enterprise-custody")

            # auth-work-organizations and auth-organization-custody depend on auth-browser-logout,
            # whereas auth-instant-revocation is independent and MUST still execute!
            self.assertEqual(executed, ["auth-browser-logout", c.INSTANT_REVOCATION_CASE])
            self.assertEqual(parent.state["completed_cases"], [c.INSTANT_REVOCATION_CASE])
            self.assertEqual(
                parent.state["process_evidence"][c.WORK_ORGANIZATIONS],
                {"skipped_due_to_prerequisite": "auth-browser-logout"},
            )
            self.assertEqual(
                parent.state["process_evidence"][c.evidence.CUSTODY_CASE],
                {"skipped_due_to_prerequisite": c.WORK_ORGANIZATIONS},
            )
            self.assertEqual(len(parent.state["failed_cases"]), 3)


if __name__ == "__main__":
    unittest.main()
