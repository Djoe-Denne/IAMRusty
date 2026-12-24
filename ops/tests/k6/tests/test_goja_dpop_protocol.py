"""Offline real-k6 (Goja) DPoP payload_hash protocol guard (no Docker, no Kind).

Spins up a stdlib loopback HTTP server on an ephemeral port and runs the real
local ``k6`` binary (Goja JS runtime) against ``ops/tests/k6/lib/browser-session.js``.
Because Goja unmarshals ``response.json()`` into Go ``map[string]interface{}``
with randomized map iteration order, this test catches double-``JSON.stringify``
payload_hash mismatches, Latin-1 vs UTF-8 encoding bugs, and bodyless DELETE
hashing bugs locally in ~1 second without Docker or Kind.
"""

from __future__ import annotations

import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import unittest


K6_ROOT = Path(__file__).resolve().parents[1]


def _b64url_sha256(raw: bytes) -> str:
    return base64.urlsafe_b64encode(hashlib.sha256(raw).digest()).rstrip(b"=").decode("ascii")


def _decode_jwt_claims(token: str) -> dict:
    parts = token.split(".")
    if len(parts) != 3:
        raise ValueError("malformed DPoP JWT")
    payload = parts[1] + "=" * (-len(parts[1]) % 4)
    return json.loads(base64.urlsafe_b64decode(payload).decode("utf-8"))


class _LoopbackVerifier:
    def __init__(self, *, fail_first_challenge_503: bool = False) -> None:
        self.failures: list[str] = []
        self.verified = 0
        self.nonce_seq = 0
        self.challenge_hits = 0
        self.pending_challenge_hits = 0
        self.fail_first_challenge_503 = fail_first_challenge_503
        self.active_nonce = ""
        self.lock = threading.Lock()
        verifier = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format: str, *args) -> None:  # noqa: A002
                return

            def _send_json(self, status: int, body: dict) -> None:
                raw = json.dumps(body).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def _read_body(self) -> bytes:
                length = int(self.headers.get("Content-Length") or "0")
                return self.rfile.read(length) if length > 0 else b""

            def _handle_verify(self, method: str) -> None:
                raw = self._read_body()
                dpop = self.headers.get("DPoP") or ""
                try:
                    claims = _decode_jwt_claims(dpop)
                except Exception as exc:  # noqa: BLE001
                    verifier.failures.append(f"{method} {self.path}: invalid DPoP ({exc})")
                    self._send_json(403, {"error": "bad_dpop"})
                    return
                with verifier.lock:
                    expected_nonce = verifier.active_nonce
                    verifier.active_nonce = ""
                if claims.get("htm") != method:
                    verifier.failures.append(f"{method} {self.path}: htm={claims.get('htm')}")
                if claims.get("nonce") != expected_nonce:
                    verifier.failures.append(f"{method} {self.path}: nonce mismatch")
                if method in ("POST", "PUT", "PATCH", "DELETE"):
                    expected_hash = _b64url_sha256(raw)
                    if claims.get("payload_hash") != expected_hash:
                        verifier.failures.append(
                            f"{method} {self.path}: payload_hash mismatch "
                            f"(got={claims.get('payload_hash')} expected={expected_hash} len={len(raw)})"
                        )
                        self._send_json(403, {"error": "payload_hash_mismatch"})
                        return
                with verifier.lock:
                    verifier.verified += 1
                self._send_json(200, {"ok": True, "len": len(raw)})

            def do_GET(self) -> None:  # noqa: N802
                if self.path == "/seed":
                    self._send_json(
                        200,
                        {"reference": {"record": "rec-1", "revision": 2, "scope": "org-a", "active": True}},
                    )
                    return
                self._handle_verify("GET")

            def do_POST(self) -> None:  # noqa: N802
                if self.path == "/iam/api/browser/challenge":
                    self._read_body()
                    with verifier.lock:
                        verifier.pending_challenge_hits += 1
                        if verifier.fail_first_challenge_503 and verifier.pending_challenge_hits == 1:
                            self._send_json(503, {"error": "authentication_unavailable"})
                            return
                        verifier.nonce_seq += 1
                        verifier.active_nonce = f"nonce-{verifier.nonce_seq}"
                        nonce = verifier.active_nonce
                    self._send_json(200, {"nonce": nonce, "key_id": "k1", "expires_in": 60})
                    return
                if self.path == "/iam/api/browser/session-challenge":
                    self._read_body()
                    with verifier.lock:
                        verifier.challenge_hits += 1
                        if verifier.fail_first_challenge_503 and verifier.challenge_hits == 1:
                            self._send_json(503, {"error": "replica_not_visible"})
                            return
                        verifier.nonce_seq += 1
                        verifier.active_nonce = f"nonce-{verifier.nonce_seq}"
                        nonce = verifier.active_nonce
                    self._send_json(200, {"nonce": nonce, "key_id": "k1", "expires_in": 60})
                    return
                self._handle_verify("POST")

            def do_DELETE(self) -> None:  # noqa: N802
                self._handle_verify("DELETE")

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self) -> "_LoopbackVerifier":
        self.thread.start()
        return self

    def __exit__(self, *_args) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)


def _k6_binary() -> str | None:
    configured = os.environ.get("AIFORALL_K6")
    if configured and Path(configured).is_file():
        return configured
    return shutil.which("k6")


class GojaDpopProtocolTests(unittest.TestCase):
    @unittest.skipUnless(_k6_binary(), "k6 binary not installed on PATH or AIFORALL_K6")
    def test_browser_session_matches_wire_bytes_under_real_goja_runtime(self) -> None:
        k6_bin = _k6_binary()
        assert k6_bin is not None
        helper = (K6_ROOT / "lib/browser-session.js").resolve().as_uri()
        script = f"""
import http from 'k6/http';
import {{ browserSession }} from {json.dumps(helper)};

export const options = {{ vus: 1, iterations: 1 }};

export default async function () {{
  const origin = __ENV.ORIGIN;
  const seeded = http.get(`${{origin}}/seed`).json();
  const client = await browserSession(origin);
  for (let i = 0; i < 6; i += 1) {{
    const res = await client.resource('POST', '/verify', {{ action: 'search', reference: seeded.reference }}, `map-${{i}}`);
    if (res.status !== 200) throw new Error(`map-${{i}} failed: ${{res.status}}`);
  }}
  const work = await client.workReference('/verify', {{ action: 'work', reference: seeded.reference }}, 'work-ref', 'op-1');
  if (work.status !== 200) throw new Error(`work-ref failed: ${{work.status}}`);
  const utf8 = await client.resource('POST', '/verify', {{ text: 'é'.repeat(64) + '🔐' }}, 'utf8');
  if (utf8.status !== 200) throw new Error(`utf8 failed: ${{utf8.status}}`);
  const del = await client.resource('DELETE', '/verify', undefined, 'bodyless-delete');
  if (del.status !== 200) throw new Error(`delete failed: ${{del.status}}`);
  const get = await client.resource('GET', '/verify', undefined, 'get-read');
  if (get.status !== 200) throw new Error(`get failed: ${{get.status}}`);
}}
"""
        with _LoopbackVerifier() as verifier, tempfile.TemporaryDirectory(prefix="k6-goja-dpop-") as tmp:
            script_path = Path(tmp) / "dpop_probe.js"
            script_path.write_text(script, encoding="utf-8")
            proc = subprocess.run(
                [k6_bin, "run", "--quiet", "--no-usage-report", "-e", f"ORIGIN=http://127.0.0.1:{verifier.port}", str(script_path)],
                cwd=K6_ROOT,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=30,
            )
            self.assertEqual(proc.returncode, 0, f"k6 failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
            self.assertEqual(verifier.failures, [])
            self.assertEqual(verifier.verified, 10)

    @unittest.skipUnless(_k6_binary(), "k6 binary not installed on PATH or AIFORALL_K6")
    def test_transient_503_session_challenge_retry_preserves_nominal_request_contract(self) -> None:
        k6_bin = _k6_binary()
        assert k6_bin is not None
        with _LoopbackVerifier(fail_first_challenge_503=True) as verifier, tempfile.TemporaryDirectory(
            prefix="k6-goja-503-retry-"
        ) as tmp:
            root = Path(tmp)
            (root / "lib").mkdir()
            (root / "scenarios").mkdir()
            for name in ("browser-session.js", "browser-key.js", "campaign-target.js", "case-contract.js", "summary.js"):
                shutil.copyfile(K6_ROOT / "lib" / name, root / "lib" / name)
            catalogue = {
                "version": 1,
                "cases": [
                    {
                        "id": "retry-probe",
                        "script": "retry-probe.js",
                        "phase": "HTTP",
                        "lifecycle": "standard",
                        "timeout_seconds": 30,
                        "requests": 4,
                        "checks": {"pending-verified": "functional", "verified": "functional"},
                    }
                ],
            }
            (root / "scenarios/catalog.json").write_text(json.dumps(catalogue), encoding="utf-8")
            script = """
import { browserSession, record } from '../lib/browser-session.js';
import { scenarioContract } from '../lib/case-contract.js';

const contract = scenarioContract('retry-probe');

export const options = {
  scenarios: { 'retry-probe': { executor: 'per-vu-iterations', vus: 1, iterations: 1 } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

export default async function () {
  contract.start();
  const client = await browserSession(__ENV.ORIGIN);
  const login = await client.password({ email: 'probe@example.invalid', password: 'secret' }, 'login');
  record(contract, 'pending-verified', login.status === 200, true);
  const res = await client.resource('GET', '/verify', undefined, 'read');
  record(contract, 'verified', res.status === 200, true);
  contract.finish();
}

export function handleSummary(data) {
  return contract.summary(data);
}
"""
            script_path = root / "scenarios/retry-probe.js"
            script_path.write_text(script, encoding="utf-8")
            summary_path = root / "summary.json"
            proc = subprocess.run(
                [
                    k6_bin,
                    "run",
                    "--quiet",
                    "--no-usage-report",
                    "-e",
                    f"ORIGIN=http://127.0.0.1:{verifier.port}",
                    "-e",
                    "K6_RUN_ID=" + "0" * 32,
                    "-e",
                    f"K6_SUMMARY_PATH={summary_path}",
                    str(script_path),
                ],
                cwd=root,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=30,
            )
            self.assertEqual(proc.returncode, 0, f"k6 failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}")
            self.assertEqual(verifier.pending_challenge_hits, 2)
            self.assertEqual(verifier.challenge_hits, 2)
            self.assertEqual(verifier.verified, 2)
            summary = json.loads(summary_path.read_text(encoding="utf-8"))
            self.assertEqual(summary["requests"], 4)
            self.assertEqual(
                summary["checks"],
                {
                    "pending-verified": {"passes": 1, "fails": 0},
                    "verified": {"passes": 1, "fails": 0},
                },
            )


if __name__ == "__main__":
    unittest.main()
