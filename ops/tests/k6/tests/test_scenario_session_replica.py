import sys
import unittest
from urllib.parse import parse_qs, urlsplit
from pathlib import Path
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import Refused
from session_replica import SessionReplica


class SessionReplicaTests(unittest.TestCase):
    def setUp(self):
        self.run = "a" * 32
        self.writer = "k6_" + self.run
        self.replica = SessionReplica(self.run, self.writer)

    def test_rejects_a_database_outside_the_owned_run(self):
        for run, database in [(self.run, "postgres"), ("a" * 31, self.writer)]:
            with self.subTest(run=run, database=database), self.assertRaises(Refused):
                SessionReplica(run, database)

    def test_refuses_nonlogical_server_before_modifying_replication(self):
        sql = Mock(return_value="replica")
        with self.assertRaises(Refused):
            self.replica.subscribe(sql)
        sql.assert_called_once_with("SHOW wal_level;", self.writer)

    def test_creates_slot_on_writer_before_subscription_on_read_copy(self):
        statements = []

        def sql(statement, database):
            statements.append((statement, database))
            return "logical"

        self.replica.subscribe(sql)
        wal, publication, tables, slot, subscription, readiness = statements
        self.assertEqual(wal, ("SHOW wal_level;", self.writer))
        self.assertIn("CREATE PUBLICATION", publication[0])
        self.assertEqual(publication[1], self.writer)
        self.assertIn("GRANT SELECT", tables[0])
        self.assertEqual(tables[1], self.replica.subscriber)
        self.assertIn("pg_create_logical_replication_slot", slot[0])
        self.assertEqual(slot[1], self.writer)
        self.assertIn("create_slot = false, copy_data = true", subscription[0])
        self.assertIn("sslmode=verify-full", subscription[0])
        self.assertEqual(subscription[1], self.replica.subscriber)
        self.assertIn(self.replica.generation, readiness[0])
        self.assertEqual(readiness[1], self.replica.subscriber)

    def test_restricts_both_sql_logins_to_their_own_databases_and_tls(self):
        original = "hostssl all all 0.0.0.0/0 scram-sha-256\n"
        config = {"kind": "ConfigMap", "metadata": {"name": "kind-local-postgres-tls"},
                  "data": {"pg_hba.conf": original}}
        self.replica.postgres_options(config)
        rules = config["data"]["pg_hba.conf"].splitlines()
        for cidr in ("0.0.0.0/0", "::/0"):
            for database, role in ((self.writer, "iam_session_replication"),
                                   (self.replica.subscriber, "iam_session_admission")):
                permitted = f"hostssl {database} {role} {cidr} scram-sha-256"
                refused = f"host all {role} {cidr} reject"
                self.assertLess(rules.index(permitted), rules.index(refused))
        self.assertEqual(rules[-1], original.strip())

    def test_gateway_gets_only_subscriber_and_scoped_http_capabilities(self):
        gateway = self.replica.gateway_secret(b"fixture-identity")
        dsn = gateway["EXT_AUTHZ_REPLICA_DSN"]
        self.assertIn("iam_session_admission:", dsn)
        self.assertIn(f"/{self.replica.subscriber}?", dsn)
        self.assertIn("sslmode=verify-full", dsn)
        self.assertNotIn(self.replica.replication_password, dsn)
        self.assertEqual(gateway["EXT_AUTHZ_CHECKPOINT_TOKEN"],
                         self.replica.iam_secret()["K6_IAM_CHECKPOINT_TOKEN"])
        self.assertNotEqual(gateway["EXT_AUTHZ_CHECKPOINT_TOKEN"],
                            gateway["K6_EXT_AUTHZ_LIVENESS_TOKEN"])

    def test_bootstrap_witness_is_scoped_to_subscriber_generation(self):
        sql = Mock(side_effect=["f", "t"])
        self.assertFalse(self.replica.observed_marker(sql))
        self.assertTrue(self.replica.observed_marker(sql))
        statement, database = sql.call_args.args
        self.assertEqual(database, self.replica.subscriber)
        self.assertIn(self.replica.generation, statement)
        self.assertIn("iam_session_liveness_checkpoints", statement)

    def test_reserved_openfga_backing_projects_one_scoped_login_and_hba(self):
        role = "k6_fga_" + self.run
        backing = self.replica.openfga_backing("b" * 64, connection_limit=37,
                                              networks=("10.244.0.0/16", "fd00:1::/64"))
        uri = urlsplit(backing.secret["uri"])
        self.assertEqual((uri.scheme, uri.username, uri.hostname, uri.port, uri.path),
                         ("postgres", role, "postgres.aiforall-local-full.svc.cluster.local", 5432, "/openfga_dev"))
        self.assertEqual(parse_qs(uri.query), {"sslmode": ["verify-full"], "sslrootcert": ["/tls/ca.crt"]})
        self.assertNotIn("b" * 64, repr(backing))
        self.assertEqual([database for database, _ in backing.setup], ["postgres", "postgres", "openfga_dev"])
        create_db, create_role, schema = [statement for _, statement in backing.setup]
        self.assertEqual(create_db, "CREATE DATABASE openfga_dev;")
        self.assertIn(f"CREATE ROLE {role} LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE", create_role)
        self.assertIn("NOREPLICATION NOBYPASSRLS NOINHERIT CONNECTION LIMIT 37", create_role)
        self.assertIn(f"GRANT CONNECT ON DATABASE openfga_dev TO {role};", create_role)
        self.assertIn(f"ALTER ROLE {role} IN DATABASE openfga_dev SET search_path TO public;", create_role)
        self.assertEqual(schema, f"REVOKE CREATE ON SCHEMA public FROM PUBLIC;\nGRANT USAGE, CREATE ON SCHEMA public TO {role};")

        original = "local all all trust\nhostssl all all 0.0.0.0/0 scram-sha-256\n"
        def hba():
            return {"kind": "ConfigMap", "metadata": {"name": "kind-local-postgres-tls"},
                    "data": {"pg_hba.conf": original}}

        legacy = hba()
        self.replica.postgres_options(legacy)
        scoped = hba()
        self.replica.postgres_options(scoped, openfga=backing)
        rules = scoped["data"]["pg_hba.conf"].splitlines()
        self.assertEqual(rules[:5], [
            f"local all {role} reject",
            f"hostssl openfga_dev {role} 10.244.0.0/16 scram-sha-256",
            f"hostssl openfga_dev {role} fd00:1::/64 scram-sha-256",
            f"host all {role} 0.0.0.0/0 reject",
            f"host all {role} ::/0 reject",
        ])
        self.assertEqual(rules[5:], legacy["data"]["pg_hba.conf"].splitlines())

    def test_openfga_default_and_invalid_or_mixed_settings(self):
        legacy = self.replica.openfga_backing("c" * 64)
        self.assertEqual(urlsplit(legacy.secret["uri"]).username, "postgres")
        self.assertEqual(legacy.setup, (("postgres", "CREATE DATABASE openfga_dev;"),))
        for cap, networks in (
            (None, ("10.244.0.0/16",)), (37, ()), (True, ("10.244.0.0/16",)),
            (0, ("10.244.0.0/16",)), (2**31, ("10.244.0.0/16",)),
            (37, ("0.0.0.0/0",)), (37, ("10.244.0.1/16",)),
            (37, ("10.244.0.0/16\nhost all all ::/0 trust",)),
        ):
            with self.subTest(cap=cap, networks=networks), self.assertRaisesRegex(Refused, "E2E_OPENFGA"):
                self.replica.openfga_backing("b" * 64, connection_limit=cap, networks=networks)
        foreign = SessionReplica("e" * 32, "k6_" + "e" * 32).openfga_backing(
            "b" * 64, connection_limit=37, networks=("10.244.0.0/16",))
        with self.assertRaisesRegex(Refused, "E2E_OPENFGA"):
            self.replica.postgres_options({"kind": "ConfigMap", "metadata": {"name": "kind-local-postgres-tls"},
                                           "data": {"pg_hba.conf": ""}}, openfga=foreign)


if __name__ == "__main__":
    unittest.main()
