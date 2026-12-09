"""Conservative reset timing and source attribution for hosted qualification."""

from dataclasses import dataclass
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import base64
import http.client
import json
import re
import secrets
import ssl
import time
import uuid
from urllib.parse import quote, urlencode

from binaries import Refused, require, strict_json
from late_check import PORT as LATE_PORT
from pki import ORGANIZATION_SLUG
from recovery_monolith import PORT as MONOLITH_PORT, STANDALONE_PORTS, snapshot_fixture

AUTHORITY_COUNTER = "cluster.session_authority.upstream_rq_total"
IAM_DOWNSTREAM_COUNTER = "cluster.iam.upstream_rq_total"
SUBSCRIBER_EPOCHS = "iam_session_liveness_epochs"
DIRECT_PORT = 18446
EDGE_PORT = 18443
GATEWAY_COUNTS = re.compile(
    r"replica_decisions=(\d+) authority_decisions=(\d+) unavailable=(\d+)"
)
PROOF_AGE = re.compile(r"proof_age_ms=Some\((\d+)\)")
UUID = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
SECOND = 1_000_000_000


@dataclass(frozen=True)
class Observation:
    started_ns: int
    completed_ns: int
    status: int


def observe(request):
    started = time.clock_gettime_ns(time.CLOCK_BOOTTIME)
    status = request()
    return Observation(started, time.clock_gettime_ns(time.CLOCK_BOOTTIME), status)


def cutoff(lower_bound_ns, observations):
    """Require a completed denial by the deadline and a fresh request after it."""
    deadline = lower_bound_ns + 5_000_000_000
    require(bool(observations), "E2E_RESET_NO_OBSERVATIONS")
    for item in observations:
        require(lower_bound_ns <= item.started_ns <= item.completed_ns
                and item.status in (200, 403, 503), "E2E_RESET_OBSERVATION_INVALID")
        require(item.status != 200 or item.started_ns < deadline, "E2E_RESET_LATE_ADMISSION")
    denied = [item for item in observations if item.status in (403, 503)]
    by_deadline = [item.completed_ns for item in denied if item.completed_ns <= deadline]
    require(bool(by_deadline), "E2E_RESET_DENIAL_BOUND_UNPROVEN")
    require(any(item.started_ns >= deadline for item in denied), "E2E_RESET_POST_BOUND_UNPROVEN")
    return (min(by_deadline) - lower_bound_ns + 999_999) // 1_000_000


def replica_only(before, after, authority_before, authority_after, expected, phase="nominal"):
    """A downstream status is insufficient without both independent witnesses."""
    counts = tuple(right - left for left, right in zip(before, after, strict=True))
    require(expected > 0 and counts == (expected, 0, 0),
            f"E2E_REPLICA_DECISION_SOURCE:{phase}:{expected}:{counts}")
    require(authority_after == authority_before,
            f"E2E_REPLICA_AUTHORITY_CALL:{phase}:{authority_after - authority_before}")


def fresh_gateway_totals(messages, after, *, require_proof=False):
    # Kubernetes serializes the since-time query at whole-second precision.
    # Use the worker's per-line timestamp at the actual measurement boundary.
    for line in reversed(re.sub(r"\x1b\[[0-9;]*m", "", messages).splitlines()):
        counts = GATEWAY_COUNTS.search(line)
        if "session admission totals" in line and counts:
            try:
                stamp = datetime.fromisoformat(line.split(" ", 1)[0])
            except ValueError:
                continue
            if stamp.tzinfo is not None and stamp > after:
                if require_proof:
                    age = PROOF_AGE.search(line)
                    if age is None or int(age[1]) >= 2000:
                        return None
                return tuple(map(int, counts.groups()))
    return None


def wait_for(condition, error, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(0.2)
    raise Refused(error)


def fixture_event_token(sql, database, subject, event, field):
    # Event/field names are constants and the account ID is validated before use.
    # SQL stdout remains private.
    token = sql(
        f"SELECT payload_json->'data'->>'{field}' FROM public.rustycog_outbox_events "
        f"WHERE aggregate_id = '{subject}' AND event_type = '{event}' "
        "ORDER BY created_at DESC LIMIT 1;", database)
    require(re.fullmatch(r"[a-zA-Z0-9_-]{16,100}", token), "E2E_RESET_FIXTURE_EVENT")
    return token


def register_password_account(request, sql, database, email, username_prefix):
    password = "A9!" + secrets.token_hex(20)
    status, raw = request("POST", "/api/auth/signup", payload={"email": email, "password": password})
    require(status == 202, "E2E_PASSWORD_FIXTURE_SIGNUP")
    registered = strict_json(raw)
    subject = registered["user"]["id"]
    require(isinstance(subject, str) and re.fullmatch(UUID, subject), "E2E_RESET_FIXTURE_SUBJECT")
    status, _ = request("POST", "/api/auth/complete-registration", payload={
        "registration_token": registered["registration_token"],
        "username": username_prefix + "_" + subject.split("-")[0]})
    require(status == 200, "E2E_PASSWORD_FIXTURE_REGISTRATION")
    token = fixture_event_token(sql, database, subject, "user_signed_up", "verification_token")
    status, _ = request("GET", "/api/auth/verify?" + urlencode({"email": email, "token": token}))
    require(status == 200, "E2E_RESET_FIXTURE_VERIFY")
    return {"id": subject, "email": email, "password": password}


class HostedRecovery:
    def __init__(self, campaign, replica):
        self.campaign = campaign
        self.replica = replica
        self.gateway_id = self.gateway_identity()
        pki = campaign.root / "private/pki"
        self.tls = ssl.create_default_context(cafile=str(pki / "ca.crt"))
        status, raw = self.request("GET", "/.well-known/jwks.json")
        require(status == 200, "E2E_RESET_DIRECT_JWKS_HTTP")
        keys = strict_json(raw)["keys"]
        require(any(key.get("kid") == campaign.state["run_id"] and key.get("kty") == "RSA" for key in keys),
                "E2E_RESET_DIRECT_JWKS_KEY")

    def request(self, method, path, *, payload=None, token=None, port=DIRECT_PORT, timeout=4, service="iam",
                headers=None):
        headers = {"Accept": "application/json"} | (headers or {})
        if payload is not None:
            headers["Content-Type"] = "application/json"
        if token is not None:
            headers["Authorization"] = "Bearer " + token
        if port in (DIRECT_PORT, MONOLITH_PORT) or port in STANDALONE_PORTS.values():
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
        else:
            connection = http.client.HTTPSConnection("127.0.0.1", port, timeout=timeout, context=self.tls)
        try:
            connection.request(method, "/" + service + path, None if payload is None else json.dumps(payload), headers)
            response = connection.getresponse()
            body = response.read(65537)
            require(len(body) <= 65536, "E2E_RESET_HTTP_SIZE")
            return response.status, body
        except (OSError, http.client.HTTPException):
            raise Refused("E2E_RESET_HTTP_TRANSPORT") from None
        finally:
            connection.close()

    def post(self, path, payload, expected, *, port=DIRECT_PORT):
        status, raw = self.request("POST", path, payload=payload, port=port)
        require(status == expected, "E2E_RESET_HTTP_STATUS_" + path.rsplit("/", 1)[-1].upper())
        value = strict_json(raw)
        require(isinstance(value, dict), "E2E_RESET_HTTP_JSON")
        return value

    def event_token(self, event, field):
        return fixture_event_token(self.campaign.sql, self.replica.writer, self.subject, event, field)

    def make_account(self, phase):
        self.phase = phase
        account = register_password_account(
            self.request, self.campaign.sql, self.replica.writer,
            f"{phase}-{self.campaign.state['run_id']}@example.com", phase)
        self.subject, self.email = account["id"], account["email"]
        password = account["password"]
        access, refresh = self.login(password, "0")
        return password, access, refresh

    def login(self, password, epoch):
        value = self.post("/api/auth/login", {"email": self.email, "password": password}, 200)
        return self.session(value, epoch)

    def session(self, value, epoch):
        access, refresh = value["access_token"], value["refresh_token"]
        try:
            claims = access.split(".")[1]
            decoded = strict_json(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
            require(decoded["sub"] == self.subject and decoded["auth_epoch"] == epoch
                    and decoded["exp"] > time.time() + 60, "E2E_RESET_JWT_FIXTURE")
        except (AttributeError, IndexError, KeyError, TypeError, ValueError):
            raise Refused("E2E_RESET_JWT_FIXTURE") from None
        require(isinstance(refresh, str) and bool(refresh), "E2E_RESET_REFRESH_FIXTURE")
        return access, refresh

    def legacy(self, live):
        header, claims, _ = live.split(".")
        decoded = strict_json(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        require(decoded.pop("auth_epoch", None) == "0", "E2E_RESET_LEGACY_FIXTURE")
        encoded = base64.urlsafe_b64encode(json.dumps(decoded).encode()).rstrip(b"=").decode()
        message = f"{header}.{encoded}"
        return self.sign_fixture_jwt(message, "platform")

    def sign_fixture_jwt(self, message, signer):
        key = self.campaign.root / "private/pki" / (signer + "-signing.pem")
        signature = self.campaign.r.cli("openssl", ["dgst", "-sha256", "-sign", str(key)], stdin=message.encode())
        return message + "." + base64.urlsafe_b64encode(signature).rstrip(b"=").decode()

    def profile(self, token, port=EDGE_PORT):
        status, body = self.request("GET", "/api/me", token=token, port=port)
        if status == 200:
            require(strict_json(body).get("id") == self.subject, "E2E_RESET_WRONG_PRINCIPAL")
        return status

    def epoch(self, database):
        return self.campaign.sql(
            "SELECT auth_epoch FROM public.iam_session_liveness_epochs "
            f"WHERE subject = '{self.subject}';", database)

    def gateway_identity(self):
        pod = self.campaign.pod("ext-authz")
        status, = pod["status"]["containerStatuses"]
        require(status["ready"] is True, "E2E_RESET_GATEWAY_NOT_READY")
        return pod["metadata"]["uid"], status["containerID"], status["restartCount"], pod["metadata"]["name"]

    def totals(self, *, require_proof=False):
        threshold = datetime.now(timezone.utc)
        since = threshold.isoformat().replace("+00:00", "Z")

        def sample():
            require(self.gateway_identity() == self.gateway_id, "E2E_RESET_GATEWAY_REPLACED")
            messages = self.campaign.r.k(["logs", self.gateway_id[-1], "--container=ext-authz",
                                          "--since-time=" + since, "--tail=30"]).decode()
            return fresh_gateway_totals(messages, threshold, require_proof=require_proof)

        return wait_for(sample, "E2E_RESET_GATEWAY_COUNTER_UNAVAILABLE", 35 if require_proof else 20)

    def authority_calls(self):
        require(list(self.campaign.identity()) == self.campaign.state["edge_identity"], "E2E_ENVOY_REPLACED")
        status, raw = self.campaign.http("http://127.0.0.1:19901/stats?format=json&filter="
                                         + quote("^" + re.escape(AUTHORITY_COUNTER) + "$", safe=""))
        require(status == 200, "E2E_RESET_AUTHORITY_COUNTER")
        counters = strict_json(raw)["stats"]
        require(len(counters) == 1, "E2E_RESET_AUTHORITY_COUNTER")
        counter = counters[0]
        require(counter["name"] == AUTHORITY_COUNTER and type(counter["value"]) is int
                and counter["value"] >= 0, "E2E_RESET_AUTHORITY_COUNTER")
        return counter["value"]

    def pre_reset(self, access):
        status = self.profile(access, DIRECT_PORT)
        require(status == 200, f"E2E_RESET_BEFORE_REQUEST_DIRECT_ADMISSION_{status}")
        path = "/api/auth/password/reset-request"
        known = self.post(path, {"email": self.email}, 200)
        unknown = self.post(path, {"email": f"unknown-{self.campaign.state['run_id']}@example.com"}, 200)
        require(known == unknown, "E2E_RESET_REQUEST_ENUMERATED_ACCOUNT")
        proof = self.event_token("password_reset_requested", "reset_token")
        require(self.epoch(self.replica.writer) == "0", "E2E_RESET_REQUEST_REVOKED")
        status = self.profile(access, DIRECT_PORT)
        require(status == 200, f"E2E_RESET_REQUEST_DIRECT_ADMISSION_{status}")
        wait_for(lambda: self.epoch(self.replica.subscriber) == "0", "E2E_RESET_INITIAL_COPY", 8)
        before, calls = self.totals(), self.authority_calls()
        require(self.profile(access) == 200, "E2E_RESET_REQUEST_LOCKED_ACCOUNT")
        replica_only(before, self.totals(), calls, self.authority_calls(), 1, self.phase + "-before-reset")
        return proof

    def confirm(self, proof, access, refresh):
        password = "B9!" + secrets.token_hex(20)
        lower = time.clock_gettime_ns(time.CLOCK_BOOTTIME)
        value = self.post("/api/auth/password/reset-confirm", {"token": proof, "new_password": password}, 200)
        require(value == {"message": "Password has been successfully reset"}, "E2E_RESET_ISSUED_SESSION")
        direct = observe(lambda: self.profile(access, DIRECT_PORT))
        require(direct.status == 401 and direct.completed_ns <= lower + 5 * SECOND, "E2E_RESET_DIRECT_CUTOFF")
        results = []
        while True:
            sample = observe(lambda: self.profile(access))
            results.append(sample)
            if sample.started_ns >= lower + 5 * SECOND:
                break
            time.sleep(0.2)
        denial_ms = cutoff(lower, results)
        require(self.epoch(self.replica.writer) == "1", "E2E_RESET_WRITER_NOT_COMMITTED")
        value = self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        require("access_token" not in value and "refresh_token" not in value, "E2E_RESET_RENEWED_OLD_SESSION")
        fresh, _ = self.login(password, "1")
        require(self.profile(fresh, DIRECT_PORT) == 200, "E2E_RESET_NEW_LOGIN_DIRECT")
        direct_ms = (direct.completed_ns - lower + 999_999) // 1_000_000
        return fresh, denial_ms, results, direct_ms

    def nominal(self):
        password, access, refresh = self.make_account("nominal")
        new_password = "C9!" + secrets.token_hex(20)
        status, _ = self.request("POST", "/api/auth/password/reset-authenticated", token=access,
                                 payload={"current_password": password, "new_password": new_password})
        require(status == 200 and self.epoch(self.replica.writer) == "0",
                "E2E_RESET_SIGNED_IN_CHANGE")
        require(self.profile(access, DIRECT_PORT) == 200, "E2E_RESET_SIGNED_IN_REVOKED_ACCESS")
        self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        access, refresh = self.login(new_password, "0")
        proof = self.pre_reset(access)
        rotated = self.post("/api/token/refresh", {"refresh_token": refresh}, 200)
        access, replacement = self.session(rotated, "0")
        replay = self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        require("access_token" not in replay and "refresh_token" not in replay, "E2E_RESET_REFRESH_REPLAY")
        legacy = self.legacy(access)
        before, calls = self.totals(), self.authority_calls()
        require(self.profile(access) == 200, "E2E_RESET_PRECOMMIT_ROTATION_NOT_LIVE")
        require(self.profile(legacy) == 200 and self.profile(legacy, DIRECT_PORT) == 200,
                "E2E_RESET_LEGACY_EPOCH_ZERO")
        fresh, denial_ms, results, direct_ms = self.confirm(proof, access, replacement)
        require(results[-1].status == 403 and self.epoch(self.replica.subscriber) == "1",
                "E2E_RESET_NOMINAL_REPLICA_VERDICT")
        require(self.profile(fresh) == 200, "E2E_RESET_NEW_LOGIN_DENIED")
        require(self.profile(legacy) == 403 and self.profile(legacy, DIRECT_PORT) == 401,
                "E2E_RESET_LEGACY_ADVANCED_EPOCH")
        replica_only(before, self.totals(), calls, self.authority_calls(), len(results) + 4)
        return {"first_denial_upper_bound_ms": denial_ms, "mesh_observations": len(results) + 4,
                "authority_calls": 0, "post_bound_status": results[-1].status,
                "direct_denial_upper_bound_ms": direct_ms, "prior_rotation_revoked": True,
                "legacy_revoked": True, "signed_in_change_preserved": True}, fresh

    def late_response(self, live):
        pod = self.campaign.pod("late-check")
        name = pod["metadata"]["name"]
        identity = pod["metadata"]["uid"]
        before = self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER]
        sample = observe(lambda: self.profile(live, LATE_PORT))
        elapsed_ms = (sample.completed_ns - sample.started_ns + 999_999) // 1_000_000
        require(sample.status == 503 and 950 <= elapsed_ms <= 2000, "E2E_LATE_CHECK_TIMEOUT")

        def delayed_positive():
            require(self.campaign.pod("late-check")["metadata"]["uid"] == identity,
                    "E2E_LATE_CHECK_REPLACED")
            raw = self.campaign.r.k(["logs", name, "--container=late-check", "--tail=2"])
            return [strict_json(line) for line in raw.splitlines()]

        logs = wait_for(delayed_positive, "E2E_LATE_CHECK_POSITIVE_MISSING", 5)
        require(len(logs) == 1 and set(logs[0]) == {"upstream_status", "delayed_positive_attempt_ms"}
                and logs[0]["upstream_status"] == 200
                and type(logs[0]["delayed_positive_attempt_ms"]) is int
                and logs[0]["delayed_positive_attempt_ms"] >= 1250, "E2E_LATE_CHECK_POSITIVE_INVALID")
        require(self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER] == before, "E2E_LATE_CHECK_FORWARDED")
        require(self.profile(live) == 200, "E2E_LATE_CHECK_LIVE_CONTROL")
        return {"response_ms": elapsed_ms, "late_positive_delay_ms": logs[0]["delayed_positive_attempt_ms"],
                "downstream_calls": 0, "status": sample.status}

    def lock_held(self, table, mode, database):
        return self.campaign.sql(
            "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks "
            f"WHERE relation = 'public.{table}'::regclass "
            "AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) "
            f"AND mode = '{mode}' AND granted);", database) == "t"

    def apply_paused(self):
        return (self.lock_held(SUBSCRIBER_EPOCHS, "ShareLock", self.replica.subscriber)
                and self.campaign.sql("SELECT EXISTS (SELECT 1 FROM public.iam_session_liveness_ready);",
                                      self.replica.subscriber) == "t")

    def apply_waits_for_epoch_write(self):
        return self.campaign.sql(
            "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_locks l JOIN pg_catalog.pg_stat_subscription s USING (pid) "
            f"WHERE s.subname = 'iam_projection' AND l.relation = 'public.{SUBSCRIBER_EPOCHS}'::regclass "
            "AND l.database = (SELECT oid FROM pg_database WHERE datname = current_database()) "
            "AND l.mode = 'RowExclusiveLock' AND NOT l.granted);", self.replica.subscriber) == "t"

    def authority_unavailable(self, live, worker):
        authority_before = self.authority_calls()
        downstream = self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER]
        hold = worker.submit(self.campaign.sql, "BEGIN; SET LOCAL lock_timeout='3s'; "
                             "LOCK TABLE public.users IN ACCESS EXCLUSIVE MODE; "
                             "SELECT pg_sleep(5); ROLLBACK;", self.replica.writer, record_stage=False)
        wait_for(lambda: self.lock_held("users", "AccessExclusiveLock", self.replica.writer),
                 "E2E_RESET_AUTHORITY_OUTAGE_UNPROVEN", 4)
        require(self.apply_paused() and self.profile(live) == 503, "E2E_RESET_AUTHORITY_OUTAGE_STATUS")
        require(self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER] == downstream, "E2E_RESET_AUTHORITY_OUTAGE_FORWARDED")
        require(self.authority_calls() - authority_before == 1, "E2E_RESET_AUTHORITY_OUTAGE_CALL")
        hold.result()

    def reader_unavailable(self, fresh):
        sql, database = self.campaign.sql, self.replica.subscriber
        # The login is cluster-wide, but belongs only to this disposable
        # fixture. Verify the subscriber generation and refuse other users
        # of that login before changing it.
        login = "SELECT rolcanlogin FROM pg_catalog.pg_roles WHERE rolname = 'iam_session_admission';"
        clients = "FROM pg_catalog.pg_stat_activity WHERE usename = 'iam_session_admission'"
        owned_clients = clients + " AND datname = current_database() AND backend_type = 'client backend'"
        require(self.replica.observed_marker(sql) and sql(login, database) == "t"
                and sql(f"SELECT EXISTS (SELECT 1 {owned_clients}) AND NOT EXISTS (SELECT 1 {clients} AND "
                        "(datname IS DISTINCT FROM current_database() OR backend_type <> 'client backend'));",
                        database) == "t", "E2E_RESET_READER_SCOPE")

        def offline():
            return (sql(login, database) == "f"
                    and sql(f"SELECT NOT EXISTS (SELECT 1 {owned_clients});", database) == "t")

        try:
            sql("ALTER ROLE iam_session_admission NOLOGIN;", database)
            sql(f"SELECT pg_catalog.pg_terminate_backend(pid) {owned_clients};", database)
            wait_for(offline, "E2E_RESET_READER_OUTAGE_UNPROVEN", 5)
            require(self.profile(fresh, DIRECT_PORT) == 200, "E2E_RESET_READER_WRITER_UNAVAILABLE")
            before, calls = self.totals(), self.authority_calls()
            downstream = self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER]
            require(self.profile(fresh) == 200 and offline(), "E2E_RESET_READER_OUTAGE_STATUS")
            after = self.totals()
            require(tuple(right - left for left, right in zip(before, after, strict=True)) == (0, 1, 0)
                    and self.authority_calls() - calls == 1
                    and self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER] - downstream == 1,
                    "E2E_RESET_READER_OUTAGE_SOURCE")
        finally:
            sql("ALTER ROLE iam_session_admission LOGIN;", database)
            require(sql(login, database) == "t", "E2E_RESET_READER_RESTORE_LOGIN")

        before, calls = self.totals(require_proof=True), self.authority_calls()
        require(self.profile(fresh) == 200, "E2E_RESET_READER_RESTORED_STATUS")
        replica_only(before, self.totals(), calls, self.authority_calls(), 1, "reader-restored")

    def degraded(self):
        _, access, refresh = self.make_account("degraded")
        proof = self.pre_reset(access)
        before, calls = self.totals(), self.authority_calls()
        downstream = self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER]
        # Lock the relation touched by reset. A checkpoint lock could let reset
        # apply first, depending on publisher commit order. SHARE permits reads.
        with ThreadPoolExecutor(max_workers=2) as worker:
            hold = worker.submit(self.campaign.sql, "BEGIN; SET LOCAL lock_timeout='3s'; "
                                 f"LOCK TABLE public.{SUBSCRIBER_EPOCHS} IN SHARE MODE; "
                                 "SELECT pg_sleep(24); ROLLBACK;", self.replica.subscriber, record_stage=False)
            wait_for(self.apply_paused, "E2E_RESET_APPLY_PAUSE_MISSING", 5)
            fresh, denial_ms, results, direct_ms = self.confirm(proof, access, refresh)
            require(self.epoch(self.replica.subscriber) == "0", "E2E_RESET_STALE_REPLICA_EPOCH")
            require(self.apply_paused() and self.apply_waits_for_epoch_write(),
                    "E2E_RESET_STALE_REPLICA_APPLY")
            status = self.profile(access)
            allowed = sum(item.status == 200 for item in results)
            require(status in (403, 503)
                    and self.campaign.snapshot()[IAM_DOWNSTREAM_COUNTER] - downstream == allowed,
                    "E2E_RESET_DEGRADED_FORWARDED")
            self.authority_unavailable(fresh, worker)
            hold.result()
        after, final_calls = self.totals(), self.authority_calls()
        delta = tuple(right - left for left, right in zip(before, after, strict=True))
        require(min(delta) >= 0 and sum(delta) == len(results) + 2 and delta[1] > 0 and delta[2] > 0,
                "E2E_RESET_DEGRADED_DECISION_SOURCE")
        fallback_calls = final_calls - calls
        require(2 <= fallback_calls <= len(results) + 2, "E2E_RESET_DEGRADED_AUTHORITY_COUNT")
        wait_for(lambda: self.epoch(self.replica.subscriber) == "1", "E2E_RESET_CATCHUP_MISSING", 12)
        before, calls = self.totals(require_proof=True), self.authority_calls()
        require(self.profile(access) == 403 and self.profile(fresh) == 200, "E2E_RESET_CATCHUP_ADMISSION")
        replica_only(before, self.totals(), calls, self.authority_calls(), 2, "degraded-catchup")
        self.reader_unavailable(fresh)
        return {"first_denial_upper_bound_ms": denial_ms, "post_bound_status": results[-1].status,
                "authority_calls": fallback_calls, "catchup": True,
                "direct_denial_upper_bound_ms": direct_ms, "authority_outage_status": 503,
                "reader_outage_fallback": True, "reader_outage_restored": True}

    def ordered_race(self, rotation_first):
        phase = "renew_first" if rotation_first else "reset_first"
        _, old_access, old_refresh = self.make_account(phase)
        self.post("/api/auth/password/reset-request", {"email": self.email}, 200)
        proof = self.event_token("password_reset_requested", "reset_token")
        password = "D9!" + secrets.token_hex(20)
        # The real HTTP writers wait on the same user row. Observe the first
        # waiter before submitting the second, and both before the lock ends.
        label = "k6_" + self.campaign.state["run_id"] + "_" + phase
        query = f"""
            WITH RECURSIVE blocked(pid) AS (
                SELECT pid FROM pg_stat_activity
                WHERE application_name = '{label}' AND wait_event = 'PgSleep'
                UNION
                SELECT a.pid FROM pg_stat_activity a
                JOIN blocked b ON b.pid = ANY(pg_blocking_pids(a.pid))
                WHERE a.datname = current_database() AND a.query LIKE '%FOR UPDATE%'
            )
            SELECT count(*) FROM blocked;
        """

        def wait_count(count):
            return wait_for(lambda: self.campaign.sql(query, self.replica.writer) == str(count),
                            "E2E_RESET_HTTP_WRITER_ORDER_UNPROVEN", 3)

        requests = {
            "reset": ("/api/auth/password/reset-confirm", {"token": proof, "new_password": password}),
            "renew": ("/api/token/refresh", {"refresh_token": old_refresh}),
        }
        order = ("renew", "reset") if rotation_first else ("reset", "renew")
        with ThreadPoolExecutor(max_workers=3) as worker:
            hold = worker.submit(self.campaign.sql, f"SET application_name = '{label}'; "
                                 "BEGIN; SET LOCAL lock_timeout='3s'; "
                                 f"SELECT id FROM public.users WHERE id = '{self.subject}' FOR UPDATE; "
                                 "SELECT pg_sleep(9); ROLLBACK;", self.replica.writer, record_stage=False)
            wait_count(1)
            pending = {}
            for count, name in enumerate(order, start=2):
                route, payload = requests[name]
                pending[name] = worker.submit(self.request, "POST", route, payload=payload, timeout=13)
                wait_count(count)
            hold.result()
            reset_status, reset_body = pending["reset"].result()
            renew_status, renew_body = pending["renew"].result()
        require(reset_status == 200 and strict_json(reset_body) == {"message": "Password has been successfully reset"}
                and self.epoch(self.replica.writer) == "1", "E2E_RESET_HTTP_WRITER_CONFIRM")
        value = strict_json(renew_body)
        if rotation_first:
            require(renew_status == 200, "E2E_RESET_HTTP_WRITER_ROTATION_FIRST")
            old_access, old_refresh = self.session(value, "0")
            self.post("/api/token/refresh", {"refresh_token": old_refresh}, 401)
        else:
            require(renew_status == 401 and "access_token" not in value and "refresh_token" not in value,
                    "E2E_RESET_HTTP_WRITER_RESET_FIRST")
        require(self.profile(old_access, DIRECT_PORT) == 401, "E2E_RESET_HTTP_WRITER_STALE_ACCESS")
        fresh, _ = self.login(password, "1")
        require(self.profile(fresh, DIRECT_PORT) == 200, "E2E_RESET_HTTP_WRITER_FRESH_ACCESS")
        return {"commit_status": reset_status, "renewal_status": renew_status, "writer_order_observed": True}

    def companions(self, snapshot_key, *, nested):
        mode = "monolith" if nested else "standalone"
        _, old, refresh = self.make_account(mode)
        routes = {
            "hive": ("hive", "GET", "/api/organizations", 200),
            "hive_optional": ("hive", "GET", "/api/organizations/search?query=recovery", 200),
            "manifesto": ("manifesto", "POST", "/api/projects", 201),
            "manifesto_optional": ("manifesto", "GET", "/api/projects", 200),
            "telegraph": ("telegraph", "GET", "/api/notifications/unread-count", 200),
        }
        if nested:
            routes["iam"] = ("iam", "GET", "/api/me", 200)
        optional = ("hive_optional", "manifesto_optional")

        def port(service):
            return MONOLITH_PORT if nested else STANDALONE_PORTS[service]

        def status(route, token, phase):
            service, method, path, _ = routes[route]
            payload = {"name": f"k6-{mode}-{phase}-{self.subject}", "owner_type": "personal"} if method == "POST" else None
            return self.request(method, path, payload=payload, port=port(service), service=service, token=token)[0]

        database = self.replica.writer + "_manifesto"
        snapshot, project, component, workload = snapshot_fixture(self.campaign.sql, database, self.subject, snapshot_key)

        def verify_workload(platform):
            def request(token):
                return self.request("GET", snapshot, port=port("manifesto"), service="manifesto", token=token)
            code, body = request(workload)
            require(code == 200, f"E2E_RESET_WORKLOAD_SNAPSHOT:{code}")
            result = strict_json(body)
            require(result.get("project_id") == project and result.get("component_id") == component
                    and result.get("source") == "legacy", "E2E_RESET_WORKLOAD_SNAPSHOT_CONTENT")
            require(request(platform)[0] == 401, "E2E_RESET_WORKLOAD_ACCEPTED_PLATFORM_JWT")

        for route, (_, _, _, expected) in routes.items():
            code = status(route, old, "before")
            require(code == expected, f"E2E_RESET_COMPANION_LIVE:{mode}:{route}:{code}")
        for route in optional:
            require(status(route, None, "before") == 200, f"E2E_RESET_COMPANION_ANONYMOUS:{mode}:{route}")
        verify_workload(old)
        writer_port = MONOLITH_PORT if nested else DIRECT_PORT
        self.post("/api/auth/password/reset-request", {"email": self.email}, 200, port=writer_port)
        proof = self.event_token("password_reset_requested", "reset_token")
        password = "E9!" + secrets.token_hex(20)
        lower = time.clock_gettime_ns(time.CLOCK_BOOTTIME)
        confirmation = self.post("/api/auth/password/reset-confirm", {"token": proof, "new_password": password},
                                 200, port=writer_port)
        require(confirmation == {"message": "Password has been successfully reset"}, "E2E_RESET_MONOLITH_CONFIRM")
        recorded = {}
        with ThreadPoolExecutor(max_workers=len(routes)) as worker:
            checks = {route: worker.submit(observe, lambda route=route: status(route, old, "stale")) for route in routes}
            for route, check in checks.items():
                witness = check.result()
                upper_ms = (witness.completed_ns - lower + 999_999) // 1_000_000
                require(witness.status == 401,
                        f"E2E_RESET_COMPANION_CUTOFF:{mode}:{route}:{witness.status}")
                require(upper_ms <= 5000, f"E2E_RESET_COMPANION_TIMING_INCONCLUSIVE:{mode}:{route}")
                recorded[route] = upper_ms
        for route in optional:
            require(status(route, None, "stale") == 200, f"E2E_RESET_COMPANION_ANONYMOUS_AFTER_RESET:{mode}:{route}")
        self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        fresh, _ = self.login(password, "1")
        # Hold only the authority's users table. Companion data stays
        # reachable; an anonymous optional read must keep working.
        with ThreadPoolExecutor(max_workers=len(routes) + 1) as worker:
            hold = worker.submit(self.campaign.sql, "BEGIN; SET LOCAL lock_timeout='3s'; "
                                 "LOCK TABLE public.users IN ACCESS EXCLUSIVE MODE; "
                                 "SELECT pg_sleep(7); ROLLBACK;", self.replica.writer, record_stage=False)
            def locked():
                return self.lock_held("users", "AccessExclusiveLock", self.replica.writer)

            wait_for(locked, f"E2E_RESET_COMPANION_OUTAGE_UNPROVEN:{mode}", 4)
            # IAM's in-process check may rely on the outer HTTP bound; the
            # separate deployed outage assertion is for the three HTTP readers.
            checks = {route: worker.submit(status, route, fresh, "outage") for route in routes if route != "iam"}
            for route, check in checks.items():
                code = check.result()
                require(code == 503, f"E2E_RESET_COMPANION_OUTAGE:{mode}:{route}:{code}")
            for route in optional:
                require(status(route, None, "outage") == 200, f"E2E_RESET_COMPANION_ANONYMOUS_OUTAGE:{mode}:{route}")
            require(locked(), f"E2E_RESET_COMPANION_OUTAGE_EARLY_RELEASE:{mode}")
            hold.result()
        for route, (_, _, _, expected) in routes.items():
            require(status(route, fresh, "fresh") == expected, f"E2E_RESET_COMPANION_FRESH:{mode}:{route}")
            require(status(route, old, "restored") == 401, f"E2E_RESET_COMPANION_RESTORED_STALE:{mode}:{route}")
        count = self.campaign.sql(
            "SELECT count(*) FROM public.projects "
            f"WHERE owner_id = '{self.subject}' AND name LIKE 'k6-{mode}-%';", database)
        require(count == "2", f"E2E_RESET_COMPANION_MANIFESTO_WRITE_COUNT:{mode}")
        verify_workload(fresh)
        return {"first_denial_upper_bound_ms": recorded, "optional_anonymous": True,
                "authority_outage_status": 503, "protected_writes": 2,
                "workload_snapshot_before_and_after": True, "platform_jwt_rejected_on_workload_path": True}

    def mesh_companions(self):
        _, old, refresh = self.make_account("mesh")
        reads = {
            "hive": ("hive", "/api/organizations"),
            "hive_optional": ("hive", "/api/organizations/search?query=recovery"),
            "manifesto_optional": ("manifesto", "/api/projects"),
            "telegraph": ("telegraph", "/api/notifications/unread-count"),
        }
        optional = ("hive_optional", "manifesto_optional")

        def read(route, token):
            service, path = reads[route]
            return self.request("GET", path, port=EDGE_PORT, service=service, token=token)[0]

        def write(token, phase):
            payload = {"name": f"k6-mesh-{phase}-{self.subject}", "owner_type": "personal"}
            return self.request("POST", "/api/projects", port=EDGE_PORT, service="manifesto",
                                token=token, payload=payload)[0]

        before_anonymous = self.campaign.snapshot()
        for route in optional:
            require(read(route, None) == 200, f"E2E_RESET_MESH_ANONYMOUS:{route}")
        initial = self.campaign.snapshot()
        check_counter = "cluster.ext_authz.upstream_rq_total"
        require(initial[check_counter] == before_anonymous[check_counter], "E2E_RESET_MESH_ANONYMOUS_CHECK")
        for route in optional:
            require(read(route, "") == 403, f"E2E_RESET_MESH_MALFORMED:{route}")
        malformed = self.campaign.snapshot()
        require(malformed[check_counter] - initial[check_counter] == len(optional), "E2E_RESET_MESH_MALFORMED_CHECK")
        for service in ("hive", "manifesto", "telegraph"):
            counter = f"cluster.{service}.upstream_rq_total"
            require(malformed.get(counter, 0) == initial.get(counter, 0), "E2E_RESET_MESH_MALFORMED_FORWARDED")

        wait_for(lambda: self.epoch(self.replica.subscriber) == "0", "E2E_RESET_MESH_INITIAL_COPY", 8)
        counts, calls = self.totals(require_proof=True), self.authority_calls()
        for route in reads:
            require(read(route, old) == 200, f"E2E_RESET_MESH_LIVE:{route}")
        require(write(old, "before") == 201, "E2E_RESET_MESH_MANIFESTO_WRITE")
        replica_only(counts, self.totals(), calls, self.authority_calls(), len(reads) + 1, "companion-before")

        self.post("/api/auth/password/reset-request", {"email": self.email}, 200)
        proof = self.event_token("password_reset_requested", "reset_token")
        password = "F9!" + secrets.token_hex(20)
        counts, calls = self.totals(require_proof=True), self.authority_calls()
        downstream = self.campaign.snapshot()
        lower = time.clock_gettime_ns(time.CLOCK_BOOTTIME)
        confirmation = self.post("/api/auth/password/reset-confirm", {"token": proof, "new_password": password}, 200)
        require(confirmation == {"message": "Password has been successfully reset"}, "E2E_RESET_MESH_CONFIRM")

        def sample(route):
            results = []
            while True:
                item = observe(lambda: read(route, old))
                results.append(item)
                if item.started_ns >= lower + 5 * SECOND:
                    return results
                time.sleep(0.2)

        with ThreadPoolExecutor(max_workers=len(reads)) as worker:
            pending = {route: worker.submit(sample, route) for route in reads}
            observed = {route: result.result() for route, result in pending.items()}
        recorded = {route: cutoff(lower, items) for route, items in observed.items()}
        require(write(old, "stale") == 403, "E2E_RESET_MESH_STALE_WRITE")
        total = sum(len(items) for items in observed.values()) + 1
        replica_only(counts, self.totals(), calls, self.authority_calls(), total, "companion-after")
        after = self.campaign.snapshot()
        for service in ("hive", "manifesto", "telegraph"):
            counter = f"cluster.{service}.upstream_rq_total"
            allowed = sum(item.status == 200 for route, items in observed.items() if reads[route][0] == service
                          for item in items)
            require(after[counter] - downstream[counter] == allowed, f"E2E_RESET_MESH_FORWARDED:{service}")

        for route in optional:
            require(read(route, None) == 200, f"E2E_RESET_MESH_ANONYMOUS_AFTER:{route}")
        self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        fresh, _ = self.login(password, "1")
        counts, calls = self.totals(require_proof=True), self.authority_calls()
        for route in reads:
            require(read(route, fresh) == 200, f"E2E_RESET_MESH_FRESH:{route}")
        require(write(fresh, "fresh") == 201, "E2E_RESET_MESH_FRESH_WRITE")
        replica_only(counts, self.totals(), calls, self.authority_calls(), len(reads) + 1, "companion-fresh")
        database = self.replica.writer + "_manifesto"
        writes = self.campaign.sql("SELECT count(*) FROM public.projects "
                                   f"WHERE owner_id = '{self.subject}' AND name LIKE 'k6-mesh-%';", database)
        require(writes == "2", "E2E_RESET_MESH_WRITE_COUNT")
        return {"first_denial_upper_bound_ms": recorded, "replica_observations": total,
                "authority_calls": 0, "optional_anonymous": True, "protected_writes": 2}

    def issuer_isolation(self):
        _, old, refresh = self.make_account("issuer")
        subject, email = self.subject, self.email
        _, another, _ = self.make_account("other")
        self.subject, self.email = subject, email

        org_id = str(uuid.UUID(self.campaign.state["run_id"]))
        path = f"/internal/organizations/{org_id}/signer/configure"
        public_key = (self.campaign.root / "private/pki/organization-signing.pub").read_text(encoding="ascii")
        status, body = self.request("POST", path, headers={"x-iam-internal-token": self.replica.liveness_token},
                                    payload={"provider_type": "pem_file", "provider_key_ref": f"{org_id}/recovery.pem",
                                             "public_key": public_key, "org_slug": ORGANIZATION_SLUG})
        require(status == 200, f"E2E_RESET_ORG_SIGNER_CONFIGURE:{status}")
        signer = strict_json(body)
        expected_issuer = f"https://127.0.0.1:18443/iam/orgs/{ORGANIZATION_SLUG}"
        require(signer.get("status") == "active" and signer.get("issuer") == expected_issuer
                and isinstance(signer.get("kid"), str), "E2E_RESET_ORG_SIGNER")
        status, body = self.request("GET", "/.well-known/jwks.json")
        require(status == 200 and any(
            key.get("kid") == signer["kid"] and key.get("iss") == expected_issuer
            and key.get("organization_id") == org_id and key.get("trust_scope") == "organization"
            for key in strict_json(body).get("keys", [])
        ), "E2E_RESET_ORG_JWKS")

        def segment(value):
            return base64.urlsafe_b64encode(json.dumps(value).encode()).rstrip(b"=").decode()

        jwt_header = segment({"alg": "RS256", "typ": "aiforall-access+jwt", "kid": signer["kid"]})
        now = int(time.time())
        claims = {"iss": expected_issuer, "sub": subject, "org": org_id, "aud": "aiforall",
                  "iat": now, "exp": now + 300, "jti": str(uuid.uuid4())}
        org = self.sign_fixture_jwt(jwt_header + "." + segment(claims), "organization")
        alias = self.sign_fixture_jwt(jwt_header + "." + segment(claims | {
            "iss": f"https://other.example/iam/orgs/{ORGANIZATION_SLUG}"
        }), "organization")

        def hive(token):
            return self.request("GET", "/api/organizations", port=EDGE_PORT, service="hive", token=token)[0]

        wait_for(lambda: hive(org) == 200, "E2E_RESET_ORG_MESH_KEY_UNAVAILABLE", 12)
        require(hive(alias) == 403 and hive(old) == 200 and hive(another) == 200, "E2E_RESET_ISSUER_PRE_RESET")
        require(self.profile(org, DIRECT_PORT) == 403, "E2E_RESET_ISSUER_PLATFORM_ACCOUNT_ACCESS")
        self.post("/api/auth/password/reset-request", {"email": self.email}, 200)
        proof = self.event_token("password_reset_requested", "reset_token")
        require(self.post("/api/auth/password/reset-confirm", {
            "token": proof, "new_password": "G9!" + secrets.token_hex(20)
        }, 200) == {"message": "Password has been successfully reset"}, "E2E_RESET_ISSUER_CONFIRM")
        wait_for(lambda: self.epoch(self.replica.subscriber) == "1", "E2E_RESET_ISSUER_REPLICA", 8)
        before, calls = self.totals(require_proof=True), self.authority_calls()
        require(hive(old) == 403 and hive(another) == 200, "E2E_RESET_ISSUER_PLATFORM_CONTROL")
        require(hive(org) == 200 and hive(alias) == 403, "E2E_RESET_ISSUER_POST_RESET")
        replica_only(before, self.totals(), calls, self.authority_calls(), 2, "issuer-isolation")
        self.post("/api/token/refresh", {"refresh_token": refresh}, 401)
        return {"same_subject": True, "registered_organization_admitted": True, "issuer_alias_status": 403,
                "platform_account_guard_status": 403, "other_platform_account_admitted": True, "authority_calls": 0}
