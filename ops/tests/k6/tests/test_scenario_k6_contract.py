"""Exercise the shipped k6 entries and an owned in-process fixture API."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from threading import Thread
import unittest


HERE = Path(__file__).resolve().parents[1]
K6 = os.environ.get("AIFORALL_K6") or shutil.which("k6")
RUN = "0" * 32
CASE = "fixture-probe"
SOURCE = """import http from 'k6/http';
import { scenarioContract } from '../lib/case-contract.js';

const contract = scenarioContract('fixture-probe');
const url = __ENV.K6_ORIGIN + '/fixtures/' + __ENV.K6_RUN_ID;
const mode = __ENV.PROBE_MODE;

export const options = {
  scenarios: { 'fixture-probe': { executor: 'per-vu-iterations', vus: 1, iterations: 1 } },
  systemTags: ['check', 'scenario', 'group'],
  thresholds: contract.thresholds,
  maxRedirects: 0,
};

export function setup() {
  try {
    const created = http.post(url, null);
    if (!contract.check(created, { created: (r) => r.status === 201 })) {
      throw new Error('FIXTURE_CREATE_FAILED');
    }
    if (mode === 'setup-fail') throw new Error('INJECTED_SETUP_FAILURE');
    return { url };
  } catch (error) {
    // The ownership ID is known even if the creation response was lost.
    http.del(url);
    throw error;
  }
}

export default function (data) {
  contract.start();
  const read = http.get(data.url);
  if (mode !== 'missing') {
    const predicate = { 'read-back': (r) => r.status === (mode === 'false' ? 404 : 200) };
    contract.check(read, predicate);
    if (mode === 'duplicate') contract.check(read, predicate);
  }
  contract.finish();
  if (mode === 'undeclared') contract.check(true, { undeclared: (value) => value });
}

export function teardown(data) {
  contract.check(http.del(data.url), { removed: (r) => r.status === 204 });
}

export function handleSummary(data) { return contract.summary(data); }
"""


class Api(BaseHTTPRequestHandler):
    def handle_request(self):
        self.server.requests.append(self.command)
        if self.path != "/fixtures/" + RUN:
            self.send_error(404)
            return
        if self.command == "POST":
            self.server.exists = True
            code = 201
        elif self.command == "GET":
            code = 200 if self.server.exists else 404
        elif self.server.fail_cleanup:
            code = 503
        else:
            self.server.exists = False
            code = 204
        self.send_response(code)
        self.end_headers()

    do_POST = handle_request
    do_GET = handle_request
    do_DELETE = handle_request

    def log_message(self, *_args):
        pass


@unittest.skipUnless(K6 and Path(K6).is_file(), "preinstalled k6 required for the browser-free contract tests")
class K6ContractTests(unittest.TestCase):
    def probe(self, mode, expected_diagnostic=None):
        helper = HERE / "lib/case-contract.js"
        self.assertTrue(helper.is_file(), "STORY-020 requires the reusable k6 scenario contract")
        with tempfile.TemporaryDirectory() as directory, HTTPServer(("127.0.0.1", 0), Api) as server:
            root = Path(directory)
            (root / "lib").mkdir()
            (root / "scenarios").mkdir()
            shutil.copyfile(helper, root / "lib/case-contract.js")
            shutil.copyfile(HERE / "lib/summary.js", root / "lib/summary.js")
            catalogue = {"version": 1, "cases": [
                {"id": CASE, "script": f"{CASE}.js", "phase": "HTTP", "lifecycle": "standard",
                 "timeout_seconds": 30, "requests": 3,
                 "checks": {"created": "functional", "read-back": "functional", "removed": "cleanup"}},
            ]}
            (root / "scenarios/catalog.json").write_text(json.dumps(catalogue), encoding="utf-8")
            script = root / "scenarios" / f"{CASE}.js"
            script.write_text(SOURCE, encoding="utf-8")
            config = root / "options.json"
            config.write_text("{}", encoding="utf-8")
            summary = root / "summary.json"
            env = {key: value for key, value in os.environ.items()
                   if key.upper() in {"SYSTEMROOT", "WINDIR", "TEMP", "TMP", "HOME", "PATH"}}
            env.update(K6_RUN_ID=RUN, K6_ORIGIN=f"http://127.0.0.1:{server.server_port}",
                       K6_SUMMARY_PATH=str(summary), PROBE_MODE=mode)
            server.exists = False
            server.requests = []
            server.fail_cleanup = mode == "cleanup-fail"
            thread = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
            thread.start()
            try:
                run = subprocess.run(
                    [str(K6), "run", "--no-usage-report", "--quiet", "--address", "127.0.0.1:0",
                     "--config", str(config), str(script)], env=env, capture_output=True, timeout=15,
                )
            finally:
                server.shutdown()
                thread.join(timeout=2)
            self.assertFalse(thread.is_alive(), "owned synthetic API did not stop")
            diagnostic = run.stderr.decode("utf-8", errors="backslashreplace")
            if expected_diagnostic:
                self.assertIn(expected_diagnostic, diagnostic)
            self.assertTrue(summary.is_file(), diagnostic)
            return run.returncode, json.loads(summary.read_text(encoding="utf-8")), server.requests, server.exists

    def test_direct_k6_sets_up_checks_and_removes_fixture(self):
        code, summary, requests, exists = self.probe("success")
        self.assertEqual(code, 0)
        self.assertEqual(requests, ["POST", "GET", "DELETE"])
        self.assertFalse(exists)
        self.assertEqual(summary["requests"], 3)
        self.assertEqual(summary["run_id"], RUN)
        self.assertEqual(summary["checks"], dict.fromkeys(
            ("created", "read-back", "removed"), {"passes": 1, "fails": 0}))

    def test_skipped_duplicate_false_and_cleanup_checks_all_fail(self):
        for mode, name, counts in (
            ("missing", "read-back", None), ("duplicate", "read-back", {"passes": 2, "fails": 0}),
            ("false", "read-back", {"passes": 0, "fails": 1}),
            ("cleanup-fail", "removed", {"passes": 0, "fails": 1}),
        ):
            with self.subTest(mode=mode):
                code, summary, requests, _exists = self.probe(mode)
                self.assertEqual(code, 99)
                self.assertEqual(summary["checks"].get(name), counts)
                self.assertEqual((summary["started"], summary["completed"], summary["iterations"]), (1, 1, 1))
                self.assertEqual(requests, ["POST", "GET", "DELETE"])

    def test_partial_setup_failure_compensates_without_teardown(self):
        code, summary, requests, exists = self.probe("setup-fail")
        self.assertNotEqual(code, 0)
        self.assertEqual(requests, ["POST", "DELETE"])
        self.assertFalse(exists)
        self.assertNotIn("removed", summary["checks"])

    def test_undeclared_assertion_cannot_pass_after_expected_assertions(self):
        code, summary, _requests, _exists = self.probe("undeclared", "CASE_CHECK_NOT_DECLARED")
        self.assertEqual(code, 108)
        self.assertNotIn("undeclared", summary["checks"])


@unittest.skipUnless(K6 and Path(K6).is_file(), "preinstalled k6 required for script inspection")
class ShippedScenarioTests(unittest.TestCase):
    bridge_target = dict(version=1, profile="work-connect-disposable", run_id=RUN,
                         origin="https://127.0.0.1:18446")
    target = dict(version=1, profile="iam-native-parity", run_id=RUN,
                  origin="https://127.0.0.1:18443", provider="https://localhost:18445/oauth/authorize",
                  issuer="https://127.0.0.1:18443/iam", audience="aiforall")

    def invoke(self, directory, args):
        config = directory / "options.json"
        config.write_text("{}", encoding="utf-8")
        env = {key: value for key, value in os.environ.items()
               if key.upper() in {"SYSTEMROOT", "WINDIR", "TEMP", "TMP", "HOME", "PATH"}}
        return subprocess.run([K6, *args[:1], "--config", str(config), *args[1:]],
                              env=env, capture_output=True, text=True, encoding="utf-8", timeout=20)

    def inspect(self, case, target):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            path = directory / "target.json"
            path.write_text(json.dumps(target), encoding="utf-8")
            phase = case["id"].removeprefix("auth-envoy-san-") if case["lifecycle"] == "san" else ""
            fixture_args = []
            if case["id"] in {"auth-work-ldap", "auth-work-ad-contract"}:
                fixture = directory / "work-ldap-fixture.json"
                fixture.write_text(json.dumps({
                    "run_id": RUN, "directory_password": "a" * 43,
                    "directory_phases": {"port": 40000, "tickets": [key * 43 for key in "bcdefhijm"]},
                    "archive": {
                        "issuer": "https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/altair",
                        "connection": "00000000-0000-4000-8000-000000000012",
                        "registration": "00000000-0000-4000-8000-000000000013",
                    },
                    "archive_org": "00000000-0000-4000-8000-000000000014",
                    "archive_admin": {"id": "00000000-0000-4000-8000-000000000015",
                                      "email": f"{RUN}-owner-attested@example.invalid",
                                      "password": "Synthetic-Inspect-Only-A9!"},
                    "managed": {
                        "sources": [{"binding_id": f"00000000-0000-4000-8000-00{n:010d}",
                                     "profile_id": f"00000000-0000-4000-8000-01{n:010d}"} for n in range(16, 19)],
                        "scim": ["k" * 43, "l" * 43],
                    },
                    "issuer": "https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/orion",
                    "saml": {
                        "issuer": "https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/lyra",
                        "connection": "00000000-0000-4000-8000-000000000008",
                        "registration": "00000000-0000-4000-8000-000000000009",
                    },
                    "oidc": {
                        "issuer": "https://work-dex.aiforall-local-full.svc.cluster.local:18449/dex",
                        "connection": "00000000-0000-4000-8000-000000000010",
                        "registration": "00000000-0000-4000-8000-000000000011",
                    },
                    "second": {
                        "issuer": "https://work-orion.aiforall-local-full.svc.cluster.local:18448/work-connect/nova",
                        "directory_password": "g" * 43,
                        "connection": "00000000-0000-4000-8000-000000000006",
                        "registration": "00000000-0000-4000-8000-000000000007",
                    },
                    "owner": {"id": "00000000-0000-4000-8000-000000000001",
                              "email": f"{RUN}-auth-browser-logout@example.invalid", "password": "Synthetic-Inspect-Only-A9!"},
                    **{name: f"00000000-0000-4000-8000-{index:012d}" for index, name in
                       enumerate(("organization", "other", "connection", "registration"), start=2)},
                }), encoding="utf-8")
                if case["id"] == "auth-work-ad-contract":
                    ad = json.loads(fixture.read_text(encoding="utf-8"))
                    ad["administrator"] = ad["owner"]
                    ad["owner"] = ad["archive_admin"]
                    ad["source"] = ad["managed"]["sources"][0]
                    ad["directory_phases"]["tickets"].extend([key * 43 for key in "nopq"])
                    fixture.write_text(json.dumps(ad), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            if case["id"] in {
                "auth-work-organizations",
                "auth-organization-custody",
                "auth-shared-nat-admission",
                "auth-instant-revocation",
                "auth-account-lifecycle",
            }:
                fixture = directory / "work-organizations.json"
                tenant_input = {
                    "run_id": RUN, "organization": "00000000-0000-4000-8000-000000000003",
                    "owner": {"id": "00000000-0000-4000-8000-000000000001",
                              "email": f"{RUN}-auth-browser-logout@example.invalid", "password": "Synthetic-Inspect-Only-A9!"},
                    "other": {"id": "00000000-0000-4000-8000-000000000002",
                              "email": f"{RUN}-owner-attested@example.invalid", "password": "Synthetic-Inspect-Only-A9!"},
                }
                if case["id"] in {"auth-shared-nat-admission", "auth-instant-revocation"}:
                    tenant_input.pop("organization")
                if case["id"] == "auth-organization-custody":
                    tenant_input.pop("organization")
                    tenant_input["organizations"] = [f"00000000-0000-4000-8000-00000000000{i}" for i in (3, 4, 5)]
                    tenant_input["references"] = {name: f"00000000-0000-4000-8000-00000000000{i}" for i, name in
                                                  enumerate(("shared", "dedicated", "enterprise"), 6)}
                    tenant_input["phases"] = {"port": 18452, "tickets": [letter * 43 for letter in "abcdefghijklmno"]}
                fixture.write_text(json.dumps(tenant_input), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            if case["lifecycle"] == "work-connect":
                fixture = directory / "work-connect-fixture.json"
                fixture.write_text(json.dumps({
                    "run_id": RUN, "password": "Synthetic-Inspect-Only-A9!",
                    "northwind": "a" * 43, "northwindsso": "b" * 43,
                }), encoding="utf-8")
                fixture_args += ["-e", f"WORK_CONNECT_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.bridge_target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            profile = case["id"] in {"auth-profile-email-request", "auth-profile-email-confirm"}
            if profile or case["id"] in {"auth-browser-totp", "auth-browser-logout", "auth-browser-password-binding",
                                         "auth-browser-recovery-cutoff"}:
                fixture = directory / "account.json"
                binding = case["id"] == "auth-browser-password-binding"
                fixture.write_text(json.dumps({
                    "id": "00000000-0000-4000-8000-000000000001",
                    "email": f"{RUN}-{'owner-omitted' if profile else case['id']}@example.invalid",
                    "password": "Synthetic-Inspect-Only-A9!",
                    **({"phases": {"port": 18454, "tickets": ["a" * 43, "b" * 43]}} if binding else {}),
                }), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            if case["id"] == "auth-profile-email-confirm":
                confirmation = directory / "profile-confirmation.json"
                confirmation.write_text(json.dumps({"run_id": RUN, "token": "v" * 43}), encoding="utf-8")
                fixture_args += ["-e", f"K6_PROFILE_CONFIRMATION_FILE={confirmation}"]
            if case["id"] == "auth-browser-recovery-cutoff":
                recovery = directory / "recovery.json"
                recovery.write_text(json.dumps({
                    "run_id": RUN, "token": "t" * 32, "new_password": "New-Synthetic-Inspect-A9!",
                }), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_RECOVERY_FILE={recovery}"]
            if case["id"] == "auth-browser-signup-setup":
                fixture = directory / "signup.json"
                fixture.write_text(json.dumps({"run_id": RUN, "accounts": [
                    {"case": name, "email": f"{RUN}-{name}@example.invalid",
                     "password": "Synthetic-Inspect-Only-A9!", "username": f"inspect_{index}"}
                    for index, name in enumerate(("auth-browser-totp", "auth-browser-password-binding",
                                                   "auth-browser-logout", "auth-browser-recovery-cutoff",
                                                   "owner-attested", "owner-false", "owner-omitted"))
                ]}), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            if case["id"] == "auth-provider-link-email":
                fixture = directory / "link-owners.json"
                fixture.write_text(json.dumps({"run_id": RUN, "accounts": {
                    profile: {"id": f"00000000-0000-4000-8000-{index:012d}",
                              "email": f"{RUN}-owner-{profile}@example.invalid",
                              "password": "Synthetic-Inspect-Only-A9!"}
                    for index, profile in enumerate(("attested", "false", "omitted"), 1)
                }}), encoding="utf-8")
                fixture_args += ["-e", f"K6_BROWSER_FIXTURE_FILE={fixture}",
                                 "-e", f"K6_ORIGIN={self.target['origin']}",
                                 "-e", f"K6_SUMMARY_PATH={directory / 'summary.json'}"]
            return self.invoke(directory, ["inspect", "-e", f"K6_CAMPAIGN_FILE={path}", "-e", f"K6_RUN_ID={RUN}",
                                           "-e", f"K6_AUTH_SAN_PHASE={phase}", "-e", f"K6_CASE_ID={case['id']}",
                                           *fixture_args,
                                           str(HERE / "scenarios" / case["script"])])

    def test_work_connect_pkce_vector_runs_in_the_actual_k6_engine(self):
        # RFC 7636 Appendix B. Inspection alone never executes the VU code.
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            script = directory / "pkce.js"
            helper = json.dumps((HERE / "lib/browser-key.js").as_uri())
            script.write_text(f"import {{ asciiBytes }} from {helper};\n" + """
import encoding from 'k6/encoding';
import { check } from 'k6';
export const options = { vus: 1, iterations: 1, thresholds: { checks: ['rate==1'] } };
export default async function () {
  const verifier = 'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk';
  const digest = await crypto.subtle.digest('SHA-256', asciiBytes(verifier));
  const challenge = encoding.b64encode(digest, 'rawurl');
  if (check(challenge, { 'RFC7636': v => v === 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM' })) {
    console.log('WORK_PKCE_VERIFIED');
  }
}
""", encoding="utf-8")
            result = self.invoke(directory, ["run", "--quiet", "--no-usage-report", "--address",
                                             "127.0.0.1:0", str(script)])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("WORK_PKCE_VERIFIED", result.stderr)

    def test_work_connect_rs256_accepts_real_signatures_but_not_altered_messages(self):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            script = directory / "rs256.js"
            helper = json.dumps((HERE / "lib/browser-key.js").as_uri())
            script.write_text(f"import {{ asciiBytes, rsaPublicSpki }} from {helper};\n" + """
import { check } from 'k6';
export const options = { vus: 1, iterations: 1, thresholds: { checks: ['rate==1'] } };
export default async function () {
  const algorithm = { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
  const keys = await crypto.subtle.generateKey({
    ...algorithm, modulusLength: 3072, publicExponent: new Uint8Array([1, 0, 1]),
  }, true, ['sign', 'verify']);
  const publicJwk = await crypto.subtle.exportKey('jwk', keys.publicKey);
  const publicKey = await crypto.subtle.importKey('spki', rsaPublicSpki(publicJwk), algorithm, false, ['verify']);
  const message = asciiBytes('protected.payload');
  const signature = await crypto.subtle.sign(algorithm, keys.privateKey, message);
  const accepted = await crypto.subtle.verify(algorithm, publicKey, signature, message);
  const altered = await crypto.subtle.verify(algorithm, publicKey, signature, asciiBytes('protected.altered'));
  if (check({ accepted, altered }, {
    'valid RS256 signature': v => v.accepted,
    'altered input rejected': v => !v.altered,
  })) console.log('WORK_RS256_VERIFIED');
}
""", encoding="utf-8")
            result = self.invoke(directory, ["run", "--quiet", "--no-usage-report", "--address",
                                             "127.0.0.1:0", str(script)])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("WORK_RS256_VERIFIED", result.stderr)

    def test_browser_public_coordinates_keep_their_leading_zero_in_k6(self):
        # Public-only uncompressed P-256 points with a leading zero in X and Y respectively.
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            script = directory / "coordinates.js"
            helper = json.dumps((HERE / "lib/browser-key.js").as_uri())
            script.write_text(f"import {{ browserPublicJwk }} from {helper};\n" + """
import encoding from 'k6/encoding';
import { Counter } from 'k6/metrics';
const valid = new Counter('valid_public_points');
export const options = { vus: 1, iterations: 1, thresholds: { valid_public_points: ['count==2'] } };
export default async function () {
  valid.add(0);
  for (const point of [
    'BACSt2-Mq7EEWU2DITFRyMQ7FXM_Uz2jcxngeGamLc_gxIhzQAAHia0tKJyBNWkgBdbfAHtO1GywItwcHfhxUmA',
    'BFF-bDkjI-BmpZj74sMTvhFFpB0IeWtnv0TQRMrOGmiSAAQC2jg78wbeCOvSkbaJo9vqveIDhsUZW2sjNVO6a4A',
  ]) {
    const raw = encoding.b64decode(point, 'rawurl');
    const key = await crypto.subtle.importKey('raw', raw, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
    const jwk = await browserPublicJwk(key);
    const x = new Uint8Array(encoding.b64decode(jwk.x, 'rawurl'));
    const y = new Uint8Array(encoding.b64decode(jwk.y, 'rawurl'));
    if (x.length !== 32 || y.length !== 32) throw new Error('SHORT_PUBLIC_COORDINATE');
    const restored = new Uint8Array([4, ...x, ...y]);
    if (encoding.b64encode(restored.buffer, 'rawurl') === point) valid.add(1);
  }
}
""", encoding="utf-8")
            result = self.invoke(directory, ["run", "--quiet", "--no-usage-report", "--address", "127.0.0.1:0",
                                             str(script)])
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_shipped_cases_are_bounded_and_keep_named_check_tags(self):
        catalogue = json.loads((HERE / "scenarios/catalog.json").read_text(encoding="utf-8"))
        for case in catalogue["cases"]:
            with self.subTest(case=case["id"]):
                target = self.bridge_target if case["lifecycle"] == "work-connect" else self.target
                result = self.inspect(case, target)
                self.assertEqual(result.returncode, 0, result.stderr)
                options = json.loads(result.stdout)
                self.assertEqual(list(options["scenarios"]), [case["id"]])
                self.assertEqual(options["scenarios"][case["id"]]["vus"], 1)
                self.assertEqual(options["scenarios"][case["id"]]["iterations"], 1)
        for relative in sorted({case["script"] for case in catalogue["cases"]}):
            source = (HERE / "scenarios" / relative).read_text(encoding="utf-8")
            tags = re.search(r"systemTags:\s*(\[[^\]]+\])", source).group(1)
            with self.subTest(script=relative), tempfile.TemporaryDirectory() as scratch:
                directory = Path(scratch)
                output = directory / "summary.json"
                script = directory / "probe.js"
                summary = json.dumps((HERE / "lib/summary.js").as_uri())
                script.write_text(
                    f"import {{started,completed,project}} from {summary};\n"
                    "import {check} from 'k6';\n"
                    f"export const options={{vus:1,iterations:1,systemTags:{tags}}};\n"
                    "export default function(){started.add(1);check(true,{pass:v=>v});"
                    "check(false,{fail:v=>v});completed.add(1);}\n"
                    "export function handleSummary(data){return project(data,'HTTP','probe');}\n", encoding="utf-8")
                result = self.invoke(directory, ["run", "--quiet", "--no-usage-report", "--address", "127.0.0.1:0",
                                                 "-e", f"K6_RUN_ID={RUN}", "-e", f"K6_SUMMARY_PATH={output}", str(script)])
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(output.read_text(encoding="utf-8"))["checks"],
                                 {"pass": {"passes": 1, "fails": 0}, "fail": {"passes": 0, "fails": 1}})

    def test_bridge_refuses_the_iam_target(self):
        case = {"id": "work-connect-browser", "script": "pilots/work-connect.js", "lifecycle": "work-connect"}
        result = self.inspect(case, self.target)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("WORK_TARGET_INVALID", result.stderr)

    def test_refuses_insecure_foreign_malformed_or_stale_target_metadata(self):
        case = {"id": "iam-health", "script": "smoke/iam-health.js", "lifecycle": "standard"}
        for key, value in (("origin", "http://127.0.0.1:18443"), ("provider", "https://127.0.0.1:18445/oauth/authorize"),
                           ("issuer", "http://127.0.0.1:8080/iam"), ("audience", "foreign"), ("version", 2),
                           ("profile", "legacy"), ("run_id", "b" * 32), ("insecure", True)):
            with self.subTest(key=key):
                result = self.inspect(case, {**self.target, key: value})
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("NATIVE_CAMPAIGN_INVALID", result.stderr)

    def test_scenarios_keep_non_fatal_checks_and_no_fail_fast_observe(self):
        """Deterministic guard: prevent scenarios from aborting all checks on the first failure."""
        # Shrinking ratchet for pre-existing scenarios. New scenarios are strictly capped at <= 3
        # hard prerequisites (e.g. login/session/root-entity creation) and must never pass
        # `required = true` inside an `observe(...)` helper.
        legacy_required_ceilings = {
            "auth/browser-logout.js": 11,
            "auth/browser-password-binding.js": 17,
            "auth/browser-recovery-cutoff.js": 16,
            "auth/browser-totp.js": 43,
            "auth/invitation-email.js": 7,
            "auth/profile-email.js": 5,
            "auth/shared-nat-admission.js": 6,
            "auth/work-ldap.js": 7,
            "auth/work-organizations.js": 13,
        }
        new_scenario_required_ceiling = 3
        observe_fn_re = re.compile(r"function\s+observe\s*\([^)]*\)\s*\{(?P<body>[^}]*)\}", re.S)
        required_record_re = re.compile(r"\brecord\s*\([^;]*,\s*true\s*\)")

        catalogue = json.loads((HERE / "scenarios/catalog.json").read_text(encoding="utf-8"))
        for relative in sorted({case["script"] for case in catalogue["cases"]}):
            source = (HERE / "scenarios" / relative).read_text(encoding="utf-8")
            with self.subTest(script=relative):
                for match in observe_fn_re.finditer(source):
                    self.assertIsNone(
                        required_record_re.search(match.group("body")),
                        f"{relative}: observe() must not pass required=true to record(); use createFailureTracker().observe() so all checks execute and report individually",
                    )
                required_count = len(required_record_re.findall(source))
                ceiling = legacy_required_ceilings.get(relative, new_scenario_required_ceiling)
                self.assertLessEqual(
                    required_count,
                    ceiling,
                    f"{relative}: {required_count} fatal record(..., true) calls exceed ceiling {ceiling}; reserve required=true strictly for hard technical prerequisites (missing session/entity ID)",
                )
