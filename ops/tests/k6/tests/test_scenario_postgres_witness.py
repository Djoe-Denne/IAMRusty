"""Exercise real custody and socket adapter with only synthetic Kubernetes output."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import Refused
from campaign import Campaign, NS
from reserved_budget import PostgresLimits

RUN = "a" * 32
POD, REPLICASET, DEPLOYMENT, FOREIGN = [f"{digit:08d}-0000-0000-0000-000000000000" for digit in range(1, 5)]


def owner(kind, name, uid):
    return {"apiVersion": "apps/v1", "kind": kind, "name": name, "uid": uid, "controller": True}


class PostgresWitnessTests(unittest.TestCase):
    def setUp(self):
        self.runtime = Mock()
        self.runtime.directory = Path("unused")
        self.runtime.state = {
            "run_id": RUN, "values": {"database": f"k6_{RUN}"}, "database_oid": 42,
            "resources": [{"kind": "Deployment", "name": "postgres", "uid": DEPLOYMENT}],
        }
        self.pod = {
            "metadata": {"name": "postgres-rs-pod", "uid": POD, "namespace": NS,
                         "ownerReferences": [owner("ReplicaSet", "postgres-rs", REPLICASET)]},
            "status": {"phase": "Running"},
        }
        self.replica_set = {"metadata": {"name": "postgres-rs", "uid": REPLICASET, "namespace": NS,
                                        "ownerReferences": [owner("Deployment", "postgres", DEPLOYMENT)]}}
        self.deployment = {"metadata": {"name": "postgres", "uid": DEPLOYMENT, "namespace": NS}}
        self.items = [self.pod]
        self.row = {
            "version": 150012, "in_recovery": False, "writer_oid": 42,
            "limits": dict(wal_level="logical", max_connections=100, superuser_reserved_connections=3,
                           max_wal_senders=10, max_replication_slots=10, max_logical_replication_workers=4,
                           max_sync_workers_per_subscription=2, max_worker_processes=8),
            "openfga": dict(role=f"k6_fga_{RUN}", role_oid=50, database="openfga_dev", database_oid=51,
                            connection_limit=37, attributes=["LOGIN"], memberships=[]),
        }
        self.execs = []
        self.raw = None
        self.runtime.k.side_effect = self.command
        self.campaign = Campaign(self.runtime)
        self.campaign.publish = Mock()

    def command(self, args, **kwargs):
        if args[0] == "exec":
            self.execs.append((args, kwargs["stdin"]))
            return json.dumps(self.row).encode() if self.raw is None else self.raw
        if args[:2] == ["get", "pods"]:
            return json.dumps({"items": self.items}).encode()
        if args[:3] == ["get", "replicaset", "postgres-rs"]:
            return json.dumps(self.replica_set).encode()
        if args[:3] == ["get", "deployment", "postgres"]:
            return json.dumps(self.deployment).encode()
        self.fail(f"unexpected synthetic adapter call: {args}")

    def test_witness_refuses_foreign_ambiguous_or_unreceipted_postgres_before_exec(self):
        for variant in ("foreign-rs", "foreign-deployment", "extra-pod", "deleted-pod", "ambiguous-owner",
                        "wrong-namespace", "missing-receipt", "replaced-deployment"):
            with self.subTest(variant=variant):
                self.setUp()
                if variant == "foreign-rs":
                    self.replica_set["metadata"]["uid"] = FOREIGN
                elif variant == "foreign-deployment":
                    self.replica_set["metadata"]["ownerReferences"][0]["uid"] = FOREIGN
                elif variant == "extra-pod":
                    extra = deepcopy(self.pod)
                    extra["metadata"]["deletionTimestamp"] = "2026-11-29T00:00:00Z"
                    self.items.append(extra)
                elif variant == "deleted-pod":
                    self.pod["metadata"]["deletionTimestamp"] = "2026-11-29T00:00:00Z"
                elif variant == "ambiguous-owner":
                    self.pod["metadata"]["ownerReferences"] *= 2
                elif variant == "wrong-namespace":
                    self.pod["metadata"]["namespace"] = "foreign"
                elif variant == "missing-receipt":
                    self.runtime.state["resources"].clear()
                elif variant == "replaced-deployment":
                    self.deployment["metadata"]["uid"] = FOREIGN
                with self.assertRaises(Refused):
                    self.campaign.postgres_budget_observation()
                self.assertEqual(self.execs, [])

    def test_witness_uses_read_only_socket_sql_and_returns_budget_types_privately(self):
        witness = self.campaign.postgres_budget_observation()
        self.assertEqual(witness.limits, PostgresLimits(**self.row["limits"]))
        self.assertEqual(witness.writer_oid, 42)
        self.assertEqual(witness.openfga.postgres_pod, POD)
        self.assertEqual((witness.openfga.role_oid, witness.openfga.database_oid), (50, 51))
        self.assertEqual(witness.openfga.attributes, frozenset({"LOGIN"}))
        (args, sql), = self.execs
        self.assertEqual(args[:6], ["exec", "-i", "postgres-rs-pod", "-c", "postgres", "--"])
        self.assertEqual(args[args.index("--host") + 1], "/var/run/postgresql")
        self.assertTrue(sql.startswith(b"BEGIN READ ONLY;"))
        self.assertTrue(sql.endswith(b"COMMIT;\n"))
        self.assertNotIn(b"rolpassword", sql)
        self.assertNotIn(b"pg_authid", sql)
        self.campaign.publish.assert_not_called()
        self.runtime.save.assert_not_called()

    def test_invalid_observation_refuses_with_closed_reason(self):
        for section, field, value in (
            (None, "version", 160000), (None, "in_recovery", True), (None, "writer_oid", 43),
            ("limits", "max_connections", "100"), ("limits", "max_connections", True),
            ("limits", "max_worker_processes", 2**31), ("limits", "max_connections", 3),
            ("openfga", "role_oid", 0), ("openfga", "database_oid", 2**32),
            ("openfga", "connection_limit", -1), ("openfga", "attributes", ["LOGIN", "SUPERUSER"]),
            ("openfga", "memberships", [50]), ("openfga", "role", "postgres"),
            ("openfga", "password", "synthetic-private-marker"),
        ):
            with self.subTest(field=field, value=value):
                self.setUp()
                target = self.row if section is None else self.row[section]
                target[field] = value
                with self.assertRaisesRegex(Refused, "^E2E_POSTGRES_BUDGET_OBSERVATION$"):
                    self.campaign.postgres_budget_observation()
                self.campaign.publish.assert_not_called()

    def test_malformed_output_does_not_surface_raw_evidence(self):
        for raw in (b"private-marker\xff", b'{"version":150012,"version":150012}',
                    b"private-marker" * 512, b"{}"):
            with self.subTest(length=len(raw)):
                self.setUp()
                self.raw = raw
                with self.assertRaisesRegex(Refused, "^E2E_POSTGRES_BUDGET_OBSERVATION$"):
                    self.campaign.postgres_budget_observation()
                self.campaign.publish.assert_not_called()

    def test_witness_refuses_pod_replacement_before_exec_or_before_return(self):
        for replacement_scan, expected_execs in ((2, 0), (3, 1)):
            with self.subTest(replacement_scan=replacement_scan):
                self.setUp()
                scans = 0

                def replacing(args, **kwargs):
                    nonlocal scans
                    if args[:2] == ["get", "pods"]:
                        scans += 1
                        if scans == replacement_scan:
                            self.pod["metadata"]["uid"] = FOREIGN
                    return self.command(args, **kwargs)

                self.runtime.k.side_effect = replacing
                with self.assertRaisesRegex(Refused, "^E2E_POSTGRES_POD_CHANGED$"):
                    self.campaign.postgres_budget_observation()
                self.assertEqual(len(self.execs), expected_execs)
                self.campaign.publish.assert_not_called()
