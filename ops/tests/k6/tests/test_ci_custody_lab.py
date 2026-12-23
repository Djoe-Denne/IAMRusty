"""Verify the hosted KMS fixture's ownership and credential boundaries offline."""
import json
from contextlib import contextmanager
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch
from uuid import UUID

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "ops/tests/k6/ci"))
from binaries import Refused
import custody_backup as backup
import custody_lab as lab
import evidence
import pki


class CustodyTests(unittest.TestCase):
    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        run = "a" * 32
        self.parent = Mock(root=Path(private.name))
        self.parent.state = {"name": "k6-" + run, "run_id": run, "values": {"database": "k6_" + run}}
        self.parent.custody_source = {"k6.toml": "[server]\nport=0\n", "other-file": b"private"}
        self.parent.work_tenants = tuple(str(UUID(int=index)) for index in (1, 2, 3))
        self.parent.archive_admin = {"id": str(UUID(int=4))}
        self.name = self.parent.state["name"]
        self.origin = "https://" + self.name + "-transit." + lab.NS + ".svc.cluster.local:8443"
        self.authority = Mock()
        self.authority.provision.side_effect = lambda name: "restricted-" + name
        self.metadata = {"type": "aes256-gcm96", "latest_version": 1, "derived": True,
                         "exportable": False, "allow_plaintext_backup": False,
                         "deletion_allowed": False, "convergent_encryption": False}
        self.authority.metadata.side_effect = lambda name, _: dict(self.metadata, name=name)
        self.parent.r.k.side_effect = lambda args: (b"specific-uid" if args[:2] == ["get", "secret"] else
                                                    b'[{"name":"tls"},{"name":"config"}]')
        self.parent.receipt.side_effect = lambda kind, name: {"name": name, "uid": "specific-uid"}
        self.parent.pod.return_value = {"spec": {"volumes": [
            {"name": "config", "secret": {"secretName": self.name + "-companions-hive-kms"}}]}}

    def test_isolated_listener_has_no_root_material_and_only_hive_ingress(self):
        root = self.parent.root / "private/pki"
        root.mkdir(parents=True)
        for suffix in ("key", "crt"):
            (root / ("transit." + suffix)).write_bytes(b"fixture")
        with patch.object(lab, "Authority", return_value=self.authority):
            provider, origin = lab._deploy(self.parent)
        self.assertIs(provider, self.authority)
        self.assertEqual(origin, self.origin)
        self.authority.initialize.assert_called_once_with()
        self.parent.forward.assert_called_once_with("transit", lab.PORT, 8443)
        files = self.parent.secret.call_args.args[1]
        self.assertEqual(set(files), {"server.json", "transit.crt", "transit.key"})
        self.assertEqual(json.loads(files["server.json"])["storage"], {"inmem": {}})
        resources = {call.args[0]["kind"]: call.args[0]["spec"] for call in self.parent.create.call_args_list}
        ingress, = resources["NetworkPolicy"]["ingress"]
        self.assertEqual(ingress["from"][0]["podSelector"]["matchLabels"]["aiforall.dev/k6-role"], "mesh-hive")
        self.assertEqual(resources["NetworkPolicy"]["egress"], [])
        spec = resources["Deployment"]["template"]["spec"]
        self.assertFalse(spec["automountServiceAccountToken"])
        self.assertEqual(spec["containers"][0]["image"], lab.IMAGE)
        self.assertRegex(lab.IMAGE, r"^openbao/openbao:2\.6\.2@sha256:[0-9a-f]{64}$")
        sans = pki.identities(self.parent.state["run_id"], companion_mesh=True)["transit"]
        self.assertEqual(sans, ["DNS:" + self.origin[8:-5], "IP:127.0.0.1"])

    def test_only_the_approved_receiver_gets_exactly_scoped_profiles(self):
        tenants = self.parent.work_tenants
        references = lab._activate(self.parent, self.authority, self.origin, tenants)
        self.assertEqual(set(references), set(lab.MODES))
        self.assertEqual(len(set(references.values())), 3)
        name, files = self.parent.secret.call_args.args
        config = tomllib.loads(files["k6.toml"])
        self.assertEqual(config["server"]["port"], 0)
        self.assertEqual(files["other-file"], b"private")
        for mode, org, item in zip(lab.MODES, tenants, config["custody"], strict=True):
            self.assertEqual(item["reference"], references[mode])
            self.assertEqual(item["tls_group"], "X25519MLKEM768")
            self.assertEqual(item["origin"], self.origin)
            self.assertEqual(item.get("organization"), None if mode == "shared" else org)
            self.assertEqual(files["wrap-" + mode], "restricted-test-" + mode)
        args, = [call.args[0] for call in self.parent.r.k.call_args_list if call.args[0][0] == "patch"]
        operations = json.loads(args[args.index("-p") + 1])
        self.assertEqual(operations[0], {"op": "test", "path": "/metadata/uid", "value": "specific-uid"})
        self.assertEqual(operations[2]["value"], self.name + "-companions-hive")
        self.assertEqual(operations[3]["value"]["secret"]["secretName"], name)
        self.assertNotIn("restricted-", json.dumps([references, self.parent.state, operations]))

    def test_iam_has_a_distinct_provider_role_and_tls_identity(self):
        root = self.parent.root / "private/pki"
        root.mkdir(parents=True)
        for suffix in ("key", "crt"):
            (root / ("verifier." + suffix)).write_bytes(b"verifier-only")
        files = {"development.toml": "", "k6.toml": ""}
        with patch.object(lab, "Authority", return_value=self.authority), \
                patch.object(lab.password_authority, "provision", return_value="restricted-iam"):
            provider, reference = lab.configure_verifier(self.parent, files)
        self.assertIs(provider, self.authority)
        self.parent.forward.assert_called_once_with("verifier", lab.VERIFIER_PORT, 8443)
        self.assertNotEqual(lab.VERIFIER_PORT, lab.PORT)
        pod_files = self.parent.secret.call_args.args[1]
        self.assertEqual(pod_files["transit.key"], b"verifier-only")
        self.assertEqual(json.loads(pod_files["server.json"])["listener"]["tcp"]["tls_min_version"], "tls13")
        ingress, = self.parent.create.call_args_list[0].args[0]["spec"]["ingress"]
        allowed, = ingress["from"]
        self.assertEqual(allowed["podSelector"]["matchLabels"], {
            "aiforall.dev/k6-run": self.parent.state["run_id"], "aiforall.dev/k6-role": "iam"})
        self.assertEqual(files["password.token"], "restricted-iam")
        self.assertEqual(files["k6.toml"], files["development.toml"])
        policy = tomllib.loads(files["k6.toml"])["password_verifier"]
        self.assertEqual(policy["profile"], "standard")
        self.assertEqual(policy["tls_group"], "X25519MLKEM768")
        self.assertEqual(policy["key_id"], reference)
        self.assertEqual(policy["workers"], 2)
        self.assertEqual(policy["origin"], self.origin.replace("-transit.", "-verifier."))
        self.assertNotIn("restricted-iam", json.dumps([policy, self.parent.state, self.parent.custody_source],
                                                        default=str))
        with self.assertRaisesRegex(Refused, "VERIFIER_SCOPE"):
            lab.configure_verifier(self.parent, files)

    def test_password_outage_requires_no_debit_and_no_extra_session(self):
        case = "auth-browser-password-binding"
        self.parent.verifier = self.authority, str(UUID(int=5))
        account = {"id": str(UUID(int=4)), "email": f'{self.parent.state["run_id"]}-{case}@example.invalid'}
        baseline = evidence.PASSWORD_BINDING_CORRELATION
        live = {**baseline, "active": 1}

        @contextmanager
        def phases(steps, apply, _failure):
            self.assertEqual(steps, ("refuse", "allow"))
            apply("refuse")
            yield {"port": 18454, "tickets": ["a" * 43, "b" * 43]}
            apply("allow")

        for observed in (live, {**live, "failures": 1}, {**live, "active": 2}, {**live, "protected": True}):
            self.parent.sql.side_effect = [json.dumps(s) for s in (baseline, live, observed, baseline)]
            with patch.object(lab, "operator_phases", phases), patch.object(lab.password_authority, "authorize") as acl:
                if observed is live:
                    self.assertEqual(lab.run_binding(self.parent, account, case), baseline)
                    self.assertEqual([call.args[1] for call in acl.call_args_list], [False, True])
                else:
                    with self.assertRaisesRegex(Refused, "VERIFIER_(OUTAGE_STATE|WRITER_TYPES)"):
                        lab.run_binding(self.parent, account, case)
            self.assertNotIn("phases", account)

    def test_wrong_profile_or_receiver_never_yields_an_admitted_fixture(self):
        self.metadata["exportable"] = True
        with self.assertRaisesRegex(Refused, "KEY_POLICY"):
            lab._activate(self.parent, self.authority, self.origin, self.parent.work_tenants)
        self.parent.secret.assert_not_called()
        self.metadata["exportable"] = False
        self.parent.pod.return_value = {"spec": {"volumes": []}}
        with self.assertRaisesRegex(Refused, "RECEIVER"):
            lab._activate(self.parent, self.authority, self.origin, self.parent.work_tenants)
        self.parent.work_tenants = self.parent.work_tenants[:2]
        with self.assertRaisesRegex(Refused, "SCOPE"):
            lab.run(self.parent, {}, evidence.CUSTODY_CASE, evidence.CUSTODY_CORRELATION)
        self.parent.scenario.assert_not_called()

    def test_only_the_reconfigured_hive_pod_can_witness_the_transit_tls_endpoint(self):
        pod = {"metadata": {"name": "hive-fixture", "uid": "original"}}
        self.parent.pod.return_value = pod
        self.parent.r.k.side_effect = None
        self.parent.r.k.return_value = b"200"
        lab._transport(self.parent, self.origin)
        args = self.parent.r.k.call_args.args[0]
        self.assertEqual(args[:5], ["exec", "hive-fixture", "-c", "hive", "--"])
        self.assertEqual(args[-1], self.origin + "/v1/sys/health")
        self.assertIn("/app/certs/ca.crt", args)
        self.assertNotIn("--insecure", args)
        self.assertNotIn("--location", args)
        self.assertNotIn("token", " ".join(args))
        with self.assertRaisesRegex(Refused, "ORIGIN"):
            lab._transport(self.parent, self.origin + "/other")
        self.parent.r.k.return_value = b"503"
        with self.assertRaisesRegex(Refused, "HEALTH"):
            lab._transport(self.parent, self.origin)
        self.parent.r.k.return_value = b"200"
        self.parent.pod.side_effect = [pod, {"metadata": {"name": "hive-fixture", "uid": "replacement"}}]
        with self.assertRaisesRegex(Refused, "RECEIVER"):
            lab._transport(self.parent, self.origin)

    def test_failed_checks_only_export_closed_operator_outcomes(self):
        self.parent.sql.return_value = "shared|verify|provider_unavailable"
        self.assertEqual(lab.failure_observation(self.parent), "shared|verify|provider_unavailable")
        for item in ("shared|verify|private-sentinel", "shared|unexpected|passed",
                     "not-a-mode|verify|passed", "shared|verify|passed\nleak", ""):
            self.parent.sql.return_value = item
            self.assertEqual(lab.failure_observation(self.parent), "unavailable")
        self.parent.sql.side_effect = Refused("private-sentinel")
        self.assertEqual(lab.failure_observation(self.parent), "unavailable")

    def test_browser_check_observation_projects_only_closed_stage_and_body_len(self):
        self.parent.pod.return_value = {"metadata": {"name": "k6-browser-check-pod"}}
        self.parent.r.k.side_effect = None
        self.parent.r.k.return_value = (
            b"2026-12-23T18:00:00Z WARN ext_authz::browser: browser check denied "
            b"stage=payload_hash body_len=0\n"
        )
        self.assertEqual(lab.browser_check_observation(self.parent), "payload_hash:0")
        for noisy in (
            b"browser check denied stage=unknown body_len=12\n",
            b"browser check denied stage=payload_hash body_len=private-sentinel\n",
            b"normal info log line\n",
        ):
            self.parent.r.k.return_value = noisy
            self.assertEqual(lab.browser_check_observation(self.parent), "none")
        self.parent.r.k.side_effect = Refused("private-sentinel")
        self.assertEqual(lab.browser_check_observation(self.parent), "unavailable")

    def test_replaced_secret_never_admits_a_rollout_or_a_browser(self):
        for stage in ("existing", "replacement", "after-rollout"):
            with self.subTest(stage=stage):
                def responses():
                    yield b"replaced" if stage == "existing" else b"specific-uid"
                    yield b"replaced" if stage == "replacement" else b"specific-uid"
                    yield b'[{"name":"config"}]'
                    yield b"deployment"
                    yield b"replaced"

                self.parent.reset_mock()
                self.parent.r.k.side_effect = responses()
                with self.assertRaisesRegex(Refused, "SECRET_CHANGED"):
                    lab._activate(self.parent, self.authority, self.origin, self.parent.work_tenants)
                self.assertEqual(self.parent.rollout.call_count, int(stage == "after-rollout"))
                self.parent.pod.assert_not_called()

    def test_catalogue_orders_provider_setup_before_any_directory_grant(self):
        cases = list(evidence.CATALOG)
        self.assertLess(cases.index("auth-work-organizations"), cases.index(evidence.CUSTODY_CASE))
        self.assertLess(cases.index(evidence.CUSTODY_CASE), cases.index(evidence.LDAP_CASE))
        entry = evidence.CATALOG[evidence.CUSTODY_CASE]
        self.assertEqual(len(entry["checks"]), 128)
        self.assertEqual(entry["requests"], (62 + 29 + 5 + 2 * 8 + 4) * 2 + len(lab.PHASES))
        self.assertEqual(lab.PHASES, ("project", "rotate", "pause-settlement", "resume-settlement",
                                      "refuse", "allow", "refuse-job", "allow-job",
                                      "dedicated-v2", "dedicated-v3", "dedicated-loss",
                                      "editor-grant", "refuse-summary", "shared-project", "allow-summary"))

    def test_custody_traces_require_both_command_witnesses_and_never_report_raw_data(self):
        with self.assertRaisesRegex(Refused, "TRACE_SCOPE"):
            lab._trace_sources(self.parent)
        self.parent.state["shard"] = "enterprise-custody"
        self.parent.directory_material.access = "test-access-authority"
        self.parent.directory_material.content = "test-content-authority"

        def pod(role):
            return {"metadata": {"name": role, "uid": role + "-id"},
                    "status": {"containerStatuses": [{"name": role.removeprefix("mesh-"), "ready": True,
                                                      "restartCount": 0, "containerID": role + "-process"}]}}

        self.parent.pod.side_effect = pod
        pinned = lab._trace_sources(self.parent)
        hive = b"One-shot command completed command_type=protect_project"
        manifesto = b"One-shot command completed command_type=private_project_content"
        self.parent.r.k.side_effect = [hive, manifesto]
        self.assertEqual(lab._verify_traces(self.parent, pinned), 2)
        for marker in (b"private-sentinel", b"Blue flowers", b"Birds left.", b"YWJjYWJj", b"vault:v2", b"bao:v1",
                       b"BLUE flowers", b"blue absent", b"flowers", b"birds", b"BLUE ABSENT",
                       b"test-access-authority", b"test-content-authority"):
            for events in ([hive + marker, manifesto], [hive, manifesto + marker]):
                self.parent.r.k.side_effect = events
                with self.assertRaises(Refused) as refused:
                    lab._verify_traces(self.parent, pinned)
                self.assertEqual(str(refused.exception), "E2E_CUSTODY_TRACE_PRIVATE")
        for events in ([b"", manifesto], [hive, hive], [hive, b"private_project_content"]):
            self.parent.r.k.side_effect = events
            with self.assertRaisesRegex(Refused, "TRACE_MISSING"):
                lab._verify_traces(self.parent, pinned)
        with self.assertRaisesRegex(Refused, "TRACE_CHANGED"):
            lab._verify_traces(self.parent, {**pinned, "hive": ("mesh-hive", "previous", "process")})
        restarted = pod("mesh-hive")
        restarted["status"]["containerStatuses"][0]["restartCount"] = 1
        self.parent.pod.side_effect = [restarted]
        with self.assertRaisesRegex(Refused, "TRACE_RECEIVER"):
            lab._verify_traces(self.parent, pinned)

    def test_physical_restore_requires_the_owned_database_pod_and_a_closed_receipt(self):
        org = self.parent.work_tenants[2]
        self.parent.postgres_pod.return_value = "campaign-postgres"
        with self.assertRaisesRegex(Refused, "SCOPE"):
            backup.verify(self.parent, org)
        self.parent.state["shard"] = "enterprise-custody"
        with self.assertRaisesRegex(Refused, "SCOPE"):
            backup.verify(self.parent, self.parent.work_tenants[0])
        self.parent.r.k.assert_not_called()
        for owner, result, failure in (
            ("replacement", b"", "OWNER"), ("specific-uid", b"unrelated", "RESTORE"),
            ("specific-uid", b"verified-ciphertext-restore\n", None),
        ):
            with self.subTest(owner=owner, failure=failure):
                pod = {"uid": "original", "ownerReferences": [{"name": "rs", "uid": "abc", "kind": "ReplicaSet"}]}
                rs = {"uid": "abc", "ownerReferences": [{"name": "postgres", "kind": "Deployment", "uid": owner}]}
                self.parent.r.k.reset_mock()
                self.parent.r.k.side_effect = [json.dumps({"metadata": obj}).encode() for obj in (pod, rs)] + [result]
                if failure:
                    with self.assertRaisesRegex(Refused, failure):
                        backup.verify(self.parent, org)
                    if failure == "OWNER":
                        self.assertEqual(self.parent.r.k.call_count, 2)
                else:
                    self.assertEqual(backup.verify(self.parent, org), 1)
                    args = self.parent.r.k.call_args.args[0]
                    self.assertEqual(args[-3:], ["original", self.parent.state["values"]["database"] + "_hive", org])

    def test_replication_is_local_peer_only_and_the_copy_is_ephemeral(self):
        original = "hostnossl all all 0.0.0.0/0 reject\n"
        config = {"kind": "ConfigMap", "metadata": {"name": "kind-local-postgres-tls"},
                  "data": {"pg_hba.conf": original}}
        backup.configure(config)
        self.assertEqual(config["data"]["pg_hba.conf"], "local replication postgres peer\n" + original)
        pod = {"containers": [{"name": "postgres", "volumeMounts": [], "env": []}], "volumes": []}
        backup.configure({"kind": "Deployment", "metadata": {"name": "postgres"}, "spec": {"template": {"spec": pod}}})
        self.assertIn("emptyDir", pod["volumes"][0])
        self.assertEqual(pod["containers"][0]["env"][0]["valueFrom"]["fieldRef"]["fieldPath"], "metadata.uid")

    def test_interruption_is_scoped_to_disposable_revision_and_released_even_on_error(self):
        project = str(UUID(int=5))
        org = self.parent.work_tenants[2]
        with self.assertRaisesRegex(Refused, "SCOPE"), lab._block_settlement(
                self.parent, self.parent.work_tenants[0], project):
            self.fail("unrelated organization was admitted")
        self.parent.sql.assert_not_called()
        self.parent.sql.return_value = "0"
        with self.assertRaisesRegex(Refused, "BASELINE"), lab._block_settlement(self.parent, org, project):
            self.fail("missing original publication")
        self.parent.sql.reset_mock()
        self.parent.sql.return_value = "1"
        with self.assertRaisesRegex(RuntimeError, "interrupted"), lab._block_settlement(self.parent, org, project):
            raise RuntimeError("interrupted")
        original, add, remove = self.parent.sql.call_args_list
        for action in (original, add, remove):
            self.assertEqual(action.args[1], self.parent.state["values"]["database"] + "_hive")
            self.assertFalse(action.kwargs["record_stage"])
        self.assertIn("revision=0 AND committed", original.args[0])
        self.assertIn(f"organization_id<>'{org}' OR project_id<>'{project}'", add.args[0])
        self.assertIn("revision<>1 OR committed IS DISTINCT FROM TRUE", add.args[0])
        guard = "k6_settlement_" + self.parent.state["run_id"]
        self.assertIn("ADD CONSTRAINT " + guard, add.args[0])
        self.assertIn("DROP CONSTRAINT " + guard, remove.args[0])

    def test_reconciliation_demands_the_same_record_on_both_writers(self):
        record, project = str(UUID(int=6)), str(UUID(int=5))
        org = self.parent.work_tenants[2]
        for states, reason in (((record, "0"), "PREPARATION"),
                               ((record, "1", "0", "0"), "CONFIRMATION"),
                               ((record, "1", "0", "1"), None)):
            self.parent.sql.reset_mock()
            self.parent.sql.side_effect = states
            fault = Mock()
            if reason:
                with self.assertRaisesRegex(Refused, reason):
                    lab._resume_settlement(self.parent, fault, org, project)
            else:
                lab._resume_settlement(self.parent, fault, org, project)
            self.assertEqual(fault.close.call_count, int(reason != "PREPARATION"))
            for action in self.parent.sql.call_args_list[1:]:
                self.assertIn(record, action.args[0])
                self.assertFalse(action.kwargs["record_stage"])

    def test_partial_loss_requires_confirmed_switch_and_a_disposable_dedicated_key(self):
        org = self.parent.work_tenants[1]
        self.parent.sql.return_value = "0"
        with self.assertRaisesRegex(Refused, "SWITCH_NOT_CONFIRMED"):
            lab._dedicated_loss(self.parent, self.authority, org)
        self.authority.request.assert_not_called()
        self.parent.sql.return_value = "1"
        self.authority.request.return_value = {"data": dict(name="test-enterprise", latest_version=3)}
        with self.assertRaisesRegex(Refused, "VERSION_ORDER"):
            lab._dedicated_loss(self.parent, self.authority, org)
        self.authority.request.assert_called_once_with("GET", "transit/keys/test-dedicated")
