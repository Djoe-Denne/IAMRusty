"""Verify the sealed-export producer and the directory fixture's trust boundaries offline."""
import json
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch
from uuid import UUID

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "ops/tests/k6/ci"))
from binaries import RECOVERY_ROLE, Refused
import directory_lab as lab
from directory_material import DirectoryMaterial
import evidence
import pki


def uid(number):
    return str(UUID(int=number))


class DirectoryFixtureTests(unittest.TestCase):
    def test_manifest_matches_rust_reader_golden_values(self):
        binding = dict(scope=dict(organization=uid(1), population=uid(2), source=uid(3)),
                       kind="Ldap", fingerprint=[4] * 32, epoch=1, config=1, enabled=True)
        expected = ("6738b87515e82f337d3128f58e1b614bf4b088e5246e7a5c1de1e3248454497e",
                    "eef58283c80b0b3d8b594d93b4dce22774330cbb439d269c7368d3c7b87f8074")
        for position, digest in enumerate(expected, 1):
            manifest = lab._manifest(binding, uid(6), uid(7), uid(8), position)
            self.assertEqual(bytes(manifest["projection"]).hex(), digest)
            self.assertEqual(manifest["position"], position)
            self.assertEqual(manifest["binding"], binding)
        with self.assertRaises(Refused):
            lab._manifest(binding, uid(6), uid(0), uid(8), 1)

    def test_directory_capabilities_are_separate_and_the_operator_selects_the_correlation(self):
        with tempfile.TemporaryDirectory() as tmp:
            campaign = Mock(root=Path(tmp))
            root = campaign.root / "private/pki"
            root.mkdir(parents=True)
            run = "a" * 32
            name = "k6-" + run
            campaign.state = {"name": name, "run_id": run, "values": {"database": "k6_" + run},
                              "images": {"roles": {RECOVERY_ROLE: {"tag": "admitted", "abi": {
                                  "resolution": "PASS", "paths": [lab.BINARY]}}}},
                              "work_connect_peers": {}}
            for role in (*pki.identities(run, companion_mesh=True), "ca"):
                (root / f"{role}.crt").write_text("-----BEGIN CERTIFICATE-----\nZml4dHVyZQ==\n-----END CERTIFICATE-----\n")
                (root / f"{role}.key").write_text("fixture")
            material = DirectoryMaterial(root, run)
            campaign.directory_material = material
            iam = {"k6.toml": "", "development.toml": ""}
            material.iam(iam)
            self.assertEqual(set(iam), {"k6.toml", "development.toml", "close-token", "link-token"})
            config = tomllib.loads(iam["k6.toml"])
            self.assertEqual(config["directory_enrollment"]["http"]["hive_client_san"], material.fence_san)
            slots = {"second": dict(connection=uid(9), issuer="https://work.example/nova"),
                     "archive": dict(connection=uid(10), issuer="https://work.example/altair")}
            with patch.object(lab, "_writer", return_value="fixture"), \
                    patch.object(lab, "_leaf", return_value=("certificate", "test-key")), \
                    patch.object(lab, "_Directory", return_value=Mock(subject=uid(7))):
                instance = lab.DirectoryLab(campaign, (uid(1), uid(2), uid(3)), slots)
            private = dict(item.args for item in campaign.secret.call_args_list)
            controller = private[name + "-directory"]
            ingress = private[name + "-scim"]
            self.assertIn("control-token", controller)
            self.assertNotIn("control-token", ingress)
            self.assertNotIn("reader", ingress)
            for token in instance.inputs()["scim"]:
                self.assertTrue(token in ingress.values() and token not in controller.values())
                self.assertNotIn(token, json.dumps(campaign.state))
            initial = tomllib.loads(controller["work-connect.toml"])
            self.assertTrue(initial["server"]["tls_require_client_cert"])
            self.assertNotIn("correlations", initial["scim"][0]["login"])
            self.assertEqual(len(initial["scim"]), 2)
            self.assertNotEqual(initial["scim"][0]["organization"], initial["scim"][1]["organization"])
            self.assertEqual(initial["directory_exports"][0]["organization"], uid(3))
            self.assertEqual(json.loads(controller["manifest.json"])["position"], 1)
            for stage in lab.STAGES:
                export = private[name + "-" + stage]
                self.assertEqual(export["68-seal.ldif"], "olcReadonly: TRUE\n")
                self.assertNotIn(" write", export["61-reader.ldif"])
                self.assertIn(f"entryUUID: {uid(7)}", export["90-export.ldif"])
            next_files = instance._files("directory", uid(17))
            next_config = tomllib.loads(next_files["work-connect.toml"])
            self.assertEqual(json.loads(next_files["manifest.json"])["position"], 2)
            self.assertEqual(next_config["scim"][0]["login"]["correlations"][0]["key"], uid(17))
            self.assertNotIn("login", next_config["scim"][1])
            self.assertEqual(next_config["scim"][0]["fingerprint"], initial["scim"][0]["fingerprint"])
            self.assertNotIn(material.control, json.dumps([call.args for call in campaign.create.call_args_list]))
            self.assertNotIn(material.control, json.dumps(instance.inputs()))
            campaign.forward.assert_called_once_with("scim", 18450, 8443)

    def test_the_same_sealed_peer_is_restored_even_on_failure_or_missing_evidence(self):
        run = uid(12)
        org = uid(13)
        for outcome in ("interrupted", "stale", "client-error", "lost-ack"):
            with self.subTest(outcome=outcome), patch.object(lab, "_DirectoryEndpoint") as endpoint:
                peer = endpoint.return_value
                instance = lab.DirectoryLab.__new__(lab.DirectoryLab)
                instance.campaign = Mock()
                instance.db = "disposable"
                instance.generations = [{}, {"manifest": {"export_id": run}}]
                instance.bindings = [{}, {}, {"scope": {"organization": org}}]
                instance.campaign.sql.return_value = "0" if outcome == "stale" else "1"
                if outcome == "lost-ack":
                    peer._exec.side_effect = [Refused("ack unavailable"), b""]

                def exercise():
                    with instance.withhold_next():
                        peer._endpoint.assert_called_once_with(False)
                        if outcome == "client-error":
                            raise Refused("client")
                if outcome == "interrupted":
                    exercise()
                else:
                    with self.assertRaisesRegex(Refused, {"stale": "INTERRUPTION", "client-error": "client",
                                                         "lost-ack": "ack unavailable"}[outcome]):
                        exercise()
                endpoint.assert_called_once_with(instance.campaign, "sealed-next")
                peer._endpoint.assert_called_with(True)
                self.assertEqual(peer._exec.call_count, 2)
                self.assertEqual(peer._exec.call_args_list[0].args, ("mkdir", "/run/k6-offline"))
                self.assertIn("rmdir /run/k6-offline", peer._exec.call_args_list[-1].args[-1])
                if outcome in ("interrupted", "stale"):
                    statement = instance.campaign.sql.call_args.args[0]
                    for expected in (run, org, "Incomplete", "Interrupted", "attempt IS NULL"):
                        self.assertIn(expected, statement)
                else:
                    instance.campaign.sql.assert_not_called()

    def test_directory_proof_has_a_bounded_case_only_allowance(self):
        catalog = evidence.CATALOG
        self.assertEqual(len(catalog[evidence.LDAP_CASE]["checks"]), 217)
        self.assertEqual(catalog[evidence.LDAP_CASE]["requests"], 133)
        for name, case in catalog.items():
            with self.subTest(case=name):
                self.assertLessEqual(len(case["checks"]), 256 if name == evidence.LDAP_CASE else 128)
