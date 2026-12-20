"""Disposable OpenBao 2.6.2 Transit authority for the native and hosted tests.

The issuer stays in the parent process. Child services receive restricted
per-key action tokens. No operator credentials, provider bodies or data keys
are written to the evidence stream.
"""
import base64
import contextlib
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import time


class FixtureError(Exception):
    """Public, bounded fixture refusal."""


def require(value, reason):
    if not value:
        raise FixtureError(reason)


class Authority:
    """Operator used only against an owned fresh, uninitialized TLS listener."""

    def __init__(self, port, ca):
        self.port = port
        self.context = ssl.create_default_context(cafile=str(ca))
        self.context.minimum_version = ssl.TLSVersion.TLSv1_2
        self._root = None

    def request(self, method, path, body=None, *, status=(200, 204), token=None):
        connection = HTTPSConnection("127.0.0.1", self.port, context=self.context, timeout=4)
        try:
            headers = {"Content-Type": "application/json"}
            credential = self._root if token is None else token
            if credential:
                headers["X-Vault-Token"] = credential
            connection.request(method, "/v1/" + path, None if body is None else json.dumps(body), headers)
            response = connection.getresponse()
            require(response.status in status, "unexpected provider status " + str(response.status))
            raw = response.read(65537)
            require(len(raw) <= 65536, "provider response too large")
            return json.loads(raw) if raw else {}
        finally:
            connection.close()

    def initialize(self):
        require(self.request("GET", "sys/init")["initialized"] is False, "listener already initialized")
        initial = self.request("PUT", "sys/init", {"secret_shares": 1, "secret_threshold": 1})
        require(self.request("PUT", "sys/unseal", {"key": initial["keys"][0]})["sealed"] is False,
                "provider unseal")
        self._root = initial["root_token"]
        require(self.request("GET", "sys/health")["version"] == "2.6.2", "unexpected provider version")
        self.request("POST", "sys/mounts/transit", {"type": "transit"})

    def provision(self, key):
        self.request("POST", "transit/keys/" + key, {
            "type": "aes256-gcm96", "derived": True, "exportable": False,
            "allow_plaintext_backup": False, "convergent_encryption": False,
        })
        self.authorize(key, True)
        auth = self.request("POST", "auth/token/create", {
            "policies": ["use-" + key], "no_default_policy": True, "renewable": False, "ttl": "30m",
        })
        return auth["auth"]["client_token"]

    def authorize(self, key, enabled):
        policy = 'path "transit/keys/' + key + '" { capabilities = ["read"] }\n'
        for action in ("encrypt", "decrypt", "rewrap"):
            capability = "update" if enabled else "deny"
            policy += f'path "transit/{action}/{key}" {{ capabilities = ["{capability}"] }}\n'
        self.request("PUT", "sys/policies/acl/use-" + key, {"policy": policy})

    def rotate(self, key):
        self.request("POST", "transit/keys/" + key + "/rotate", {})

    def metadata(self, key, token):
        return self.request("GET", "transit/keys/" + key, token=token)["data"]


def certificate(root, openssl):
    def run(*args):
        subprocess.run([openssl, *args], cwd=root, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, check=True, timeout=20)

    run("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        "-subj", "/CN=Disposable Transit CA", "-keyout", "ca.key", "-out", "ca.crt",
        "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign")
    run("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
        "-keyout", "server.key", "-out", "server.csr")
    (root / "server.ext").write_text(
        "basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n",
        encoding="ascii")
    run("x509", "-req", "-days", "1", "-in", "server.csr", "-CA", "ca.crt", "-CAkey", "ca.key",
        "-CAcreateserial", "-out", "server.crt", "-extfile", "server.ext")


@contextlib.contextmanager
def temporary_authority():
    with tempfile.TemporaryDirectory(prefix="oodhive-transit-") as directory:
        root = Path(directory)
        bao = str(Path(os.environ["OODHIVE_TEST_BAO"]).resolve(strict=True))
        version = subprocess.check_output([bao, "version"], timeout=8)
        require(version.startswith(b"OpenBao v2.6.2 ("), "expected official OpenBao 2.6.2")
        certificate(root, os.environ.get("OPENSSL", "openssl"))
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        origin = "https://127.0.0.1:" + str(port)
        config = {
            "api_addr": origin, "disable_mlock": True, "disable_clustering": True, "ui": False,
            "storage": {"inmem": {}},
            "listener": {"tcp": {"address": f"127.0.0.1:{port}",
                                 "tls_cert_file": "server.crt", "tls_key_file": "server.key",
                                 "tls_min_version": "tls12"}},
        }
        (root / "server.json").write_text(json.dumps(config), encoding="utf-8")
        env = {k: v for k, v in os.environ.items()
               if k.upper() in ("SYSTEMROOT", "WINDIR", "TMP", "TEMP", "PATH", "HOME")}
        with subprocess.Popen([bao, "server", "-config=server.json"], env=env, cwd=root,
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL) as process:
            try:
                authority = Authority(port, root / "ca.crt")
                deadline = time.monotonic() + 12
                while True:
                    require(process.poll() is None, "provider exited before readiness")
                    try:
                        authority.request("GET", "sys/init")
                        break
                    except (ConnectionRefusedError, TimeoutError):
                        require(time.monotonic() < deadline, "provider readiness timeout")
                        time.sleep(0.05)
                authority.initialize()
                yield authority, root, origin
            finally:
                if process.poll() is None:
                    process.terminate()
                process.wait(timeout=10)


def smoke(authority):
    key = "test-shared"
    token = authority.provision(key)
    metadata = authority.metadata(key, token)
    fields = ("type", "derived", "exportable", "allow_plaintext_backup", "convergent_encryption",
              "deletion_allowed", "min_encryption_version", "min_decryption_version",
              "min_available_version", "latest_version", "imported_key")
    print(json.dumps({k: metadata.get(k) for k in fields}))
    context = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
    data = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
    encrypted = authority.request("POST", "transit/encrypt/" + key,
                                  {"context": context, "plaintext": data, "key_version": 1}, token=token)
    cipher = encrypted["data"]["ciphertext"]
    require(cipher.startswith(("vault:v1:", "bao:v1:")), "unexpected Transit format")
    args = {"context": context, "ciphertext": cipher}
    decrypted = authority.request("POST", "transit/decrypt/" + key, args, token=token)
    require(decrypted["data"]["plaintext"] == data, "round trip failed")
    authority.authorize(key, False)
    authority.request("POST", "transit/decrypt/" + key, args, token=token, status=(403,))
    authority.authorize(key, True)
    authority.rotate(key)
    rotated = authority.request("POST", "transit/rewrap/" + key, {**args, "key_version": 2}, token=token)
    require(rotated["data"]["ciphertext"].startswith(("vault:v2:", "bao:v2:")), "rotation failed")
    print("verified: scoped round trip, refusal, reauthorization and version 2 rewrap")


def serve(authority, root, origin):
    """Keep operator commands on a private inherited pipe, off the HTTP edge."""
    for mode in ("shared", "dedicated", "enterprise"):
        token = authority.provision("test-" + mode)
        path = root / (mode + ".token")
        with path.open("x", encoding="ascii") as file:
            path.chmod(0o600)
            file.write(token)
    print(json.dumps({"origin": origin, "root": str(root)}), flush=True)
    for request in sys.stdin:
        if request == "stop\n":
            break
        action, mode = request.strip().split(":")
        require(mode in ("shared", "dedicated", "enterprise"), "unknown test profile")
        key = "test-" + mode
        if action in ("refuse", "allow"):
            authority.authorize(key, action == "allow")
        elif action == "rotate":
            authority.rotate(key)
        elif action == "trim-first":
            # Only the disposable fixture permits a proof of permanent loss.
            authority.request("POST", "transit/keys/" + key + "/config", {
                "min_encryption_version": 2, "min_decryption_version": 2,
            })
            authority.request("POST", "transit/keys/" + key + "/trim", {"min_available_version": 2})
        else:
            raise FixtureError("unknown fixture operation")
        print("ok", flush=True)


if __name__ == "__main__":
    try:
        with temporary_authority() as (provider, private_dir, address):
            if sys.argv[1:] == ["serve"]:
                serve(provider, private_dir, address)
            elif not sys.argv[1:]:
                smoke(provider)
            else:
                raise FixtureError("unexpected fixture parameters")
    except FixtureError as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except Exception as error:
        print("fixture failed: " + type(error).__name__, file=sys.stderr)
        sys.exit(1)
