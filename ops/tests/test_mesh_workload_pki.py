"""Exercise the POSIX issuer with an inert OpenSSL function and a fixed clock."""
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "ops/scripts/generate-platform-mesh-certs.sh"
SH = shutil.which("sh")
NOW = datetime(2026, 12, 31, 23, 45, 59, tzinfo=timezone.utc)
GATEWAY = "DNS:envoy-mesh,DNS:localhost,IP:127.0.0.1"

# No keys or certificates. A fixture leaf is two dates plus its extension text.
# The OpenSSL function takes precedence over executables on PATH.
HARNESS = r"""
set -eu
date() {
  if [ "$*" = "-u +%s" ]; then echo "$NOW"; else command date "$@"; fi
}
chown() { :; }
arg() {
  flag=$1; shift
  while [ "$1" != "$flag" ]; do shift; done
  printf '%s' "$2"
}
openssl() (
  echo "$*" >> "$LOG"
  case "$1" in
    genrsa|req) echo placeholder > "$(arg -out "$@")" ;;
    pkey) case " $* " in *" -pubout "*) echo subject;; esac ;;
    verify) [ "$FAIL" != verify ] ;;
    ca)
      [ "$FAIL" != signing ] || exit 74
      test -f "$(arg -config "$@")"
      cat "$DATES" "$(arg -extfile "$@")" > "$(arg -out "$@")"
      if [ "$FAIL" = candidate ]; then echo 'subjectAltName=DNS:wrong' >> "$(arg -out "$@")"; fi ;;
    x509)
      input=$(arg -in "$@")
      case " $* " in
        *" -req "*) cat "$(arg -extfile "$@")" > "$(arg -out "$@")" ;;
        *" -checkend "*) [ "$FAIL" != authority ] ;;
        *" -dates "*) head -n 2 "$input" ;;
        *" -pubkey "*) echo "${PUBLIC_KEY:-subject}" ;;
        *" -ext subjectAltName "*)
          echo 'X509v3 Subject Alternative Name:'
          sed -n 's/^subjectAltName=//p' "$input" | sed 's/IP:/IP Address:/g; s/,/, /g' ;;
        *" -ext extendedKeyUsage "*)
          echo 'X509v3 Extended Key Usage:'
          sed -n 's/^extendedKeyUsage=//p' "$input" |
            sed 's/serverAuth/TLS Web Server Authentication/;s/clientAuth/TLS Web Client Authentication/;s/,/, /g' ;;
        *" -text "*) echo 'TLS Web Server Authentication, TLS Web Client Authentication'
                     cat "$input" ;;
        *) exit 84 ;;
      esac ;;
    *) exit 85 ;;
  esac
)
. "$1"
"""


def dates(start, duration):
    end = start + timedelta(seconds=duration)
    return f"notBefore={start:%Y-%m-%d %H:%M:%SZ}\nnotAfter={end:%Y-%m-%d %H:%M:%SZ}\n"


@unittest.skipUnless(SH, "POSIX sh required")
class MeshWorkloadPkiTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.mesh = self.root / "mesh"
        self.mesh.mkdir()
        self.gateway = self.mesh / "envoy-mesh.crt"
        self.key = self.mesh / "envoy-mesh.key"
        self.log = self.root / "commands"
        (self.root / "dates").write_text(dates(NOW, 3600), encoding="ascii", newline="\n")
        for suffix in ("crt", "key"):
            (self.mesh / f"ca.{suffix}").write_text("unchanged", encoding="ascii")

    def existing(self, age, lifetime=3600, san=GATEWAY):
        self.key.write_text("same-key", encoding="ascii")
        self.gateway.write_text(dates(NOW - timedelta(seconds=age), lifetime) +
                                f"subjectAltName={san}\nextendedKeyUsage=serverAuth,clientAuth\n",
                                encoding="ascii", newline="\n")

    def prepare(self, **options):
        env = dict(os.environ, CERTS=self.mesh.as_posix(), LOG=self.log.as_posix(), FAIL="",
                   NOW=str(int(NOW.timestamp())), DATES=(self.root / "dates").as_posix(),
                   RESET_DELIVERY_CAPABILITY_DIR="", HIVE_VERIFIED_ADDRESS_DIR="", PUBLIC_KEY="")
        env.update(options)
        return subprocess.run([SH, "-c", HARNESS, "test-issuer", SCRIPT.as_posix()],
                              env=env, cwd=self.root, capture_output=True, text=True, timeout=30)

    def test_gateway_uses_one_utc_hour_across_midnight_and_both_purposes(self):
        result = self.prepare()
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.log.read_text().splitlines()
        signed = [line for line in calls if line.startswith("ca ")]
        self.assertTrue(any("-startdate 20261231234559Z" in line and "-enddate 20270101004559Z" in line
                            and "-rand_serial" in line and "-notext" in line for line in signed))
        self.assertIn("subjectAltName=" + GATEWAY, self.gateway.read_text().splitlines())
        self.assertIn("extendedKeyUsage=serverAuth,clientAuth", self.gateway.read_text().splitlines())
        for purpose in ("sslclient", "sslserver"):
            self.assertTrue(any(line.startswith("verify ") and "-purpose " + purpose in line for line in calls))
        self.assertEqual((self.mesh / "ca.key").read_text(), "unchanged")
        self.assertEqual((self.mesh / "ca.crt").read_text(), "unchanged")
        for svc, extra in (
            ("iam-service", "DNS:iam.aiforall-platform.svc.cluster.local"),
            ("hive-service", "DNS:hive.aiforall-platform.svc.cluster.local"),
            ("telegraph-service", "DNS:telegraph.aiforall-platform.svc.cluster.local"),
            ("manifesto-service", "DNS:manifesto.aiforall-platform.svc.cluster.local"),
            ("ext-authz", "DNS:ext-authz.aiforall-gateway.svc.cluster.local"),
        ):
            lines = (self.mesh / f"{svc}.crt").read_text().splitlines()
            self.assertIn(f"subjectAltName=DNS:{svc},DNS:localhost,IP:127.0.0.1,{extra}", lines)
            self.assertIn("extendedKeyUsage=serverAuth,clientAuth", lines)

    def test_half_life_and_old_day_based_leaf_force_renewal_without_rekeying(self):
        for age, lifetime, renew in ((1799, 3600, False), (1800, 3600, True), (900, 1800, True),
                                     (3601, 3600, True), (1, 3601, True), (1, 825 * 86400, True)):
            with self.subTest(age=age, lifetime=lifetime):
                self.existing(age, lifetime)
                previous = self.gateway.read_bytes()
                result = self.prepare()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.gateway.read_bytes() != previous, renew)
                self.assertEqual(self.key.read_text(), "same-key")

    def test_invalid_identity_and_failed_renewal_preserve_the_existing_pair(self):
        for san, options in ((GATEWAY.replace("envoy-mesh", "envoy-mesh-other"), {}),
                             (GATEWAY + ",DNS:hive", {}), (GATEWAY, {"PUBLIC_KEY": "wrong"}),
                             (GATEWAY, {"FAIL": "verify"}), (GATEWAY, {"FAIL": "signing"}),
                             (GATEWAY, {"FAIL": "candidate"}), (GATEWAY, {"FAIL": "authority"})):
            with self.subTest(san=san, options=options):
                self.existing(1800, san=san)
                before = self.gateway.read_bytes()
                result = self.prepare(**options)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.gateway.read_bytes(), before)
                self.assertEqual(self.key.read_text(), "same-key")
                self.assertFalse(any(path.is_dir() for path in self.mesh.iterdir()))

    def test_reserved_dns_on_another_client_is_never_reused(self):
        wrong = self.mesh / "mesh-client.crt"
        wrong.write_text("subjectAltName=DNS:mesh-client,DNS:ENVOY-MESH\n", encoding="ascii", newline="\n")
        (self.mesh / "mesh-client.key").write_text("wrong-owner")
        result = self.prepare()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("reserved workload SAN", result.stderr)
        self.assertEqual((self.mesh / "mesh-client.key").read_text(), "wrong-owner")

    def test_partial_pair_and_other_writers_are_not_adopted(self):
        self.key.write_text("retained")
        result = self.prepare()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("incomplete pair", result.stderr)
        self.assertEqual(self.key.read_text(), "retained")
        self.assertFalse(self.gateway.exists())
        self.existing(1800)
        stage = self.mesh / ".envoy-mesh.issuer"
        stage.mkdir()
        other = stage / "index"
        other.write_text("other writer")
        result = self.prepare()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already reserved", result.stderr)
        self.assertEqual(other.read_text(), "other writer")

    def test_address_client_requires_a_separate_private_output(self):
        private = self.root / "hive"
        private.mkdir()
        refused = self.prepare(HIVE_VERIFIED_ADDRESS_DIR=self.mesh.as_posix())
        self.assertNotEqual(refused.returncode, 0)
        result = self.prepare(HIVE_VERIFIED_ADDRESS_DIR=private.as_posix())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(list(self.mesh.glob("hive-address.*")))
        client = (private / "hive-address.crt").read_text().splitlines()
        self.assertIn("subjectAltName=DNS:hive-address", client)
        self.assertIn("extendedKeyUsage=clientAuth", client)
        self.assertTrue((private / "hive-address.key").is_file())
        if os.name == "posix":
            for path in (self.mesh / "ca.key", self.key, private / "hive-address.key"):
                self.assertEqual(path.stat().st_mode & 0o007, 0)


if __name__ == "__main__":
    unittest.main()
