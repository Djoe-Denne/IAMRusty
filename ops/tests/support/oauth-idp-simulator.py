"""Synthetic OAuth provider behind a REAL connector; never emits IAM JWTs.

Parent-run only. Credentials come from a private mounted JSON file, never argv.
No request/URL/header logging. Observations contain counters and run ID only.
Optional private input fixture_profile="link-conflicts" requires the test driver
to select fixture_account=a|b|c on /oauth/authorize. A/C share the run's A email;
all IDs and addresses remain synthetic, closed and bound to the issued code.
The mounted hosted-link-email profile also accepts closed owner and LINK
choices on their respective callbacks; selector-free GitLab is unchanged.
"""
import base64
import hashlib
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import ssl
import threading
import time
from urllib.parse import parse_qs, unquote_plus, urlencode, urlsplit


HOSTED_LINK_EMAIL = "hosted-link-email"
HOSTED_EDGE = "https://127.0.0.1:18443"
LINK_CHOICES = {"link-attested": True, "link-false": False, "link-omitted": None}
OWNER_CHOICES = frozenset("owner-" + choice.removeprefix("link-") for choice in LINK_CHOICES)


class Rejected(ValueError):
    def __init__(self):
        super().__init__("synthetic provider request rejected")


class Provider:
    def __init__(self, client_id, client_secret, run_id, clock=time.monotonic, *, instance="gitlab",
                 edge_origin=None, fixture_profile=None):
        if (not re.fullmatch(r"[a-z0-9]{12,32}", run_id)
                or not re.fullmatch(r"[A-Za-z0-9_-]{8,128}", client_id)
                or not isinstance(client_secret, str) or not 16 <= len(client_secret) <= 256
                or instance not in {"gitlab", "simulated"}
                or fixture_profile not in (None, "link-conflicts", HOSTED_LINK_EMAIL)):
            raise Rejected()
        self.client_id, self.secret, self.run_id = client_id, client_secret, run_id
        scheme = "https" if instance == "simulated" else "http"
        origin = edge_origin if edge_origin is not None else scheme + "://127.0.0.1:18080"
        allowed = {"https://127.0.0.1:18080"} if instance == "simulated" else {
            "http://127.0.0.1:18080", HOSTED_EDGE}
        if (origin not in allowed or (fixture_profile == HOSTED_LINK_EMAIL
                and (instance != "gitlab" or origin != HOSTED_EDGE or not re.fullmatch(r"[a-f0-9]{32}", run_id)))):
            raise Rejected()
        self.redirects = frozenset(origin + "/iam/api/auth/" + instance + "/" + path
                                   for path in ("callback", "relink-callback", "signup-callback"))
        if fixture_profile == HOSTED_LINK_EMAIL:
            self.link_redirect = origin + "/iam/api/auth/github/callback"
            self.owner_redirect = origin + "/iam/api/auth/gitlab/signup-callback"
            self.browser_signup_redirect = origin + "/iam/api/auth/github/signup-callback"
            self.redirects = self.redirects | {self.link_redirect, self.browser_signup_redirect}
        self.user_id = int.from_bytes(hashlib.sha256(run_id.encode()).digest()[:8], "big") & ((1 << 63) - 1)
        self.fixture_profile = fixture_profile
        self.clock, self.lock = clock, threading.Lock()
        self.codes, self.tokens = {}, {}
        self.counts = dict(authorize=0, token=0, profile=0, pkce_validated=0)

    def _purge(self):
        now = self.clock()
        self.codes = {key: value for key, value in self.codes.items() if value[0] > now}
        self.tokens = {key: value for key, value in self.tokens.items() if value[0] > now}

    def authorize(self, values):
        # Test-driver selection is accepted only on this normal authorization
        # hop, never as a mutable account switch or an arbitrary identity input.
        account = values.get("fixture_account")
        if ((self.fixture_profile is None and "fixture_account" in values)
                or (self.fixture_profile == "link-conflicts" and account not in ("a", "b", "c"))):
            raise Rejected()
        redirect = values.get("redirect_uri")
        if self.fixture_profile == HOSTED_LINK_EMAIL:
            if redirect == self.link_redirect and "fixture_account" in values:
                if account not in LINK_CHOICES:
                    raise Rejected()
            elif "fixture_account" in values and (redirect != self.owner_redirect or account not in OWNER_CHOICES):
                raise Rejected()
        if (values.get("response_type") != "code" or values.get("client_id") != self.client_id
                or values.get("redirect_uri") not in self.redirects
                or values.get("code_challenge_method") != "S256"
                or not re.fullmatch(r"[A-Za-z0-9_-]{43}", values.get("code_challenge", ""))
                or not 1 <= len(values.get("state", "")) <= 2048):
            raise Rejected()
        with self.lock:
            self._purge()
            if len(self.codes) >= 128:
                raise Rejected()
            code = secrets.token_urlsafe(32)
            self.codes[code] = (self.clock() + 120, values["redirect_uri"], values["code_challenge"], account)
            self.counts["authorize"] += 1
            return code

    def exchange(self, values):
        with self.lock:
            self._purge()
            # A failed binding attempt burns the code too; no retry oracle.
            record = self.codes.pop(values.get("code", ""), None)
            verifier = values.get("code_verifier", "")
            challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
            if (not record or "fixture_account" in values or values.get("grant_type") != "authorization_code"
                    or values.get("client_id") != self.client_id
                    or not hmac.compare_digest(values.get("client_secret", "").encode(), self.secret.encode())
                    or values.get("redirect_uri") != record[1]
                    or not re.fullmatch(r"[A-Za-z0-9._~-]{43,128}", verifier)
                    or not hmac.compare_digest(challenge, record[2]) or len(self.tokens) >= 128):
                raise Rejected()
            token = secrets.token_urlsafe(32)
            self.tokens[token] = (self.clock() + 300, record[3])
            self.counts["token"] += 1
            self.counts["pkce_validated"] += 1
            return dict(access_token=token, token_type="Bearer", expires_in=300, scope="read_user")

    def profile(self, authorization):
        with self.lock:
            self._purge()
            if not authorization.startswith("Bearer ") or authorization[7:] not in self.tokens:
                raise Rejected()
            self.counts["profile"] += 1
            account = self.tokens[authorization[7:]][1]
            if self.fixture_profile == "link-conflicts":
                # Run-scoped, closed synthetic identities. A and C deliberately
                # share an email; their distinct IDs isolate email-only refusal.
                identity = self.run_id + "-" + account
                user_id = int.from_bytes(hashlib.sha256(identity.encode()).digest()[:8], "big") & ((1 << 63) - 1)
                email_account = "a" if account == "c" else account
                return dict(id=user_id, username=identity, name="OAuth proof account",
                            email=self.run_id + "-" + email_account + "@example.invalid",
                            email_verified=True, confirmed_at="2026-10-28T00:00:00Z")
            if self.fixture_profile == HOSTED_LINK_EMAIL and account is not None:
                identity = self.run_id + "-" + account
                result = dict(id=identity, username=identity, email=identity + "@example.invalid")
                verified = LINK_CHOICES.get(account, True)
                if verified is not None:
                    result["email_verified"] = verified
                return result
            return dict(id=self.user_id, username=self.run_id, name="OAuth proof account",
                        email=self.run_id + "@example.invalid", email_verified=True,
                        confirmed_at="2026-10-28T00:00:00Z")

    def observations(self):
        with self.lock:
            value = dict(run_id=self.run_id, **self.counts)
            if self.fixture_profile == HOSTED_LINK_EMAIL:
                value["fixture_profile"] = HOSTED_LINK_EMAIL
            return value


def fields(raw):
    parsed = parse_qs(raw, keep_blank_values=True, strict_parsing=True, max_num_fields=16)
    if any(len(values) != 1 for values in parsed.values()):
        raise Rejected()
    return {key: values[0] for key, values in parsed.items()}


def handler(provider):
    class Handler(BaseHTTPRequestHandler):
        server_version = "SyntheticOAuth"

        def log_message(self, *_):
            pass

        def setup(self):
            super().setup()
            self.connection.settimeout(5)

        def reply(self, status, value, location=None):
            body = json.dumps(value).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Referrer-Policy", "no-referrer")
            self.send_header("Content-Length", str(len(body)))
            if location:
                self.send_header("Location", location)
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            try:
                if len(self.path) > 8192:
                    raise Rejected()
                url = urlsplit(self.path)
                if url.scheme or url.netloc or url.fragment:
                    raise Rejected()
                if url.path == "/oauth/authorize":
                    values = fields(url.query)
                    code = provider.authorize(values)
                    self.reply(303, {}, values["redirect_uri"] + "?" + urlencode(dict(code=code, state=values["state"])))
                elif url.path in {"/api/v4/user", "/user"} and not url.query:
                    self.reply(200, provider.profile(self.headers.get("Authorization", "")))
                elif url.path == "/observations" and not url.query:
                    self.reply(200, provider.observations())
                else:
                    raise Rejected()
            except (ValueError, UnicodeError):
                self.reply(400, dict(error="invalid_request"))

        def do_POST(self):
            try:
                if (self.path != "/oauth/token" or self.headers.get("Transfer-Encoding")
                        or self.headers.get("Content-Type", "").split(";")[0] != "application/x-www-form-urlencoded"):
                    raise Rejected()
                lengths = self.headers.get_all("Content-Length", [])
                if len(lengths) != 1 or not re.fullmatch(r"[0-9]{1,5}", lengths[0]):
                    raise Rejected()
                size = int(lengths[0])
                if not 1 <= size <= 8192:
                    raise Rejected()
                raw = self.rfile.read(size)
                if len(raw) != size:
                    raise Rejected()
                values = fields(raw.decode("utf-8"))
                authorization = self.headers.get_all("Authorization", [])
                # oauth2::BasicClient defaults to HTTP Basic client auth. Accept
                # that real connector protocol, never ambiguous double auth.
                if authorization:
                    if len(authorization) != 1 or not authorization[0].startswith("Basic ") or "client_secret" in values:
                        raise Rejected()
                    credentials = base64.b64decode(authorization[0][6:], validate=True).decode("utf-8").split(":")
                    if len(credentials) != 2:
                        raise Rejected()
                    client_id, client_secret = map(unquote_plus, credentials)
                    if "client_id" in values and values["client_id"] != client_id:
                        raise Rejected()
                    values.update(client_id=client_id, client_secret=client_secret)
                self.reply(200, provider.exchange(values))
            except (ValueError, UnicodeError):
                self.close_connection = True
                self.reply(400, dict(error="invalid_grant"))

    return Handler


def main():
    try:
        inputs = json.loads(Path(os.environ["OAUTH_PROOF_INPUT_FILE"]).read_text(encoding="utf-8"))
        provider = Provider(inputs["client_id"], inputs["client_secret"], inputs["run_id"],
                            instance=inputs.get("instance", "gitlab"), edge_origin=inputs.get("edge_origin"),
                            fixture_profile=inputs.get("fixture_profile"))
        native = inputs.get("edge_origin") == "https://127.0.0.1:18443"
        tls = None
        if native:
            # Native profile is HTTPS on both public and in-cluster transports.
            # Only the leaf/key are mounted; never a CA private key.
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.minimum_version = ssl.TLSVersion.TLSv1_2
            tls.load_cert_chain(inputs["tls_cert_file"], inputs["tls_key_file"])
        server = ThreadingHTTPServer(("0.0.0.0", 8080), handler(provider))
        if tls is not None:
            server.socket = tls.wrap_socket(server.socket, server_side=True)
        server.daemon_threads = True
        server.serve_forever()
    except Exception:
        # No traceback may disclose credentials or request bodies.
        raise SystemExit("synthetic provider stopped; details redacted") from None


if __name__ == "__main__":
    main()
