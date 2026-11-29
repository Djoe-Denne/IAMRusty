"""Offline admission for the isolated one-worker transport schedule."""
from dataclasses import replace
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import Refused


class ReservedBudgetTests(unittest.TestCase):
    def setUp(self):
        import reserved_budget as budget
        self.budget = budget
        self.phase = budget.TransportPhase.DEGRADED
        self.regular = {
            "openfga": 30, "authority-writer": 32, "authority-reserve": 2,
            "direct-writer": 32, "worker-subscriber": 4, "postgres-readiness": 1,
            "sql-observer": 1, "subscriber-lock": 1, "writer-lock": 1,
            "operator-headroom": 1, "recovery-headroom": 1,
        }
        self.identity = budget.TransportIdentity("postgres-pod", 42, "authority-pod")
        self.settings = budget.PostgresLimits("logical", 110, 3, 4, 4, 4, 2, 8)
        self.replication = budget.ReplicationMargin(1, 1, 1, 1, 1)

    def check(self, *, phase=None, declared=None, effective=None, identity=None, settings=None, replication=None,
              **role_evidence):
        self.budget.check_transport_budget(
            self.phase if phase is None else phase,
            reserve_cap=2,
            declared=self.regular if declared is None else declared,
            effective=self.regular if effective is None else effective,
            expected_identity=self.identity,
            observed_identity=self.identity if identity is None else identity,
            limits=self.settings if settings is None else settings,
            margin=self.replication if replication is None else replication,
            **role_evidence,
        )

    def test_openfga_migration_requires_matching_non_superuser_role_evidence(self):
        from session_replica import SessionReplica

        run = "a" * 32
        projection = SessionReplica(run, "k6_" + run).openfga_backing(
            "b" * 64, connection_limit=37, networks=("10.244.0.0/16",))
        receipt = self.budget.OpenFgaRoleEvidence(
            "postgres-pod", projection.role, 50, "openfga_dev", 51, 37, frozenset({"LOGIN"}), ())
        caps = {key: 1 for key in ("postgres-readiness", "sql-observer", "operator-headroom", "recovery-headroom")}
        caps["openfga-migration"] = 37
        self.identity = replace(self.identity, authority_pod=None)
        options = dict(phase=self.budget.TransportPhase.OPENFGA_MIGRATION, declared=caps, effective=caps)
        self.check(**options, openfga=projection, expected_openfga=receipt, observed_openfga=receipt)
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OPENFGA_ROLE"):
            self.check(**options)
        for bad in (replace(receipt, role="postgres"), replace(receipt, connection_limit=-1),
                    replace(receipt, role_oid=52), replace(receipt, database_oid=52),
                    replace(receipt, attributes=frozenset({"LOGIN", "SUPERUSER"})),
                    replace(receipt, memberships=(123,))):
            with self.subTest(bad=bad), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OPENFGA_ROLE"):
                self.check(**options, openfga=projection, expected_openfga=receipt, observed_openfga=bad)
        low = caps | {"openfga-migration": 36}
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OPENFGA_ROLE"):
            self.check(**(options | {"declared": low, "effective": low}),
                       openfga=projection, expected_openfga=receipt, observed_openfga=receipt)

    def test_exact_boundary_excludes_superuser_slots_and_includes_senders(self):
        # 106 regular slots plus the steady sender and reconnect spare = 108.
        self.check(settings=replace(self.settings, max_connections=111))
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_CONNECTIONS"):
            self.check(settings=replace(self.settings, max_connections=110))

    def test_unknown_missing_or_disagreeing_owners_and_identity(self):
        for effective in (self.regular | {"companion": 1},
                          {key: value for key, value in self.regular.items() if key != "sql-observer"}):
            with self.subTest(effective=effective), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OWNERS"):
                self.check(effective=effective)
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_CAP_MISMATCH"):
            self.check(effective=self.regular | {"openfga": 29})
        for identity in (replace(self.identity, authority_pod="other"),
                         replace(self.identity, writer_oid=43), replace(self.identity, postgres_pod="other"),
                         replace(self.identity, authority_pod=None)):
            with self.subTest(identity=identity), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_IDENTITY"):
                self.check(identity=identity)

    def test_rejects_malformed_or_understated_input(self):
        self.settings = replace(self.settings, max_connections=200)
        for bad in (True, 0, "1", -1, 2**31):
            regular = self.regular | {"operator-headroom": bad}
            with self.subTest(bad=bad), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_CAP"):
                self.check(declared=regular, effective=regular)
        low = self.regular | {"authority-writer": 31}
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_CAP"):
            self.check(declared=low, effective=low)
        for limits in (replace(self.settings, wal_level="replica"),
                       replace(self.settings, max_wal_senders=True),
                       replace(self.settings, superuser_reserved_connections=200)):
            with self.subTest(limits=limits), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_SETTINGS"):
                self.check(settings=limits)

    def test_initial_copy_checks_each_replication_dimension_independently(self):
        phase = self.budget.TransportPhase.REPLICA_COPY
        regular = {key: value for key, value in self.regular.items()
                   if key not in ("direct-writer", "subscriber-lock", "writer-lock")}
        self.check(phase=phase, declared=regular, effective=regular)
        for key, cap, reason in (
            ("max_wal_senders", 3, "SENDERS"),
            ("max_replication_slots", 3, "SLOTS"),
            ("max_logical_replication_workers", 3, "LOGICAL_WORKERS"),
            ("max_sync_workers_per_subscription", 1, "SYNC_WORKERS"),
            ("max_worker_processes", 5, "WORKER_PROCESSES"),
        ):
            with self.subTest(key=key), self.assertRaisesRegex(Refused, "E2E_TRANSPORT_" + reason):
                self.check(phase=phase, declared=regular, effective=regular,
                           settings=replace(self.settings, **{key: cap}))

    def test_migrations_are_separate_phases_with_closed_owner_sets(self):
        common = {key: self.regular[key] for key in
                  ("postgres-readiness", "sql-observer", "operator-headroom", "recovery-headroom")}
        cases = (
            (self.budget.TransportPhase.POSTGRES_BOOTSTRAP, common, None),
            (self.budget.TransportPhase.AUTHORITY_MIGRATION, common | {"openfga": 30, "iam-migration": 10}, None),
            (self.budget.TransportPhase.DIRECT_MIGRATION, common | {
                "openfga": 30, "iam-migration": 10, "authority-writer": 32,
                "authority-reserve": 2, "worker-subscriber": 4}, "authority-pod"),
        )
        for phase, caps, authority in cases:
            with self.subTest(phase=phase):
                writer_oid = None if phase is self.budget.TransportPhase.POSTGRES_BOOTSTRAP else 42
                self.identity = replace(self.identity, authority_pod=authority, writer_oid=writer_oid)
                self.check(phase=phase, declared=caps, effective=caps)
                with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OWNERS"):
                    self.check(phase=phase, declared=caps, effective=caps | {"monolith": 160})

    def test_nominal_does_not_inherit_degraded_locks(self):
        phase = self.budget.TransportPhase.NOMINAL
        regular = {key: value for key, value in self.regular.items() if not key.endswith("-lock")}
        self.check(phase=phase, declared=regular, effective=regular)
        with self.assertRaisesRegex(Refused, "E2E_TRANSPORT_OWNERS"):
            self.check(phase=phase, declared=regular, effective=self.regular)
