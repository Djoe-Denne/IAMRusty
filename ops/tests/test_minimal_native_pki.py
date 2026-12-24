"""Native OpenSSL PKI gates; no Docker, Kind, service or historical private input."""
import base64
from datetime import datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "ops/deploy/kind-local-pki.ps1"


@unittest.skipUnless(shutil.which("powershell.exe"), "PowerShell 5.1 required")
class NativeWorkloadPolicyTests(unittest.TestCase):
    """Load only function definitions. No native OpenSSL, keys or host ACLs."""

    def prepare(self, name="envoy-mesh", *, age=None, lifetime=3600, renew=False, fail=""):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name).resolve()
        mesh = root / "mesh"
        mesh.mkdir()
        self.leaf = mesh / (name + ".crt")
        self.key = mesh / (name + ".key")
        if age is not None:
            self.leaf.write_text("previous")
            self.key.write_text("same-key")
        if fail == "reserved":
            reserved = mesh / (name + ".issuer")
            reserved.mkdir()
            (reserved / "index").write_text("other writer")
        if fail == "partial":
            self.key.write_text("retained")
        command = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [Management.Automation.Language.Parser]::ParseFile($env:RECIPE, [ref]$null, [ref]$null)
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -ne 'Invoke-OpenSsl') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
$Directory = $env:FIXTURE
$configuration = Join-Path (Split-Path $env:RECIPE) '../scripts/local-full-certificates.cnf'
$RenewWorkloadLeaves = $env:RENEW -eq '1'
$script:issued = $null
function Set-KindPrivatePath([string]$Path, [switch]$Folder) {}
function Invoke-OpenSsl {
    Add-Content -LiteralPath "$Directory/commands" -Value ($args -join "`t") -Encoding ASCII
    if ($args[0] -eq 'ca') {
        if ($env:FAIL -eq 'signing') { throw 'Signing refused' }
        $profile = $args[[array]::IndexOf($args, '-extfile') + 1]
        $section = $args[[array]::IndexOf($args, '-extensions') + 1]
        if ((Get-Content -LiteralPath $profile) -cnotcontains "[$section]") { throw 'Missing profile' }
        $script:issued = [DateTimeOffset]::ParseExact($args[[array]::IndexOf($args, '-startdate') + 1],
            "yyyyMMddHHmmss'Z'", [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal)
    }
    if ($args -contains '-out') {
        [IO.File]::WriteAllText($args[[array]::IndexOf($args, '-out') + 1], 'placeholder')
    }
    if ($args -contains '-dates') {
        $duration = if ($script:issued) { 3600 } else { [int]$env:LIFETIME }
        if ($script:issued -and $env:FAIL -eq 'candidate') { $duration = 3601 }
        $start = if ($script:issued) { $script:issued } else { [DateTimeOffset]::UtcNow.AddSeconds(-[int]$env:AGE) }
        'notBefore=' + $start.ToString('yyyy-MM-dd HH:mm:ssZ')
        'notAfter=' + $start.AddSeconds($duration).ToString('yyyy-MM-dd HH:mm:ssZ')
    }
    if ($args -contains '-pubkey' -and $env:FAIL -eq 'key') { 'wrong' }
    elseif ($args -contains '-pubout' -or $args -contains '-pubkey') { 'subject' }
    if ($args -contains 'subjectAltName') {
        'X509v3 Subject Alternative Name:'
        if ($env:FAIL -eq 'san') { 'DNS:envoy-mesh-other' }
        elseif ($env:ROLE -eq 'mesh-client') { 'DNS:mesh-client, DNS:ENVOY-MESH' }
        elseif ($env:ROLE -eq 'hive-address') { 'DNS:hive-address' }
        elseif ($env:ROLE -eq 'ext-authz') { 'DNS:ext-authz, DNS:ext-authz.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
        elseif ($env:ROLE -eq 'iam-service') { 'DNS:iam-service, DNS:iam, DNS:iam.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
        elseif ($env:ROLE -eq 'hive-service') { 'DNS:hive-service, DNS:hive, DNS:hive.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
        elseif ($env:ROLE -eq 'telegraph-service') { 'DNS:telegraph-service, DNS:telegraph, DNS:telegraph.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
        elseif ($env:ROLE -eq 'manifesto-service') { 'DNS:manifesto-service, DNS:manifesto, DNS:manifesto.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
        else { 'DNS:envoy-mesh, DNS:envoy-mesh.aiforall-local-full.svc.cluster.local, DNS:localhost, IP Address:127.0.0.1' }
    }
    if ($args -contains 'extendedKeyUsage') {
        'X509v3 Extended Key Usage:'
        if ($env:ROLE -eq 'hive-address') { 'TLS Web Client Authentication' }
        else { 'TLS Web Server Authentication, TLS Web Client Authentication' }
    }
    if ($args[0] -eq 'verify' -and $env:FAIL -eq 'chain') { throw 'Chain refused' }
    if ($args[0] -eq 'rand') { '1234' }
}
Prepare-Pair mesh $env:ROLE "mesh/$env:ROLE" mesh -Client
"""
        result = subprocess.run([
            "powershell.exe", "-NoProfile", "-NonInteractive", "-EncodedCommand",
            base64.b64encode(command.encode("utf-16-le")).decode("ascii"),
        ], cwd=root, env=dict(os.environ, RECIPE=str(SCRIPT), FIXTURE=str(root), ROLE=name,
                              AGE=str(age or 0), LIFETIME=str(lifetime), RENEW=str(int(renew)), FAIL=fail),
            capture_output=True, timeout=15, check=False)
        log = root / "commands"
        self.calls = [line.split("\t") for line in log.read_text().splitlines()] if log.exists() else []
        return result

    def test_gateway_and_dedicated_client_have_hour_windows_and_correct_purposes(self):
        for role in ("envoy-mesh", "hive-address", "iam-service", "hive-service",
                     "telegraph-service", "manifesto-service", "ext-authz"):
            with self.subTest(role=role):
                result = self.prepare(role)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertFalse(any("-checkend" in args and "86400" in args for args in self.calls))
                issued, = [args for args in self.calls if args[0] == "ca"]
                start, end = (datetime.strptime(issued[issued.index(flag) + 1], "%Y%m%d%H%M%SZ")
                              for flag in ("-startdate", "-enddate"))
                self.assertEqual(end - start, timedelta(hours=1))
                self.assertIn("-rand_serial", issued)
                self.assertIn("-notext", issued)
                purposes = {args[args.index("-purpose") + 1] for args in self.calls if "-purpose" in args}
                self.assertEqual(purposes, {"sslclient"} if role == "hive-address" else {"sslclient", "sslserver"})

    def test_reuse_and_explicit_renewal_do_not_replace_the_key(self):
        for age, lifetime, due in ((5, 3600, False), (10, 365 * 86400, True),
                                   (1800, 3600, True), (900, 1800, True), (3601, 3600, True)):
            with self.subTest(age=age, lifetime=lifetime):
                result = self.prepare(age=age, lifetime=lifetime, renew=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.leaf.read_text() != "previous", due)
                self.assertEqual(self.key.read_text(), "same-key")

    def test_no_implicit_replacement_or_publication_of_failed_candidates(self):
        for problem in ("", "san", "chain", "key", "signing", "candidate"):
            with self.subTest(problem=problem):
                result = self.prepare(age=1800, renew=bool(problem), fail=problem)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue(self.calls)
                self.assertEqual(self.leaf.read_text(), "previous")
                self.assertEqual(self.key.read_text(), "same-key")
                self.assertFalse(self.leaf.with_suffix(".issuer").exists())

    def test_partial_pair_and_other_writers_are_not_adopted(self):
        self.assertNotEqual(self.prepare(fail="partial", renew=True).returncode, 0)
        self.assertEqual(self.key.read_text(), "retained")
        self.assertFalse(self.leaf.exists())
        self.assertEqual(self.calls, [])
        self.assertNotEqual(self.prepare(fail="reserved", renew=True, age=1800).returncode, 0)
        self.assertEqual((self.leaf.with_suffix(".issuer") / "index").read_text(), "other writer")
        self.assertEqual(self.calls, [])

    def test_reserved_dns_on_another_client_is_never_reused(self):
        result = self.prepare("mesh-client", age=1, lifetime=864000)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(any("subjectAltName" in args for args in self.calls))
        self.assertEqual(self.key.read_text(), "same-key")


class NativePkiTests(unittest.TestCase):
    def tools(self):
        self.assertTrue(SCRIPT.is_file(), "native PKI recipe is not implemented")
        powershell = shutil.which("powershell.exe")
        openssl = shutil.which("openssl") or "C:/Program Files/Git/usr/bin/openssl.exe"
        if not powershell or not Path(openssl).is_file():
            self.skipTest("native PowerShell/OpenSSL unavailable (NOT RUN)")
        return powershell, openssl

    def prepare(self, directory, *options):
        powershell, openssl = self.tools()
        env = dict(os.environ, PATHEXT=".COM;.EXE;.BAT;.CMD")
        return subprocess.run([
            powershell, "-NoProfile", "-NonInteractive", "-File", str(SCRIPT),
            "-Directory", str(directory), "-OpenSslPath", openssl, *options,
        ], cwd=ROOT, env=env, capture_output=True, encoding="oem", timeout=90, check=False)

    def check_private_acls(self, directory):
        powershell, _ = self.tools()
        quoted = str(directory).replace("'", "''")
        command = """$ErrorActionPreference = 'Stop'
$root = '""" + quoted + """'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$paths = @((Get-Item -LiteralPath $root)) + @(Get-ChildItem -LiteralPath $root -Directory -Recurse) + @(Get-ChildItem -LiteralPath $root -Filter '*.key' -File -Recurse)
@(foreach ($path in $paths) {
    $acl = Get-Acl -LiteralPath $path.FullName
    $rules = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]))
    [pscustomobject]@{
        key = -not $path.PSIsContainer
        owner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -eq $sid.Value
        protected = $acl.AreAccessRulesProtected
        private = $rules.Count -eq 1 -and $rules[0].IdentityReference.Value -eq $sid.Value -and $rules[0].AccessControlType -eq 'Allow' -and $rules[0].FileSystemRights -eq 'FullControl' -and -not $rules[0].IsInherited
    }
}) | ConvertTo-Json -Compress
"""
        result = subprocess.run([
            powershell, "-NoProfile", "-NonInteractive", "-EncodedCommand",
            base64.b64encode(command.encode("utf-16-le")).decode("ascii"),
        ], cwd=ROOT, capture_output=True, encoding="oem", timeout=30, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = json.loads(result.stdout)
        self.assertEqual(sum(not row["key"] for row in rows), 3)
        self.assertGreaterEqual(sum(row["key"] for row in rows), 15)
        self.assertTrue(all(row["owner"] and row["protected"] and row["private"] for row in rows))

    def test_initial_issue_reuse_and_real_dependency_sans(self):
        _, openssl = self.tools()
        with tempfile.TemporaryDirectory(dir=ROOT / ".tmp") as temporary:
            directory = Path(temporary) / "pki"
            first = self.prepare(directory, "-IncludeHiveAddress")
            self.assertEqual(first.returncode, 0, first.stderr)
            self.check_private_acls(directory)
            files = [path for path in directory.rglob("*") if path.suffix in {".key", ".crt"}]
            before = {path: hashlib.sha256(path.read_bytes()).hexdigest() for path in files}
            self.assertGreaterEqual(len(files), 30)
            again = self.prepare(directory, "-IncludeHiveAddress", "-RenewWorkloadLeaves")
            self.assertEqual(again.returncode, 0, again.stderr)
            self.check_private_acls(directory)
            self.assertEqual(before, {path: hashlib.sha256(path.read_bytes()).hexdigest() for path in files})
            for name in ("envoy-mesh", "hive-address", "iam-service", "hive-service",
                         "telegraph-service", "manifesto-service", "ext-authz"):
                leaf = str(directory / "mesh" / (name + ".crt"))
                dates = subprocess.check_output([openssl, "x509", "-in", leaf, "-noout",
                                                 "-dateopt", "iso_8601", "-dates"], text=True, timeout=10)
                start, end = (datetime.strptime(line.split("=")[1], "%Y-%m-%d %H:%M:%SZ")
                              for line in dates.splitlines())
                self.assertEqual(end - start, timedelta(hours=1))
                command = [openssl, "verify", "-CAfile", str(directory / "mesh/ca.crt"),
                           "-verify_hostname", name, "-purpose", "sslclient", leaf]
                self.assertEqual(subprocess.run(command, capture_output=True, timeout=10).returncode, 0)
                command[-2] = "sslserver"
                server = subprocess.run(command, capture_output=True, timeout=10)
                self.assertEqual(server.returncode == 0, name != "hive-address")
            for name in ("postgres", "redis", "openfga", "localstack"):
                command = [openssl, "verify", "-CAfile", str(directory / "mesh/ca.crt"),
                           "-verify_hostname", name, "-purpose", "sslserver",
                           str(directory / ("mesh/" + name + ".crt"))]
                checked = subprocess.run(command, capture_output=True, text=True, check=False)
                self.assertEqual(checked.returncode, 0, checked.stderr)
                command[command.index(name)] = "unrelated.invalid"
                denied = subprocess.run(command, capture_output=True, text=True, check=False)
                self.assertNotEqual(denied.returncode, 0)
                self.assertIn("hostname mismatch", denied.stderr.lower())
            self.assertNotEqual((directory / "mesh/ca.key").read_bytes(),
                                (directory / "workload/ca.key").read_bytes())

    def test_partial_ca_is_refused_and_never_overwritten(self):
        self.tools()
        with tempfile.TemporaryDirectory(dir=ROOT / ".tmp") as temporary:
            directory = Path(temporary)
            (directory / "mesh").mkdir()
            sentinel = directory / "mesh/ca.crt"
            sentinel.write_bytes(b"existing-material-must-not-be-overwritten")
            result = self.prepare(directory)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(sentinel.read_bytes(), b"existing-material-must-not-be-overwritten")
            self.assertFalse((directory / "mesh/ca.key").exists())


if __name__ == "__main__":
    unittest.main()
