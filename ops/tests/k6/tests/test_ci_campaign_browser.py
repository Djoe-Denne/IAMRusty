"""Isolated browser launcher wiring, strict reception and ownership boundaries."""
from contextlib import ExitStack
import copy
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(CI))
import binaries as b
import campaign
import campaign_browser as c
from test_ci_browser_container import configuration, seccomp_baseline

RUN = "a" * 32
CID = "b" * 64
WORK = "work-connect-browser"
WORK_CID = "d" * 64


def fixture_sha(path):
    return b.sha(path) if Path(path) == campaign.evidence.CATALOG_PATH else "hash"


def result():
    return dict(qualification="OAUTH_BROWSER_EXECUTION", run_id=RUN, exit=0, cleanup=True, sandbox=True,
        renderer_observed=True, diagnostic=None, startup=dict(browser=None, causes=[]),
        process_security=dict(apparmor="DOCKER_DEFAULT", seccomp_mode=2, filters=1, no_new_privileges=1),
        witnesses=[dict(pid=102, uid=1001, start_ticks=100, seccomp_mode=2, filters=2, additional_filter=True,
            user_namespace_isolated=True, pid_namespace_isolated=True, no_new_privileges=True, forbidden_flags_absent=True)])


def runtime(root):
    return SimpleNamespace(directory=root, save=Mock(), docker=Mock(return_value=b""), inspect=Mock(), container_ids=Mock(return_value=set()),
        state=dict(run_id=RUN, job_run_id="123", job_attempt="1", host=socket.gethostname(), boot_id="boot",
            browser_container=dict(uid=1001, gid=1001, before=[], image_id="sha256:" + "c" * 64, cleanup="NOT_RUN")))


class ResultTests(unittest.TestCase):
    def test_domain_readiness_contains_only_run_bound_statuses_and_flags(self):
        import samba_lab
        observed = dict(first=401, initial_clean=True, status=200, clean=True, marker=True)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "domain.json"
            sample = dict(case=c.AD, run_id=RUN, **observed)
            path.write_text(json.dumps(sample))
            self.assertEqual(campaign.read_domain_readiness(path, RUN), observed)
            for change in (dict(case=c.LDAP), dict(run_id="f" * 32), dict(first=11),
                           dict(clean=1), dict(marker="true"), dict(extra="private")):
                path.write_text(json.dumps(sample | change))
                self.assertIsNone(campaign.read_domain_readiness(path, RUN))
        with patch.object(samba_lab, "_provider_log", return_value=b"401 -\n200 1\n") as read:
            self.assertEqual(samba_lab.readiness_status(None, "owned"), [
                {"status": 401, "negotiate": False}, {"status": 200, "negotiate": True},
            ])
            for raw in (b"401 private\n", b"401 1\n" * 17, b"600 -\n", b"401 0\n"):
                read.return_value = raw
                with self.assertRaises(b.Refused):
                    samba_lab.readiness_status(None, "owned")

    def test_interrupted_saml_requires_a_pair_and_an_empty_writer_after_expiry(self):
        sql = Mock(return_value="2")
        self.assertEqual(campaign.abandoned_saml(sql, "owned"), 2)
        self.assertIn("Pending", sql.call_args.args[0])
        self.assertIn("lyra", sql.call_args.args[0])
        for value in ("0", "1", "3", "-1", "invalid"):
            sql.return_value = value
            with self.assertRaisesRegex(b.Refused, "PENDING"):
                campaign.abandoned_saml(sql, "owned")
        with patch.object(campaign.time, "sleep") as pause:
            sql.side_effect = ["81", "0"]
            self.assertEqual(campaign.settled_work_proofs(sql, "owned"), 0)
            pause.assert_called_once_with(81)
            self.assertNotIn("expires_at", sql.call_args.args[0])
            self.assertIn("payload IS NOT NULL", sql.call_args.args[0])
            for value in ("invalid", "301", "-1"):
                sql.side_effect = [value]
                with self.assertRaisesRegex(b.Refused, "LIFETIME"):
                    campaign.settled_work_proofs(sql, "owned")
            pause.assert_called_once_with(81)

    def test_browser_qualifications_are_not_interchangeable(self):
        oauth = json.dumps(result()).encode()
        work = {**result(), "qualification": "WORK_CONNECT_BROWSER_EXECUTION"}
        raw = json.dumps(work).encode()
        self.assertEqual(c.accept_result(raw, RUN, 1001, case=WORK), work)
        for case, payload in ((WORK, oauth), ("auth-oauth-browser", raw), ("unknown", raw),
                              (WORK, json.dumps({**work, "witnesses": []}).encode()),
                              (WORK, json.dumps({**work, "extra": "SENTINEL"}).encode())):
            with self.subTest(case=case), self.assertRaises(b.Refused):
                c.accept_result(payload, RUN, 1001, case=case)

    def test_actual_witness_and_strict_source_identity_required(self):
        self.assertEqual(c.accept_result(json.dumps(result()).encode(), RUN, 1001), result())
        for change in (dict(run_id="d" * 32), dict(qualification="NOT_E2E_SANDBOX_TRIAL"), dict(extra="SENTINEL"),
                       dict(witnesses=[]), dict(cleanup=1), dict(diagnostic="SENTINEL"), dict(exit=True)):
            with self.subTest(change=change), self.assertRaises(b.Refused):
                c.accept_result(json.dumps({**result(), **change}).encode(), RUN, 1001)

    def test_each_isolation_fact_is_mandatory_and_no_duplicate_witness(self):
        for field, invalid in (("uid", 0), ("seccomp_mode", 0), ("filters", 1), ("filters", True),
                               ("user_namespace_isolated", False), ("pid_namespace_isolated", False),
                               ("no_new_privileges", False), ("forbidden_flags_absent", False)):
            value = result()
            value["witnesses"][0][field] = invalid
            with self.subTest(field=field), self.assertRaises(b.Refused):
                c.accept_result(json.dumps(value).encode(), RUN, 1001)
        value = result()
        value["witnesses"] *= 2
        with self.assertRaises(b.Refused):
            c.accept_result(json.dumps(value).encode(), RUN, 1001)
        value = result()
        value["process_security"]["apparmor"] = "unconfined"
        with self.assertRaises(b.Refused):
            c.accept_result(json.dumps(value).encode(), RUN, 1001)


class LaunchTests(unittest.TestCase):
    @patch.object(c, "hosted")
    def test_domain_session_removal_requires_the_live_ad_browser_identity(self, _hosted):
        state = runtime(None)
        spec = c.browser_case(c.AD)
        state.state["shard"] = "enterprise-ad"
        state.state[spec.state_key] = {**state.state["browser_container"], "container_id": CID}
        owned = dict(Id=CID, Image=state.state[spec.state_key]["image_id"],
                     Config=dict(Labels=c.case_labels(state, spec)))
        for mismatch in ({"Id": WORK_CID}, {"Image": "sha256:" + "f" * 64},
                         {"Config": {"Labels": c.case_labels(state, c.browser_case(WORK))}}):
            state.inspect.return_value = owned | mismatch
            with self.assertRaises(b.Refused):
                c.end_domain_sign_in(state)
            state.docker.assert_not_called()
        state.inspect.return_value = owned
        state.state[spec.state_key]["before"] = [CID]
        with self.assertRaises(b.Refused):
            c.end_domain_sign_in(state)
        state.docker.assert_not_called()
        state.state[spec.state_key]["before"] = []
        c.end_domain_sign_in(state)
        self.assertEqual([call.args[0] for call in state.docker.call_args_list], [
            ["exec", CID, "/usr/bin/kdestroy", "-c", "FILE:/tmp/oodhive-domain"],
            ["exec", CID, "/usr/bin/test", "!", "-e", "/tmp/oodhive-domain"],
        ])

    def test_mount_inspection_allows_only_two_exact_binds_and_private_tmpfs(self):
        output, inputs = Path("/private/case"), Path("/private/input")
        mounts = [dict(Type="bind", Source=str(output), Destination=c.CONTAINER_OUTPUT, RW=True),
                  dict(Type="bind", Source=str(inputs), Destination="/run/campaign-input", RW=False)]
        c.validate_mounts(mounts, output, inputs)
        c.validate_mounts(mounts + [dict(Type="tmpfs", Destination="/tmp", Source="", RW=True)], output, inputs)
        for extra in (dict(Type="volume", Source="foreign", Destination="/data", RW=True),
                      dict(Type="bind", Source="/var/run/docker.sock", Destination="/var/run/docker.sock", RW=True),
                      dict(Type="tmpfs", Destination="/run/campaign-input", Source="", RW=True)):
            with self.assertRaises(b.Refused):
                c.validate_mounts(mounts + [extra], output, inputs)
        changed = copy.deepcopy(mounts)
        changed[1]["RW"] = True
        with self.assertRaises(b.Refused):
            c.validate_mounts(changed, output, inputs)

    def test_host_network_is_explicit_and_all_other_policies_stay_closed(self):
        profile = c.trial.derive_seccomp(seccomp_baseline())
        value = configuration()
        value["HostConfig"]["NetworkMode"] = "host"
        value["HostConfig"]["SecurityOpt"].append("seccomp=" + json.dumps(profile))
        with self.assertRaises(b.Refused):
            c.trial.container_policy(value, 1001, 1001, expected_seccomp=profile)
        self.assertEqual(c.trial.container_policy(value, 1001, 1001,
            expected_seccomp=profile, expected_network="host")["network"], "host")
        for key, invalid in (("PidMode", "host"), ("CapAdd", ["SYS_ADMIN"]), ("ReadonlyRootfs", False), ("Privileged", True)):
            changed = copy.deepcopy(value)
            changed["HostConfig"][key] = invalid
            with self.assertRaises(b.Refused):
                c.trial.container_policy(changed, 1001, 1001, expected_seccomp=profile, expected_network="host")

    def test_arguments_mount_only_case_and_closed_inputs_never_host_secrets(self):
        env = dict(GITHUB_ACTIONS="true", GITHUB_JOB="e2e", GITHUB_REF="refs/heads/master", GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            r = runtime(root)
            profile = root / "seccomp.json"
            profile.write_text(json.dumps(c.trial.derive_seccomp(seccomp_baseline())))
            r.state["browser_container"].update(profile=str(profile), profile_sha256=b.sha(profile))
            with patch.dict(os.environ, {**env, "GH_TOKEN": "SECRET_SENTINEL", "HTTPS_PROXY": "SECRET_SENTINEL"}):
                args = c.create_arguments(r, root / "case", root / "input")
            rendered = " ".join(args)
            self.assertEqual(args[args.index("--network") + 1], "host")
            self.assertEqual(args.count("--mount"), 2)
            self.assertIn("dst=/run/campaign-input,readonly", rendered)
            self.assertIn("dst=" + c.CONTAINER_OUTPUT, rendered)
            self.assertEqual(args[args.index("--output") + 1], "/run/case")
            self.assertIn("--read-only", args)
            self.assertIn("--cap-drop ALL", rendered)
            self.assertNotIn("--pid", args)
            for forbidden in ("--privileged", "SYS_ADMIN", "SYS_CHROOT", "docker.sock", "kubeconfig", "SECRET_SENTINEL", "--pid=host", "--no-sandbox"):
                self.assertNotIn(forbidden, rendered)
            profile.write_text("changed")
            with patch.dict(os.environ, env), self.assertRaises(b.Refused):
                c.create_arguments(r, root / "case", root / "input")

    def test_context_contains_real_scenario_and_imports_not_an_application_build(self):
        for name in c.ADDITIONAL_FILES:
            self.assertTrue((CI.parent / name).is_file(), name)
        self.assertIn("scenarios/auth/oauth-browser.js", c.ADDITIONAL_FILES)
        self.assertIn("scenarios/pilots/work-connect.js", c.ADDITIONAL_FILES)
        self.assertIn("lib/summary.js", c.ADDITIONAL_FILES)
        self.assertIn("lib/campaign-target.js", c.ADDITIONAL_FILES)

    def test_staged_oauth_entrypoint_imports_without_the_checkout(self):
        with tempfile.TemporaryDirectory(prefix="k6-oauth-image-context-") as directory:
            root = Path(directory).resolve()
            package = root / "package"
            (package / "private").mkdir(parents=True)
            (package / "private/image.iid").write_text("sha256:" + "c" * 64, encoding="ascii")
            profile = root / "seccomp.json"
            profile.write_text("{}", encoding="ascii")
            tools = root / "tools"
            tools.mkdir()
            pins = {}
            for role, archive in (("k6", "k6.tar.gz"), ("chromium", "chromium.zip")):
                (tools / archive).touch()
                executable = tools / (role + "-bundle") / role
                executable.parent.mkdir()
                executable.touch()
                pins[role] = {"path": str(executable)}
            r = runtime(root)
            del r.state["browser_container"]
            r.observe_images = Mock()
            r.docker.side_effect = [b'["name=apparmor","name=seccomp,profile=builtin"]', b""]
            with patch.object(c, "hosted"), patch.object(c, "new_output", return_value=package), \
                 patch.object(c.browser_profile, "tools", return_value=pins), \
                 patch.object(c.trial, "acquire_seccomp", return_value=(profile, {}, {})), \
                 patch.object(os, "getuid", return_value=1001, create=True), \
                 patch.object(os, "getgid", return_value=1001, create=True):
                c.prepare(r, tools)
            context = package / "private/context"
            entrypoint = context / "ops/tests/k6/ci/campaign_browser.py"
            # Exercise the imports from the emitted build context, not the host checkout or site packages.
            child = subprocess.run([sys.executable, "-E", "-S", "-B", str(entrypoint), "--help"],
                                   cwd=context, capture_output=True, text=True, timeout=10)
            self.assertEqual(child.returncode, 0, child.stderr)
            self.assertIn("usage:", child.stdout)
            self.assertTrue((context / "ops/tests/k6/lib/browser-oauth.js").is_file())
            self.assertTrue((context / "ops/tests/k6/lib/browser-key.js").is_file())
            self.assertTrue((context / "ops/tests/k6/scenarios/pilots/work-connect.js").is_file())

    def test_container_executes_real_oauth_with_closed_environment_and_same_origins(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "private").mkdir()
            child = Mock(code=0, cleanup=True, sandbox=True, renderer_observed=True, sandbox_proof=result()["witnesses"])
            child.execute.return_value = 0
            pins = {name: dict(path="/opt/browser/" + name, version="pinned") for name in ("k6", "chromium")}
            with patch.object(c, "hosted"), patch.object(c, "private_path"), patch.object(Path, "is_file", return_value=True), \
                 patch.object(Path, "read_text", return_value=""), patch.object(c.browser_profile, "tools", return_value=pins), \
                 patch.object(c.trial, "process_security", return_value=result()["process_security"]), patch.object(c, "Child", return_value=child), \
                 patch.dict(os.environ, {"GH_TOKEN": "SENTINEL", "HTTPS_PROXY": "SENTINEL"}):
                self.assertEqual(c.in_container(output, RUN), 0)
            args, kwargs = child.execute.call_args
            self.assertTrue(Path(args[0][-1]).as_posix().endswith("scenarios/auth/oauth-browser.js"))
            self.assertNotIn("browser-sandbox-probe.js", " ".join(args[0]))
            self.assertEqual(kwargs["env"]["K6_ORIGIN"], "https://127.0.0.1:18443")
            self.assertEqual(Path(kwargs["env"]["K6_CAMPAIGN_FILE"]).as_posix(), "/run/campaign-input/target.json")
            self.assertNotIn("WORK_CONNECT_FIXTURE_FILE", kwargs["env"])
            self.assertNotIn("SENTINEL", json.dumps(kwargs["env"]))
            self.assertTrue(kwargs["browser"])
            stored = json.loads((output / "private/browser-result.json").read_text())
            self.assertEqual(c.accept_result(json.dumps(stored).encode(), RUN, 1001), stored)

    def test_work_connect_child_uses_only_fixed_pilot_inputs_and_requires_renderer(self):
        for observed in (True, False):
            with self.subTest(observed=observed), tempfile.TemporaryDirectory() as directory:
                output = Path(directory)
                (output / "private").mkdir()
                child = Mock(code=0, cleanup=True, sandbox=observed, renderer_observed=observed,
                             sandbox_proof=result()["witnesses"] if observed else [], stderr=b"")
                child.execute.return_value = 0
                pins = {name: dict(path="/opt/browser/" + name, version="pinned") for name in ("k6", "chromium")}
                with patch.object(c, "hosted"), patch.object(c, "private_path"), patch.object(Path, "is_file", return_value=True), \
                     patch.object(Path, "read_text", return_value=""), patch.object(c.browser_profile, "tools", return_value=pins), \
                     patch.object(c.trial, "process_security", return_value=result()["process_security"]), \
                     patch.object(c, "Child", return_value=child), patch.dict(os.environ, {"WORK_CONNECT_FIXTURE_FILE": "SENTINEL"}):
                    self.assertEqual(c.in_container(output, RUN, case=WORK), 0 if observed else 1)
                args, kwargs = child.execute.call_args
                self.assertTrue(Path(args[0][-1]).as_posix().endswith("scenarios/pilots/work-connect.js"))
                self.assertEqual(kwargs["timeout"], 140)
                self.assertTrue(kwargs["browser"])
                env = kwargs["env"]
                self.assertEqual((env["K6_CASE_ID"], env["K6_RUN_ID"], env["K6_ORIGIN"]), (WORK, RUN, "https://127.0.0.1:18446"))
                for key, name in (("K6_CAMPAIGN_FILE", "work-connect-target.json"),
                                  ("WORK_CONNECT_FIXTURE_FILE", "work-connect-fixture.json")):
                    self.assertEqual(Path(env[key]).as_posix(), "/run/campaign-input/" + name)
                raw = (output / "private/work-connect-browser-result.json").read_bytes()
                self.assertNotIn(b"SENTINEL", raw)
                self.assertEqual(c.accept_result(raw, RUN, 1001, case=WORK)["sandbox"], observed)

    def test_campaign_invokes_docker_and_still_receives_all_26_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "private").mkdir()
            (root / "public").mkdir()
            output = root / "private/auth-oauth-browser"
            (output / "private").mkdir(parents=True)
            summary = dict(version=1, run_id=RUN, phase="Chromium", cases=["auth-oauth-browser"], expected=1,
                           started=1, completed=1, iterations=1, requests=0,
                           checks={name: dict(passes=1, fails=0) for name in campaign.evidence.OAUTH_CHECKS})
            (output / "private/summary.json").write_text(json.dumps(summary))
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned") for role in ("k6", "chromium")},
                           completed_cases=[], process_evidence={})
            parent = campaign.Campaign(r)
            parent.publish = Mock()
            with patch.object(campaign, "new_output", return_value=output), patch.object(campaign, "sha", side_effect=fixture_sha), \
                 patch.object(campaign.browser_profile, "trust"), patch.object(c, "execute", return_value=result()) as launch, \
                 patch.object(campaign.Child, "execute", side_effect=AssertionError("native browser forbidden")):
                parent.scenario("auth-oauth-browser")
                launch.assert_called_once_with(r, output)
            self.assertEqual(r.state["completed_cases"], ["auth-oauth-browser"])
            self.assertTrue(r.state["process_evidence"]["auth-oauth-browser"]["sandbox"])
            self.assertEqual(json.loads((root / "public/cases/auth-oauth-browser.json").read_text()), summary)

    def test_failed_container_preserves_validated_child_cleanup_without_qualifying_oauth(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "private").mkdir()
            output = root / "private/auth-oauth-browser"
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned") for role in ("k6", "chromium")},
                           completed_cases=[], process_evidence={})
            observed = {**result(), "exit": 108, "sandbox": False, "renderer_observed": False,
                        "witnesses": [], "diagnostic": "SANDBOX_UNPROVEN"}

            def failure(*_):
                r.state["browser_container"]["result"] = c.accept_result(json.dumps(observed).encode(), RUN, 1001)
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            parent = campaign.Campaign(r)
            parent.publish = Mock()
            with patch.object(campaign, "new_output", return_value=output), patch.object(campaign, "sha", side_effect=fixture_sha), \
                 patch.object(campaign.browser_profile, "trust"), patch.object(c, "execute", side_effect=failure), self.assertRaises(b.Refused):
                parent.scenario("auth-oauth-browser")
            self.assertTrue(r.state["process_evidence"]["auth-oauth-browser"]["cleanup"])
            self.assertEqual(r.state["process_evidence"]["auth-oauth-browser"]["exit"], 108)
            self.assertFalse(r.state["completed_cases"])
            self.assertFalse(r.state["process_evidence"]["auth-oauth-browser"]["sandbox"])
            self.assertEqual(r.state["process_evidence"]["auth-oauth-browser"]["summary_status"], "missing")

    def test_bridge_failure_cannot_inherit_a_successful_oauth_result(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "private/cases" / WORK
            (output / "private").mkdir(parents=True)
            (root / "public").mkdir()
            r = runtime(root)
            r.cli = Mock()
            r.state["browser_container"]["result"] = result()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned")
                                  for role in ("k6", "chromium")},
                           completed_cases=["auth-oauth-browser"], process_evidence={})
            observed = dict(result(), qualification="WORK_CONNECT_BROWSER_EXECUTION",
                            exit=99, diagnostic="BROWSER_EXECUTION_FAILED")

            def failure(runtime, path, *, case):
                self.assertEqual((runtime, path, case), (r, output, WORK))
                runtime.state["work_connect_browser"] = {
                    "result": c.accept_result(json.dumps(observed).encode(), RUN, 1001, case=case)}
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            with patch.object(campaign, "new_output", return_value=output), \
                 patch.object(campaign, "sha", side_effect=fixture_sha), \
                 patch.object(campaign.browser_profile, "trust"), patch.object(c, "execute", side_effect=failure), \
                 self.assertRaisesRegex(b.Refused, "E2E_BROWSER_CONTAINER_FAILED"):
                campaign.Campaign(r).scenario(WORK)
            self.assertEqual(r.state["completed_cases"], ["auth-oauth-browser"])
            self.assertEqual(r.state["process_evidence"][WORK]["exit"], 99)
            self.assertTrue(r.state["process_evidence"][WORK]["cleanup"])
            self.assertEqual(r.state["work_connect_browser"]["result"]["diagnostic"], "BROWSER_EXECUTION_FAILED")
            self.assertFalse((root / "public/cases" / (WORK + ".json")).exists())

    def test_federated_return_receipt_is_bounded_and_rejects_private_or_unrelated_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json.federation.json"
            observed = dict(oidc=False, authorize=303, provider=200, post=303, status=303, callbacks=1,
                            landing=200, page=1, test=202, start=200, challenge=200, guard=200, review=1,
                            navigation=True, code=True, returned=True, account=True, finish=200, enabled=200)
            valid = dict(observed, case=c.LDAP, run_id=RUN)
            path.write_text(json.dumps(valid), encoding="utf-8")
            self.assertEqual(campaign.read_federation_observation(path, RUN, c.LDAP), observed)
            for invalid in (dict(url="private"), dict(code="private"), dict(run_id="stale"),
                             dict(post=True), dict(authorize=600), dict(callbacks=11), dict(oidc=0), dict(page=7),
                             dict(challenge=99), dict(guard="private"), dict(review=True), dict(review=10)):
                path.write_text(json.dumps(valid | invalid), encoding="utf-8")
                self.assertIsNone(campaign.read_federation_observation(path, RUN, c.LDAP))

    def test_failed_ldap_return_reports_only_current_status_and_closed_proof_phase(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "private/cases" / c.LDAP
            (output / "private").mkdir(parents=True)
            for hop, run in (("directory", RUN), ("callback", "stale")):
                path = output / f"private/summary.json.ldap-{hop}.json"
                path.write_text(json.dumps(dict(case=c.LDAP, run_id=run, status=400)), encoding="utf-8")
            observation = dict(oidc=False, authorize=303, provider=200, post=303, status=303, callbacks=1,
                               landing=0, page=5, test=202, start=200, challenge=0, guard=0, review=0,
                               navigation=True, code=True, returned=False, account=False, finish=0, enabled=0)
            (output / "private/summary.json.federation.json").write_text(
                json.dumps(dict(observation, case=c.LDAP, run_id=RUN)), encoding="utf-8")
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned")
                                  for role in ("k6", "chromium")}, values={"database": "k6_" + RUN},
                           completed_cases=[WORK], process_evidence={})
            parent = campaign.Campaign(r)
            parent.publish = Mock()
            parent.sql = Mock(side_effect=["passed", "pending"])

            def failure(*_, **kwargs):
                r.state["ldap_browser"] = {"result": dict(result(), exit=99)}
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            with patch.object(campaign, "new_output", return_value=output), \
                 patch.object(campaign, "sha", side_effect=fixture_sha), patch.object(campaign.browser_profile, "trust"), \
                 patch.object(c, "execute", side_effect=failure), self.assertRaises(b.Refused):
                parent.scenario(c.LDAP)
            observed = r.state["process_evidence"][c.LDAP]
            self.assertEqual(observed["test_directory_status"], 400)
            self.assertNotIn("test_callback_status", observed)
            self.assertEqual(observed["bridge_proof_phase"], "pending")
            self.assertEqual(observed["federation_observation"], observation)
            self.assertEqual(observed["federated_test_result"], "passed")
            self.assertIn("c.slug_hash=sha256('lyra'::bytea)", parent.sql.call_args_list[0].args[0])
            self.assertEqual(r.state["completed_cases"], [WORK])

    def test_failed_ldap_revoked_mfa_reports_only_a_bounded_observation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "private/cases" / c.LDAP
            (output / "private").mkdir(parents=True)
            receipt = output / "private/summary.json.revoked-mfa.json"
            observation = dict(case=c.LDAP, run_id=RUN, status=409, alert=True, started=1, failed=0,
                               error="none", single=True, reason=False, signed_out=True)
            receipt.write_text(json.dumps(observation), encoding="utf-8")
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned")
                                  for role in ("k6", "chromium")}, values={"database": "k6_" + RUN},
                           completed_cases=[WORK], process_evidence={})
            parent = campaign.Campaign(r)
            parent.publish = Mock()
            parent.sql = Mock(return_value="pending")

            def failure(*_, **kwargs):
                r.state["ldap_browser"] = {"result": dict(result(), exit=99)}
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            with patch.object(campaign, "new_output", return_value=output), \
                 patch.object(campaign, "sha", side_effect=fixture_sha), patch.object(campaign.browser_profile, "trust"), \
                 patch.object(c, "execute", side_effect=failure), self.assertRaises(b.Refused):
                parent.scenario(c.LDAP)
            observed = r.state["process_evidence"][c.LDAP]
            self.assertEqual(observed["revoked_mfa_observation"],
                             {key: value for key, value in observation.items() if key not in ("case", "run_id")})
            for invalid in ({**observation, "run_id": "stale"}, {**observation, "started": True},
                            {**observation, "alert": 1}, {**observation, "error": "net::ERR_RAW"},
                            {**observation, "extra": "SENTINEL"}, {**observation, "status": 42}):
                with self.subTest(invalid=invalid):
                    receipt.write_text(json.dumps(invalid), encoding="utf-8")
                    self.assertIsNone(campaign.read_revoked_mfa_observation(receipt, RUN, c.LDAP))

    def test_failed_ldap_refusal_reports_challenge_and_complete_observation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "private/cases" / c.LDAP
            (output / "private").mkdir(parents=True)
            receipt = output / "private/summary.json.refusal.json"
            observation = dict(
                case=c.LDAP, run_id=RUN, status=0, attempt="cancel", key=False,
                ch_started=1, ch_failed=0, ch_finished=1, ch_status=409,
                co_started=0, co_failed=0, co_finished=0, co_error="none",
                co_alert="work_rejected", early_fail=False, oracle_status=0,
                returned=True, signed_out=True, single=False, envelope=False, reason=False,
            )
            receipt.write_text(json.dumps(observation, separators=(",", ":")), encoding="utf-8")
            self.assertLessEqual(len(receipt.read_bytes()), 512)
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned")
                                  for role in ("k6", "chromium")}, values={"database": "k6_" + RUN},
                           completed_cases=[WORK], process_evidence={})
            parent = campaign.Campaign(r)
            parent.publish = Mock()
            parent.sql = Mock(return_value="pending")

            def failure(*_, **kwargs):
                r.state["ldap_browser"] = {"result": dict(result(), exit=99)}
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            with patch.object(campaign, "new_output", return_value=output), \
                 patch.object(campaign, "sha", side_effect=fixture_sha), patch.object(campaign.browser_profile, "trust"), \
                 patch.object(c, "execute", side_effect=failure), self.assertRaises(b.Refused):
                parent.scenario(c.LDAP)
            observed = r.state["process_evidence"][c.LDAP]
            self.assertEqual(observed["refusal_observation"],
                             {key: value for key, value in observation.items() if key not in ("case", "run_id")})
            for invalid in (
                {**observation, "run_id": "stale"}, {**observation, "attempt": "unknown"},
                {**observation, "key": 1}, {**observation, "early_fail": 1},
                {**observation, "co_error": "net::ERR_RAW"}, {**observation, "co_alert": "raw alert text"},
                {**observation, "ch_started": True},
                {**observation, "ch_started": 11}, {**observation, "status": 42},
                {**observation, "oracle_status": 42}, {**observation, "ch_status": 42},
                {**observation, "extra": "SENTINEL"},
            ):
                with self.subTest(invalid=invalid):
                    receipt.write_text(json.dumps(invalid), encoding="utf-8")
                    self.assertIsNone(campaign.read_refusal_observation(receipt, RUN, c.LDAP))

    def test_threshold_exit_keeps_partial_counts_without_publishing_success(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "private/auth-oauth-browser"
            (output / "private").mkdir(parents=True)
            case = "auth-oauth-browser"
            partial = dict(version=1, run_id=RUN, phase="Chromium", cases=[case], expected=1,
                           started=1, completed=None, iterations=1, requests=0,
                            checks={"registration-start": dict(passes=0, fails=1)})
            (output / "private/summary.json").write_text(json.dumps(partial), encoding="utf-8")
            logout = dict(case=case, run_id=RUN, status=503, phase="final", no_store=False)
            receipt = output / "private/summary.json.logout.json"
            receipt.write_text(json.dumps(logout), encoding="utf-8")
            entry = dict(case=case, run_id=RUN, status=0, expected_url=False, navigation="timeout")
            entry_path = output / "private/summary.json.entry.json"
            entry_path.write_text(json.dumps(entry), encoding="utf-8")
            r = runtime(root)
            r.cli = Mock()
            r.state.update(tools={role: dict(path="/unexecuted/" + role, sha256="hash", version="pinned") for role in ("k6", "chromium")},
                           completed_cases=[], process_evidence={})

            def failure(*_):
                r.state["browser_container"]["result"] = {**result(), "exit": 99, "diagnostic": "BROWSER_EXECUTION_FAILED"}
                raise b.Refused("E2E_BROWSER_CONTAINER_FAILED")

            parent = campaign.Campaign(r)
            parent.publish = Mock()
            with patch.object(campaign, "new_output", return_value=output), patch.object(campaign, "sha", side_effect=fixture_sha), \
                 patch.object(campaign.browser_profile, "trust"), patch.object(c, "execute", side_effect=failure), self.assertRaises(b.Refused):
                parent.scenario(case)
            observed = r.state["process_evidence"][case]
            self.assertEqual((observed["exit"], observed["summary_status"], observed["failed_summary"]),
                             (99, "captured", partial))
            self.assertEqual(observed["logout_observation"],
                             {key: value for key, value in logout.items() if key not in ("case", "run_id")})
            self.assertEqual(observed["entry_observation"],
                             {"status": 0, "expected_url": False, "navigation": "timeout"})
            for change in ({"run_id": "stale"}, {"status": 601}, {"expected_url": 1},
                           {"navigation": "private text"}, {"url": "private text"}):
                entry_path.write_text(json.dumps(entry | change), encoding="utf-8")
                self.assertIsNone(campaign.read_entry_observation(entry_path, RUN, case))
            for invalid in ({**logout, "run_id": "stale"}, {**logout, "phase": "unknown"},
                            {**logout, "no_store": 1}, {**logout, "status": 42},
                            {**logout, "extra": "SENTINEL"}):
                with self.subTest(invalid=invalid):
                    receipt.write_text(json.dumps(invalid), encoding="utf-8")
                    self.assertIsNone(campaign.read_oauth_logout_observation(receipt, RUN, case))
            self.assertEqual(r.state["stage"], "scenario:" + case)
            self.assertEqual(r.state["completed_cases"], [])
            parent.publish.assert_called_once_with("processes.json", {case: observed})

    def test_startup_diagnostics_are_closed_and_short_paths_bound_socket_names(self):
        for raw in (b"Socket path too long: /private/SENTINEL", b"File name too long /private/SENTINEL"):
            self.assertEqual(c.browser_profile.native_diagnostic(raw)["causes"], ["UNIX_SOCKET_PATH_TOO_LONG"])
        value = result()
        value["startup"] = dict(browser="NATIVE_CAUSE_UNCLASSIFIED", causes=["UNIX_SOCKET_PATH_TOO_LONG"])
        c.accept_result(json.dumps(value).encode(), RUN, 1001)
        value["startup"]["causes"] = ["SENTINEL"]
        with self.assertRaises(b.Refused):
            c.accept_result(json.dumps(value).encode(), RUN, 1001)
        self.assertLess(len(c.CONTAINER_OUTPUT + "/tmp/.org.chromium.Chromium.XXXXXX/SingletonSocket"), 108)


class DualBrowserTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.r = runtime(root)
        self.private = root / "private"
        (self.private / "pki").mkdir(parents=True)
        for name in ("pki/ca-bundle.crt", "options.json", "target.json", "work-connect-target.json", "work-connect-fixture.json"):
            (self.private / name).write_bytes(b"SENTINEL" if "fixture" in name else b"{}")
        self.oauth = self.private / "cases/auth-oauth-browser"
        self.work = self.private / "cases" / WORK
        for output in (self.oauth, self.work):
            (output / "private").mkdir(parents=True)
        profile = root / "seccomp.json"
        self.profile = c.trial.derive_seccomp(seccomp_baseline())
        profile.write_text(json.dumps(self.profile), encoding="utf-8")
        self.r.state["browser_container"].update(profile=str(profile), profile_sha256=b.sha(profile))
        stack.enter_context(patch.object(c, "ROOT", root))
        stack.enter_context(patch.object(c, "hosted"))
        stack.enter_context(patch.object(Path, "read_text", return_value="boot"))
        stack.enter_context(patch.dict(os.environ, dict(GITHUB_ACTIONS="true", GITHUB_JOB="e2e", GITHUB_REF="refs/heads/master",
                                                       GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="1")))
        self.live = {}
        self.r.container_ids.side_effect = lambda: set(self.live)
        self.r.inspect.side_effect = self.live.__getitem__
        self.r.docker.side_effect = self.docker
        self.privileged = False

    def docker(self, args, **kwargs):
        if args[0] == "create":
            work = "--case" in args
            identity, output = (WORK_CID, self.work) if work else (CID, self.oauth)
            if work:
                self.assertEqual(args[args.index("--case") + 1], WORK)
            self.assertNotIn("SENTINEL", " ".join(args))
            self.assertIn(self.r.state["browser_container"]["image_id"], args)
            inputs = self.private / ("work-connect-browser-input" if work else "browser-input")
            self.assertIn(f"type=bind,src={inputs},dst=/run/campaign-input,readonly", args)
            self.assertIn(f"type=bind,src={output},dst=/run/case", args)
            labels = dict(args[i+1].split("=", 1) for i, flag in enumerate(args) if flag == "--label")
            prefix = "aiforall.dev/work-connect-browser-" if work else "aiforall.dev/oauth-browser-"
            self.assertEqual(labels, {prefix + "campaign": RUN, prefix + "run": "123", prefix + "attempt": "1"})
            value = configuration()
            value["Config"]["Labels"] = labels
            value["HostConfig"].update(NetworkMode="host", Privileged=self.privileged)
            value["HostConfig"]["SecurityOpt"].append("seccomp=" + json.dumps(self.profile))
            value.update(Id=identity, Image=self.r.state["browser_container"]["image_id"], State=dict(Running=False),
                         Mounts=[dict(Type="bind", Source=str(output), Destination="/run/case", RW=True),
                                 dict(Type="bind", Source=str(inputs), Destination="/run/campaign-input", RW=False)])
            self.live[identity] = value
            return identity.encode()
        if args[0] == "wait":
            work = args[1] == WORK_CID
            path = self.work / "private/work-connect-browser-result.json" if work else self.oauth / "private/browser-result.json"
            proof = result()
            if work:
                proof["qualification"] = "WORK_CONNECT_BROWSER_EXECUTION"
            path.write_bytes(json.dumps(proof).encode())
            return b"0"
        if args[0] == "rm":
            del self.live[args[1]]
        return b""

    def test_one_image_two_private_cases_and_no_replays(self):
        self.assertEqual(c.execute(self.r, self.oauth), result())
        work = c.execute(self.r, self.work, case=WORK)
        self.assertEqual(work["qualification"], "WORK_CONNECT_BROWSER_EXECUTION")
        self.assertEqual(self.r.state["browser_container"]["result"], result())
        self.assertEqual(self.r.state["work_connect_browser"]["result"], work)
        common = {"options.json", "ca-bundle.crt"}
        self.assertEqual({p.name for p in (self.private / "browser-input").iterdir()}, common | {"target.json"})
        inputs = self.private / "work-connect-browser-input"
        self.assertEqual({p.name for p in inputs.iterdir()}, common | {"work-connect-target.json", "work-connect-fixture.json"})
        self.assertEqual((inputs / "work-connect-fixture.json").read_bytes(), b"SENTINEL")
        for case, output in (("auth-oauth-browser", self.oauth), (WORK, self.work), ("../unlisted.js", self.work)):
            with self.subTest(case=case), self.assertRaises(b.Refused):
                c.execute(self.r, output, case=case)
        c.clean(self.r)
        self.assertFalse(self.live)
        rows = c.browser_receipts(self.r)
        self.assertEqual([(row["owner"], row["id"]) for row in rows if row["event"] == "created"],
                         [(c.OWNER, CID), ("k6-ci-work-connect-browser", WORK_CID)])
        self.assertNotIn("SENTINEL", json.dumps([rows, self.r.state]))
        self.assertEqual(sum(call.args[0][0] == "create" for call in self.r.docker.call_args_list), 2)

    def test_pre_start_refusal_cleans_both_cases_and_preserves_attempts(self):
        self.privileged = True
        for case, output, key in ((WORK, self.work, "work_connect_browser"), ("auth-oauth-browser", self.oauth, "browser_container")):
            with self.subTest(case=case):
                with self.assertRaises(b.Refused):
                    c.execute(self.r, output, case=case)
                self.assertFalse(self.live)
                self.assertEqual(self.r.state[key]["cleanup"], "PASS")
                self.assertNotIn("result", self.r.state[key])
                with self.assertRaises(b.Refused):
                    c.execute(self.r, output, case=case)
        self.assertNotIn("start", [call.args[0][0] for call in self.r.docker.call_args_list])

    def test_missing_work_fixture_cannot_fall_back_to_oauth_or_retry(self):
        fixture = self.private / "work-connect-fixture.json"
        fixture.unlink()
        with self.assertRaises(b.Refused):
            c.execute(self.r, self.work, case=WORK)
        fixture.write_bytes(b"SENTINEL")
        with self.assertRaises(b.Refused):
            c.execute(self.r, self.work, case=WORK)
        self.assertNotIn("create", [call.args[0][0] for call in self.r.docker.call_args_list])
        self.assertEqual(c.execute(self.r, self.oauth), result())

    def test_receipt_rejects_foreign_owner_and_unpublishable_fields(self):
        c.execute(self.r, self.work, case=WORK)
        path = self.private / "work-connect-browser-docker-resources.jsonl"
        rows = path.read_bytes().splitlines()
        for change in (dict(owner=c.OWNER), dict(event="SENTINEL"), dict(extra="SENTINEL"), dict(timestamp="SENTINEL")):
            path.write_bytes(json.dumps({**json.loads(rows[0]), **change}).encode() + b"\n")
            with self.subTest(change=change), self.assertRaises(b.Refused):
                c.browser_receipts(self.r)

    def test_wrong_labels_block_only_foreign_container_cleanup(self):
        with patch.object(c, "clean"):
            c.execute(self.r, self.oauth)
            c.execute(self.r, self.work, case=WORK)
        labels = self.live[CID]["Config"]["Labels"]
        labels.update(self.live[WORK_CID]["Config"]["Labels"])
        with self.assertRaises(b.Refused):
            c.clean(self.r)
        self.assertEqual(set(self.live), {CID})
        self.assertEqual(self.r.state["work_connect_browser"]["cleanup"], "PASS")


class CleanupTests(unittest.TestCase):
    def test_browser_cleanup_failure_blocks_parent_even_if_kind_cleanup_passes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "private").mkdir()
            (root / "public").mkdir()
            r = runtime(root)
            r.state.update(verdict="PASS", restoration="NOT_REQUIRED", process_evidence={}, completed_cases=[], tools={},
                images=dict(target_sha="t", sdk_sha="s", harness_sha="h", roles={}))
            r.close = Mock(return_value=dict(status="PASS", owned_running=0))
            r.receipts = Mock(return_value=[])
            parent = campaign.Campaign(r)
            parent.restore = Mock()
            parent.publish = Mock()
            with patch.object(c, "clean", side_effect=b.Refused("E2E_BROWSER_STOP_UNPROVEN")), \
                 patch.object(c, "browser_receipts", return_value=[]), patch.dict(os.environ, {"GITHUB_SHA": "h"}):
                campaign.finish(parent)
            self.assertEqual(r.state["verdict"], "FAIL")
            self.assertEqual(r.state["cleanup"]["status"], "FAIL")
            self.assertIn("BROWSER_CONTAINER_CLEANUP_UNPROVEN", r.state["cleanup"]["errors"])

    def test_received_container_only_is_stopped_and_removed_then_cleanup_is_idempotent(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            r = runtime(root)
            r.state["browser_container"]["container_id"] = CID
            rows = [dict(kind="container", event="created", id=CID, owner=c.OWNER,
                         run_id="123", run_attempt="1", campaign=RUN, safe_to_delete="no")]
            r.container_ids.side_effect = [{CID}, set(), set(), set()]
            r.inspect.side_effect = [dict(Id=CID, Image=r.state["browser_container"]["image_id"], State=dict(Running=True),
                Config=dict(Labels={"aiforall.dev/oauth-browser-campaign": RUN, "aiforall.dev/oauth-browser-run": "123",
                                    "aiforall.dev/oauth-browser-attempt": "1"})), dict(State=dict(Running=False))]
            with patch.object(c, "hosted"), patch.object(Path, "read_text", return_value="boot"), \
                 patch.object(c, "ROOT", root), patch.object(c, "browser_receipts", return_value=rows), patch.object(c, "record") as record:
                c.clean(r)
                c.clean(r)
                r.docker.assert_any_call(["stop", "--time", "20", CID], timeout=30)
                r.docker.assert_any_call(["rm", CID])
                self.assertEqual([call.args[1] for call in record.call_args_list], ["stopped", "reclassified", "removed"])
            self.assertEqual(r.state["browser_container"]["cleanup"], "PASS")

    def test_missing_conflicting_and_foreign_receipts_never_delete(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for rows, before in (([], []), ([dict(kind="container", event="created", id=CID, owner="foreign")], []),
                                 ([dict(kind="container", event="created", id=CID)], [CID])):
                r = runtime(root)
                r.state["browser_container"].update(container_id=CID, before=before)
                with patch.object(c, "hosted"), patch.object(Path, "read_text", return_value="boot"), \
                     patch.object(c, "ROOT", root), patch.object(c, "browser_receipts", return_value=rows), self.assertRaises(b.Refused):
                    c.clean(r)
                r.docker.assert_not_called()


if __name__ == "__main__":
    unittest.main()
