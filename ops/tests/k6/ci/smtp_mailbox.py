"""Private SMTP observations for one disposable hosted shard."""
import base64
from contextlib import contextmanager
from datetime import datetime, timezone
from email import policy
from email.parser import BytesParser
from hashlib import sha256
from html.parser import HTMLParser
import os
import re
import secrets
import subprocess
import time
import tomllib
from urllib.parse import unquote

from binaries import ROOT, Refused, require, strict_json
from browser_recovery import wait_for

SIGNUP = "user_signed_up"
RESET = "password_reset_requested"
PROFILE = "profile_email_verification_requested"
INVITATION = "invitation_created"
EVENTS = (SIGNUP, RESET, PROFILE, INVITATION)
ORIGIN = "https://127.0.0.1:18443"
API = "http://127.0.0.1:8025/api"
LIMIT = 2 * 1024 * 1024
UUID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")


def _encoded(raw):
    return base64.urlsafe_b64encode(raw).decode("ascii").rstrip("=")


def receiver_keys(runtime):
    """Use the admitted OpenSSL binary, with PKCS#8 and SPKI on pipes only."""
    private = runtime.cli("openssl", ["genpkey", "-algorithm", "X25519", "-outform", "DER"])
    public = runtime.cli("openssl", ["pkey", "-inform", "DER", "-pubout", "-outform", "DER"], stdin=private)
    # Accept only RFC 8410's exact X25519 encodings, without optional attributes.
    require(private[:-32] == bytes.fromhex("302e020100300506032b656e04220420")
            and public[:-32] == bytes.fromhex("302a300506032b656e032100")
            and any(private[-32:]) and any(public[-32:]), "E2E_MAIL_KEY_FORMAT")
    return _encoded(private[-32:]), _encoded(public[-32:]), _encoded(sha256(public[-32:]).digest())


def _blob(revision, path):
    # An archived image can target a different revision. Never substitute the
    # harness checkout's templates or fetch files with repository credentials.
    result = subprocess.run(["git", "--no-replace-objects", "cat-file", "blob", f"{revision}:{path}"],
                            cwd=ROOT, capture_output=True, timeout=10,
                            env={**os.environ, "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"})
    require(result.returncode == 0 and 0 < len(result.stdout) <= 65536, "E2E_MAIL_TEMPLATE_SOURCE")
    return result.stdout.decode("utf-8")


def provision(campaign):
    """Stage only the matching descriptors/templates and purpose-specific Secrets."""
    revision = campaign.state["images"]["target_sha"]
    require(re.fullmatch(r"[a-f0-9]{40}", revision), "E2E_MAIL_REVISION")
    files, subjects = {}, {}
    for event in EVENTS:
        descriptor = event + ".toml"
        files[descriptor] = _blob(revision, "services/Telegraph/resources/communication_descriptor/" + descriptor)
        email = tomllib.loads(files[descriptor]).get("email", {})
        require(email.get("template") == event and email.get("mode") == "html"
                and re.fullmatch(r"[ -~]{1,128}", email.get("subject", "")), "E2E_MAIL_DESCRIPTOR")
        subjects[event] = email["subject"]
        for suffix in ("_email.txt", "_email.html"):
            filename = event + suffix
            files[filename] = _blob(revision, "services/Telegraph/resources/templates/" + filename)
            require(files[filename].strip(), "E2E_MAIL_TEMPLATE_SOURCE")
    require(len(set(subjects.values())) == len(EVENTS), "E2E_MAIL_DESCRIPTOR")
    name = campaign.state["name"]
    private, public, fingerprint = receiver_keys(campaign.r)
    campaign.secret(name + "-delivery-private", {"key": private})
    campaign.secret(name + "-delivery-public", {"key": public})
    campaign.secret(name + "-reset-delivery", {"token": secrets.token_hex(32)})
    campaign.create({"apiVersion": "v1", "kind": "ConfigMap", "immutable": True,
                     "metadata": {"name": name + "-mail-resources"}, "data": files})
    return Mailbox(campaign, subjects, fingerprint)


class _Anchors(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = []

    def handle_starttag(self, tag, attrs):
        if tag == "a":
            href, = [value for key, value in attrs if key == "href"]
            self.links.append(href)


def _proof(event, recipient, link):
    if event == SIGNUP:
        # This origin is a literal in the production signup templates. Never
        # follow it. The parent submits to its fixed, TLS-verified IAM endpoint.
        match = re.fullmatch(r"https://www\.oodhive\.org/verify-email\?email=([^&#?]+)&token=([a-f0-9]{64})", link)
        require(match and unquote(match[1], errors="strict") == recipient, "E2E_MAIL_SIGNUP_LINK")
        return match[2]
    prefix = ORIGIN + {PROFILE: "/account/settings#", RESET: "/reset-password#token=",
                       INVITATION: "/invitations#token="}[event]
    require(link.startswith(prefix), "E2E_MAIL_DESTINATION")
    token = link[len(prefix):]
    if event == PROFILE:
        require(re.fullmatch(r"[a-zA-Z0-9_-]{43}", token)
                and _encoded(base64.urlsafe_b64decode(token + "=")) == token, "E2E_MAIL_PROFILE_LINK")
    else:
        require(re.fullmatch(r"[a-f0-9]{64}", token), "E2E_MAIL_TOKEN_FORMAT")
    return token


def _message(data, event, subject, sender, recipient):
    require(isinstance(data, str) and 0 < len(data) <= 65536, "E2E_MAIL_BODY")
    message = BytesParser(policy=policy.strict).parsebytes(data.encode("utf-8"))
    for header, expected in (("From", sender), ("To", recipient)):
        value, = message.get_all(header, [])
        address, = value.addresses
        require(not value.defects and address.addr_spec == expected, "E2E_MAIL_ADDRESS")
    require(message.get_all("Subject") == [subject]
            and not any(name.lower() in ("cc", "bcc") or name.lower().startswith("resent-") for name in message)
            and message.get_content_type() == "multipart/alternative", "E2E_MAIL_HEADERS")
    plain, markup = message.iter_parts()
    require(plain.get_content_type() == "text/plain" and markup.get_content_type() == "text/html"
            and not plain.is_attachment() and not markup.is_attachment(), "E2E_MAIL_MIME")
    # A template may show the same link twice. Both alternatives must agree
    # on exactly one distinct URL, including its complete query or fragment.
    urls = set(re.findall(r"https?://\S+", plain.get_content(errors="strict"), re.IGNORECASE))
    anchors = _Anchors()
    anchors.feed(markup.get_content(errors="strict"))
    anchors.close()
    require(len(urls) == 1 and urls == set(anchors.links), "E2E_MAIL_LINKS")
    return _proof(event, recipient, urls.pop())


def _writer_query(event, subject, email, inviter, key_id, started):
    """Select a single active verifier. No SMTP proof or link enters SQL."""
    require(UUID.fullmatch(subject) and re.fullmatch(r"[a-zA-Z0-9_-]{43}", key_id), "E2E_MAIL_BINDING")
    body = "o.payload_json" if event == PROFILE else "o.payload_json->'data'"
    digest, settled = "v.token_digest", "o.status='published'"
    if event == INVITATION:
        require(isinstance(inviter, str) and UUID.fullmatch(inviter), "E2E_MAIL_INVITER")
        source = f"""JOIN public.organization_invitations v ON v.organization_id=o.aggregate_id
            AND v.id::text=d.body->>'invitation_id' AND v.aggregate_id COLLATE "C"='{email}'
            AND v.invited_by_user_id='{inviter}' AND v.status='Pending' AND v.accepted_at IS NULL
            AND d.body->>'organization_id'=v.organization_id::text
            AND d.body->>'invited_by_user_id'=v.invited_by_user_id::text"""
    else:
        source = f"""JOIN public.user_emails e ON e.user_id=o.aggregate_id
            AND e.email COLLATE "C"='{email}' AND d.body->>'user_id'=e.user_id::text """
        if event == RESET:
            digest = "v.token_hash"
            source += """JOIN public.password_reset_tokens v ON v.user_id=e.user_id
                AND v.used_at IS NULL AND e.is_primary AND e.is_verified
                JOIN public.password_reset_delivery_events r ON r.event_id=o.event_id
                AND r.normalized_email=e.email AND r.attempts>0"""
            settled += " AND r.active_attempt IS NULL AND NOT r.retryable"
        else:
            if event == PROFILE:
                digest = "encode(v.token_digest, 'hex')"
                source += "JOIN public.profile_email_verifications v ON NOT e.is_primary AND v.confirmed_at IS NULL"
            else:
                source += "JOIN public.user_email_verification v ON e.is_primary AND v.consumed_at IS NULL"
            source += ' AND v.address_id=e.id AND v.user_id=e.user_id AND v.email=e.email COLLATE "C" AND NOT e.is_verified'
    return f"""SELECT CASE WHEN {settled} THEN {digest} ELSE 'pending' END
        FROM public.rustycog_outbox_events o CROSS JOIN LATERAL (SELECT {body} AS body) d
        {source}
        WHERE o.event_type='{event}' AND o.aggregate_id='{subject}' AND o.version=2
          AND o.occurred_at >= to_timestamp({started:.6f}) AND v.expires_at>clock_timestamp()
          AND abs(extract(epoch FROM (v.expires_at-(d.body->>'expires_at')::timestamptz))) < 0.000002
          AND d.body->>'event_type'=o.event_type AND d.body->>'event_id'=o.event_id::text
          AND d.body->>'aggregate_id'=o.aggregate_id::text AND d.body->>'version'='2'
          AND d.body->>'email' COLLATE "C"='{email}'
          AND d.body->'delivery'->>'version'='1' AND d.body->'delivery'->>'key_id'='{key_id}'
          AND d.body->'delivery' ?& ARRAY['enc','ciphertext','issued_at','not_after']
          AND NOT (d.body ?| ARRAY['token','invitation_token','verification_token','verification_url','reset_token'])
          AND NOT (o.payload_json ?| ARRAY['token','invitation_token','verification_token','verification_url','reset_token'])
          AND (SELECT count(*) FROM public.rustycog_outbox_events x
               WHERE x.event_type=o.event_type AND x.aggregate_id=o.aggregate_id)=1"""


class Mailbox:
    def __init__(self, campaign, subjects, key_id):
        self.campaign = campaign
        self.subjects = subjects
        self.key_id = key_id
        self.run = campaign.state["run_id"]
        require(re.fullmatch(r"[0-9a-f]{32}", self.run) and campaign.state["name"] == "k6-" + self.run
                and campaign.session_replica.writer == "k6_" + self.run, "E2E_MAIL_SCOPE")
        self._pod_uid = None

    def _request(self, *, delete=False):
        # Campaign.pod verifies the owned Deployment and ReplicaSet chain.
        # Use the admitted recovery image's curl, with no service or port forward.
        pod = self.campaign.pod("mesh-telegraph")
        meta = pod["metadata"]
        status, = [s for s in pod["status"]["containerStatuses"] if s["name"] == "mailhog"]
        require(meta["labels"].get("aiforall.dev/k6-run") == self.run
                and meta["labels"].get("aiforall.dev/k6-role") == "mesh-telegraph"
                and meta["name"].startswith(f"k6-{self.run}-mesh-telegraph-")
                and UUID.fullmatch(meta["uid"]) and self._pod_uid in (None, meta["uid"])
                and status["ready"] is True and status["restartCount"] == 0, "E2E_MAIL_POD")
        self._pod_uid = meta["uid"]
        curl = ["curl", "--disable", "--silent", "--fail", "--noproxy", "*", "--max-time", "3",
                "--max-filesize", str(LIMIT), "--proto", "=http"]
        if delete:
            curl += ["--request", "DELETE", "--output", "/dev/null", "--write-out", "%{http_code}",
                     API + "/v1/messages"]
        else:
            curl += [API + "/v2/messages?start=0&limit=16"]
        return self.campaign.r.k(["exec", meta["name"], "-c", "telegraph", "--", *curl], timeout=10)

    def _items(self):
        raw = self._request()
        require(len(raw) <= LIMIT, "E2E_MAIL_LIMIT")
        page = strict_json(raw)
        require(type(page) is dict and type(page.get("items")) is list
                and all(type(page.get(key)) is int for key in ("start", "total", "count"))
                and page["start"] == 0 and page["total"] == page["count"] == len(page["items"]) <= 16,
                "E2E_MAIL_INCOMPLETE")
        return page["items"]

    def clear(self):
        try:
            require(self._request(delete=True) == b"200" and not self._items(), "E2E_MAIL_NOT_EMPTY")
        except Exception:
            self.campaign.state["mail_cleanup_failed"] = True
            raise Refused("E2E_MAIL_CLEANUP_UNPROVEN") from None

    def _received(self, event, expected, started):
        try:
            result, ids = {}, set()
            sender = f"k6-{self.run}@example.invalid"
            for item in self._items():
                raw, identity = item["Raw"], item["ID"]
                created = datetime.fromisoformat(item["Created"])
                require(created.tzinfo and started <= created.timestamp() <= time.time()
                        and isinstance(identity, str) and 0 < len(identity) <= 128 and identity not in ids,
                        "E2E_MAIL_FRESHNESS")
                ids.add(identity)
                address, = raw["To"]
                target, = item["To"]
                require(address in expected and address not in result and raw["From"] == sender
                        and target["Mailbox"] + "@" + target["Domain"] == address, "E2E_MAIL_ENVELOPE")
                token = _message(raw["Data"], event, self.subjects[event], sender, address)
                result[address] = (identity, token)
            return result if result.keys() == expected else None
        except Refused:
            raise
        except Exception:
            # MIME and URL parser errors can quote arbitrary message data.
            raise Refused("E2E_MAIL_INVALID") from None

    def _verify(self, event, recipients, inviter, started, received):
        database = self.campaign.session_replica.writer + ("_hive" if event == INVITATION else "")
        for address, subject in recipients.items():
            query = _writer_query(event, subject, address, inviter, self.key_id, started)

            def observed():
                value = self.campaign.sql(query, database)
                if value == "pending":
                    return False
                require(re.fullmatch(r"[0-9a-f]{64}", value)
                        and secrets.compare_digest(value, sha256(received[address][1].encode("ascii")).hexdigest()),
                        "E2E_MAIL_VERIFIER")
                return True

            wait_for(observed, "E2E_MAIL_NOT_PUBLISHED", 10)

    @contextmanager
    def capture(self, event, addresses):
        """One empty baseline, one action, one complete batch, mandatory disposal."""
        expected = set(addresses)
        require(event in EVENTS and len(addresses) == len(expected) and 1 <= len(expected) <= 16
                and all(re.fullmatch(self.run + r"-[a-z0-9-]{1,31}@example\.invalid", a) for a in expected),
                "E2E_MAIL_SCOPE")
        try:
            require(not self._items(), "E2E_MAIL_STALE")
            started = datetime.now(timezone.utc).timestamp()
            received = None

            def receive(recipients, *, inviter=None):
                nonlocal received
                require(received is None and recipients.keys() == expected, "E2E_MAIL_SCOPE")
                received = wait_for(lambda: self._received(event, expected, started), "E2E_MAIL_TIMEOUT", 30)
                self._verify(event, recipients, inviter, started, received)
                return {address: token for address, (_, token) in received.items()}

            yield receive
            require(received is not None and self._received(event, expected, started) == received,
                    "E2E_MAIL_CHANGED")
        finally:
            self.clear()
