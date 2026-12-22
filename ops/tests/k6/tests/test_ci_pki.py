"""Offline OpenSSL proof of fresh same-CA good/wrong TLS identities."""
from datetime import datetime, timedelta, timezone
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[4]
SPEC = importlib.util.spec_from_file_location("ci_pki", ROOT / "ops/tests/k6/ci/pki.py")
pki = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pki)
OPENSSL = shutil.which("openssl")
RUN = "a" * 32


class PkiInputsTests(unittest.TestCase):
    def test_identities_are_closed_and_negative_has_no_iam_name(self):
        names = pki.identities(RUN)
        self.assertEqual(len(names), 12)
        self.assertEqual(names["redis"], ["DNS:redis", "DNS:redis.aiforall-local-full.svc.cluster.local"])
        self.assertIn("DNS:iam.aiforall-local-full.svc.cluster.local", names["iam-service"])
        self.assertTrue(all("iam" not in value for value in names["hive-service"]))
        self.assertIn("DNS:localhost", names["idp"])
        self.assertIn("IP:127.0.0.1", names["envoy-mesh"])
        self.assertEqual(names["browser-check"],
                         ["DNS:browser-check", "DNS:browser-check.aiforall-local-full.svc.cluster.local"])
        for invalid in ("", None, "A" * 32, "a" * 32 + "\n", "../../key"):
            with self.assertRaises(ValueError):
                pki.identities(invalid)

    def test_gateway_and_address_proof_have_distinct_exact_names(self):
        names = pki.identities(RUN, companion_mesh=True)
        suffix = ".aiforall-local-full.svc.cluster.local"
        self.assertEqual(names["envoy-mesh"], [
            "DNS:localhost", "IP:127.0.0.1", "DNS:envoy-mesh", f"DNS:k6-{RUN}-envoy{suffix}"])
        self.assertNotIn("hive-address", pki.identities(RUN))
        address = f"DNS:k6-{RUN}-hive-address{suffix}"
        self.assertEqual(names["hive-address"], [address])
        for san, owner in (("DNS:envoy-mesh", "envoy-mesh"), (address, "hive-address")):
            self.assertEqual([role for role, sans in names.items() if san in sans], [owner])
        self.assertEqual(len({names[role][0] for role in (
            "hive-address", "mesh-hive", "hive-fence", "hive-provisioning")}), 4)
        self.assertNotIn(address, pki.identities("b" * 32, companion_mesh=True)["hive-address"])

    def test_offline_issuer_bounds_the_full_window_and_keeps_ca_separate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            signed = {}
            authorities = []

            def capture(args):
                def value(flag):
                    return args[args.index(flag) + 1]

                if "-x509" in args:
                    authorities.append((Path(value("-out")).name, value("-days")))
                if args[0] == "x509" and "-req" in args:
                    self.assertNotIn("-days", args, "whole days exceed the SDK's one-hour limit")
                if args[0] == "ca":
                    self.assertNotIn("-days", args)
                    for flag in ("-notext", "-batch", "-rand_serial"):
                        self.assertIn(flag, args)
                    self.assertEqual(Path(value("-cert")), root / "ca.crt")
                    self.assertEqual(Path(value("-keyfile")), root / "ca.key")
                    config = Path(value("-config"))
                    self.assertEqual(config.parent.parent, root)
                    self.assertIn("rand_serial = yes", config.read_text(encoding="utf-8"))
                    start, end = (datetime.strptime(value(flag), "%Y%m%d%H%M%SZ")
                                  for flag in ("-startdate", "-enddate"))
                    self.assertEqual(end - start, timedelta(hours=1))
                    self.assertLessEqual(start.replace(tzinfo=timezone.utc), datetime.now(timezone.utc))
                    self.assertGreater(end.replace(tzinfo=timezone.utc), datetime.now(timezone.utc))
                    name = Path(value("-out")).stem
                    signed[name] = Path(value("-extfile")).read_text(encoding="ascii").splitlines()
                for flag in ("-out", "-keyout"):
                    if flag in args:
                        Path(value(flag)).write_bytes(b"synthetic output")

            pki.generate(root, RUN, capture, companion_mesh=True)
            self.assertEqual(authorities, [("ca.crt", "1")])
            names = pki.identities(RUN, companion_mesh=True)
            self.assertEqual(signed.keys(), names.keys())
            for role, sans in names.items():
                with self.subTest(role=role):
                    self.assertIn("subjectAltName=" + ",".join(sans), signed[role])
                    self.assertIn("basicConstraints=critical,CA:FALSE", signed[role])
                    client_only = role in (
                        "hive-address",
                        "hive-fence",
                        "hive-provisioning",
                        "manifesto-access",
                        "sentinel-projection",
                        "manifesto-authz",
                    )
                    usage = "clientAuth" if client_only else "serverAuth,clientAuth"
                    self.assertIn("extendedKeyUsage=" + usage, signed[role])
            self.assertFalse(any(path.is_dir() for path in root.iterdir()))
            if os.name == "posix":
                self.assertTrue(all(path.stat().st_mode & 0o077 == 0 for path in root.iterdir()))

    def test_address_collision_is_refused_before_any_issuance(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            retained = root / "hive-address.key"
            retained.write_text("retained", encoding="ascii")
            calls = []
            with self.assertRaisesRegex(ValueError, "PKI_OUTPUT_COLLISION"):
                pki.generate(root, RUN, calls.append, companion_mesh=True)
            self.assertEqual(calls, [])
            self.assertEqual(retained.read_text(), "retained")

    def test_failed_issuer_discards_only_its_transient_database(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            retained = root / "other"
            retained.mkdir()

            def refuse(args):
                if args[0] == "ca":
                    raise RuntimeError("synthetic refusal")

            with self.assertRaisesRegex(RuntimeError, "synthetic refusal"):
                pki.generate(root, RUN, refuse)
            self.assertEqual([path for path in root.iterdir() if path.is_dir()], [retained])

    def test_issuer_config_cannot_be_extended_by_directory_name(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in (["$ENV"] if os.name == "nt" else ["$ENV", "scratch\n[other]"]):
                root = Path(directory).resolve() / name
                root.mkdir()
                calls = []
                with self.assertRaisesRegex(ValueError, "PKI_PRIVATE_DIRECTORY"):
                    pki.generate(root, RUN, calls.append)
                self.assertEqual(calls, [])

    def test_existing_key_is_not_overwritten_or_executed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / "ca.key").write_text("retained", encoding="ascii")
            calls = []
            with self.assertRaises(ValueError):
                pki.generate(root, RUN, calls.append)
            self.assertEqual(calls, [])
            self.assertEqual((root / "ca.key").read_text(), "retained")

    def test_missing_outputs_cannot_be_claimed_as_success(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "PKI_OUTPUT_MISSING"):
                pki.generate(Path(directory).resolve(), RUN, lambda args: None)

    def test_empty_issuer_output_is_not_usable(self):
        with tempfile.TemporaryDirectory() as directory:
            def empty_leaf(args):
                for flag in ("-out", "-keyout"):
                    if flag in args:
                        target = Path(args[args.index(flag) + 1])
                        target.write_bytes(b"" if target.name == "envoy-mesh.crt" else b"placeholder")

            with self.assertRaisesRegex(ValueError, "PKI_OUTPUT_MISSING"):
                pki.generate(Path(directory).resolve(), RUN, empty_leaf)


@unittest.skipUnless(OPENSSL, "existing OpenSSL required; no trust or runtime installed")
class RealPkiTests(unittest.TestCase):
    def test_fresh_ca_verified_iam_and_same_ca_wrong_san(self):
        with tempfile.TemporaryDirectory(prefix="k6-ci-pki-") as directory:
            root = Path(directory).resolve()

            def execute(args):
                result = subprocess.run([OPENSSL, *args], capture_output=True, timeout=30)
                self.assertEqual(result.returncode, 0, "OpenSSL generation failed (private output omitted)")

            previous = os.umask(0o077)
            try:
                pki.generate(root, RUN, execute, companion_mesh=True)
            finally:
                os.umask(previous)
            for name in pki.identities(RUN, companion_mesh=True):
                execute(["verify", "-CAfile", str(root / "ca.crt"), str(root / (name + ".crt"))])
                dates = subprocess.check_output([
                    OPENSSL, "x509", "-in", str(root / (name + ".crt")), "-noout",
                    "-dateopt", "iso_8601", "-dates"], text=True, timeout=10)
                start, end = (datetime.strptime(line.split("=")[1], "%Y-%m-%d %H:%M:%SZ")
                              for line in dates.splitlines())
                self.assertEqual(end - start, timedelta(hours=1), name)
            for name, hostname in (("envoy-mesh", "envoy-mesh"),
                                   ("hive-address", f"k6-{RUN}-hive-address.aiforall-local-full.svc.cluster.local")):
                san = subprocess.check_output([OPENSSL, "x509", "-in", str(root / (name + ".crt")),
                                               "-noout", "-ext", "subjectAltName"], text=True, timeout=10)
                self.assertEqual(san.splitlines()[1].strip().replace("IP Address:", "IP:").split(", "),
                                 pki.identities(RUN, companion_mesh=True)[name])
                execute(["verify", "-CAfile", str(root / "ca.crt"), "-purpose", "sslclient",
                         "-verify_hostname", hostname, str(root / (name + ".crt"))])
            denied = subprocess.run([OPENSSL, "verify", "-CAfile", str(root / "ca.crt"), "-purpose",
                                     "sslserver", str(root / "hive-address.crt")], capture_output=True, timeout=10)
            self.assertNotEqual(denied.returncode, 0)
            self.assertIn(b"unsuitable certificate purpose", denied.stdout + denied.stderr)
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_hostname",
                     "iam.aiforall-local-full.svc.cluster.local", str(root / "iam-service.crt")])
            wrong = subprocess.run([OPENSSL, "verify", "-CAfile", str(root / "ca.crt"),
                                    "-verify_hostname", "iam.aiforall-local-full.svc.cluster.local",
                                    str(root / "hive-service.crt")], capture_output=True, timeout=10)
            self.assertNotEqual(wrong.returncode, 0)
            self.assertIn(b"hostname mismatch", wrong.stdout + wrong.stderr)
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_ip", "127.0.0.1",
                     str(root / "envoy-mesh.crt")])
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_ip", "127.0.0.1",
                     str(root / "openfga.crt")])
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_hostname", "localhost",
                     str(root / "idp.crt")])
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_hostname", "browser-check",
                     str(root / "browser-check.crt")])
            execute(["verify", "-CAfile", str(root / "ca.crt"), "-verify_hostname",
                     "redis.aiforall-local-full.svc.cluster.local", str(root / "redis.crt")])
            with self.assertRaises(ValueError):
                pki.generate(root, RUN, execute)


if __name__ == "__main__":
    unittest.main()
