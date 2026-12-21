"""Bounded scenario registration and closed campaign evidence receiver."""
import hashlib
import json
from pathlib import Path
import re


class EvidenceError(ValueError):
    """Public bounded failure category; never retain raw child output."""


SUMMARY_FIELDS = frozenset((
    "version", "run_id", "phase", "cases", "expected", "started", "completed",
    "iterations", "requests", "checks",
))
SUMMARY_LIMIT = 65536
IDENTIFIER = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
WORK_CONNECT_CASE = "work-connect-browser"
PASSWORD_BINDING_CORRELATION = dict(protected=1, failures=0, active=0)
WORK_CONNECT_CORRELATION = dict(outstanding=0, reservations=2)
CUSTODY_CASE = "auth-organization-custody"
CUSTODY_CORRELATION = dict(policies=3, versions=3, fresh_keys=3, nonces=3, rewrapped=3,
                           confirmed=3, unsettled=0, prepared=0, discarded=1,
                           lost_copies=1, moved_copies=2, lost_records=1, moved_records=1,
                           snapshots=3, retained=2, restores=4, refusals=2, refused_checks=1, reference_only=1,
                           material_kinds=8, material_rows=11, material_keys=11, material_copies=10,
                           platform_material_scopes=2, shared_material_copies=9, redacted_services=2, physical_restore=1)
LDAP_CASE = "auth-work-ldap"
AD_CASE = "auth-work-ad-contract"
AD_CORRELATION = dict(links=1, oidc_links=1, total_links=2, tested_authorities=3,
                      kerberos_callbacks=4, kerberos_tickets=1, samba_exports=2, samba_user_binds=6,
                      credentials=0, users_delta=0, open_sessions=0, factors=1,
                      managed_sources=1, confirmed_targets=1, sealed_publications=2, withdrawals=1,
                      recoveries=0, admin_permits=0, scim_changes=0, outstanding=0)
LDAP_CORRELATION = dict(links=1, nova_links=1, saml_links=1, oidc_links=1, archive_links=1, total_links=5, credentials=0,
                        managed_sources=3, confirmed_targets=2, sealed_publications=2, withdrawals=3,
                        recoveries=1, admin_permits=1, scim_changes=15,
                        federated_tests=2, interrupted_saml=2,
                         tests=3, failed_tests=1, nova_tests=1, factors=1, users_delta=1,
                        grants_delta=0, open_sessions=0, outstanding=0)


def strict_json(raw):
    if not isinstance(raw, bytes) or len(raw) > SUMMARY_LIMIT:
        raise EvidenceError("SUMMARY_SIZE")

    def pairs(items):
        result = {}
        for name, value in items:
            if name in result:
                raise EvidenceError("SUMMARY_DUPLICATE")
            result[name] = value
        return result

    def constant(_):
        raise EvidenceError("SUMMARY_NONFINITE")

    try:
        return json.loads(raw.decode("utf-8"), object_pairs_hook=pairs,
                          parse_constant=constant)
    except (ValueError, UnicodeError, RecursionError):
        raise EvidenceError("SUMMARY_JSON") from None


def integer(value):
    return type(value) is int and value >= 0


def load_catalog(path):
    """Return ordered records; never execute discovery code or follow symlinks."""
    path = Path(path)
    try:
        if path.is_symlink() or any(parent.is_symlink() for parent in path.parents):
            raise EvidenceError("CATALOG_PATH")
        with path.open("rb") as stream:
            document = strict_json(stream.read(SUMMARY_LIMIT + 1))
        if (not isinstance(document, dict) or document.keys() != {"version", "cases"}
                or type(document["version"]) is not int or document["version"] != 1
                or not isinstance(document["cases"], list) or not 1 <= len(document["cases"]) <= 128):
            raise EvidenceError("CATALOG_SCHEMA")
        result = {}
        special = {"auth-envoy-san-" + phase: "san" for phase in ("good", "bad", "restored")}
        special["auth-oauth-browser"] = "oauth"
        special[WORK_CONNECT_CASE] = "work-connect"
        special[LDAP_CASE] = "work-ldap"
        special[AD_CASE] = "work-ad-contract"
        for record in document["cases"]:
            if (not isinstance(record, dict) or record.keys() != {
                    "id", "script", "phase", "lifecycle", "timeout_seconds", "requests", "checks"}):
                raise EvidenceError("CATALOG_CASE")
            case = record["id"]
            if (not isinstance(case, str) or len(case) > 64 or not IDENTIFIER.fullmatch(case)
                    or case in result):
                raise EvidenceError("CATALOG_ID")
            lifecycle = special.get(case, "standard")
            if (record["lifecycle"] != lifecycle
                    or record["phase"] != ("Chromium" if lifecycle in ("oauth", "work-connect", "work-ldap", "work-ad-contract") else "HTTP")
                    or not integer(record["timeout_seconds"]) or not 1 <= record["timeout_seconds"] <= 600
                    or not integer(record["requests"]) or record["requests"] > 65535):
                raise EvidenceError("CATALOG_EXECUTION")
            checks = record["checks"]
            limit = 256 if case == LDAP_CASE else 128
            if (not isinstance(checks, dict) or not 1 <= len(checks) <= limit
                    or any(not isinstance(name, str) or len(name) > 64 or not IDENTIFIER.fullmatch(name)
                           or kind not in ("functional", "cleanup") for name, kind in checks.items())):
                raise EvidenceError("CATALOG_CHECKS")
            script = record["script"]
            if (not isinstance(script, str) or len(script) > 200
                    or not re.fullmatch(r"(?:[a-z0-9][a-z0-9-]*/)*[a-z0-9][a-z0-9-]*\.js", script)):
                raise EvidenceError("CATALOG_SCRIPT")
            if ((lifecycle == "san" and script != "auth/envoy-san.js")
                    or (lifecycle == "oauth" and script != "auth/oauth-browser.js")
                    or (lifecycle == "work-connect" and script != "pilots/work-connect.js")
                    or (lifecycle in ("work-ldap", "work-ad-contract") and script != "auth/work-ldap.js")):
                raise EvidenceError("CATALOG_SPECIAL_SCRIPT")
            target = path.parent / script
            if (not target.is_file() or target.is_symlink()
                    or any(parent.is_symlink() for parent in target.parents)
                    or not target.resolve().is_relative_to(path.parent.resolve())):
                raise EvidenceError("CATALOG_SCRIPT")
            result[case] = record
        ids = list(result)
        san = list(special)[:3]
        if (not all(case in result for case in special)
                or ids[ids.index(san[0]):ids.index(san[0]) + 3] != san):
            raise EvidenceError("CATALOG_SPECIAL_LIFECYCLE")
        return result
    except (OSError, ValueError, TypeError, RecursionError):
        raise EvidenceError("CATALOG_INVALID") from None


CATALOG_PATH = Path(__file__).resolve().parents[1] / "scenarios/catalog.json"
CATALOG = load_catalog(CATALOG_PATH)
CATALOG_SHA256 = hashlib.sha256(CATALOG_PATH.read_bytes()).hexdigest()
CASES = {case: (record["phase"], frozenset(record["checks"]), record["requests"])
         for case, record in CATALOG.items()}
OAUTH_CHECKS = CASES["auth-oauth-browser"][1]
LINK_EMAIL_CASE = "auth-provider-link-email"
LINK_EMAIL_BASELINE = dict(owners=3, primary_preserved=3, password_owners=3,
                           attested_secondary=0, unproved_secondary=0, new_method=0,
                           saved_emails=3, refreshes=0, active_sessions=0, closed_sessions=0, extra_rows=0)
LINK_EMAIL_STATE = LINK_EMAIL_BASELINE | dict(attested_secondary=1, unproved_secondary=2,
                                             new_method=3, saved_emails=6, closed_sessions=4)
# Stale sign-in, renewal, refused start, account read and logout add six IAM
# calls and five browser checks, but no provider authorization or new owner.
LINK_EMAIL_CORRELATION = dict(iam_delta=43, browser_check_delta=50, provider_delta=3, pkce_delta=3,
                              users_delta=0, outbox_delta=0, **LINK_EMAIL_STATE)


def selection_receipt(run_id, harness_sha, target_sha):
    if (not isinstance(run_id, str) or not re.fullmatch(r"[a-f0-9]{32}", run_id)
            or any(not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{40}", value)
                   for value in (harness_sha, target_sha))):
        raise EvidenceError("SELECTION_IDENTITY")
    return dict(run_id=run_id, catalog_sha256=CATALOG_SHA256, cases=list(CATALOG),
                harness_sha=harness_sha, target_sha=target_sha)


def summary_document(value, run_id, case):
    if not isinstance(value, dict) or value.keys() != SUMMARY_FIELDS:
        raise EvidenceError("SUMMARY_SCHEMA")
    if (type(value["version"]) is not int or value["version"] != 1
            or value["run_id"] != run_id or value["phase"] != CASES[case][0]
            or value["cases"] != [case]):
        raise EvidenceError("SUMMARY_IDENTITY")
    return value


def inspect_failed_summary(value, run_id, case):
    """Validate partial counts for diagnostics, never for campaign admission."""
    if not isinstance(run_id, str) or not re.fullmatch(r"[a-f0-9]{32}", run_id) or case not in CASES:
        raise EvidenceError("SUMMARY_IDENTITY")
    value = summary_document(value, run_id, case)

    def count(number):
        return integer(number) and number <= 65535

    if type(value["expected"]) is not int or value["expected"] != 1 or any(
            value[key] is not None and not count(value[key])
            for key in ("started", "completed", "iterations", "requests")):
        raise EvidenceError("SUMMARY_CARDINALITY")
    if not isinstance(value["checks"], dict) or not value["checks"].keys() <= CASES[case][1]:
        raise EvidenceError("SUMMARY_CHECKS")
    for result in value["checks"].values():
        if (not isinstance(result, dict) or result.keys() != {"passes", "fails"}
                or not all(count(number) for number in result.values())):
            raise EvidenceError("SUMMARY_CHECK_FAILED")
    return value


def accept_summary(raw, run_id, case, exit_code):
    if not isinstance(run_id, str) or not re.fullmatch(r"[a-f0-9]{32}", run_id):
        raise EvidenceError("RUN_ID")
    if case not in CASES or type(exit_code) is not int or exit_code != 0:
        raise EvidenceError("CHILD_FAILED")
    value = summary_document(strict_json(raw), run_id, case)
    _, checks, requests = CASES[case]
    for field in ("expected", "started", "completed", "iterations", "requests"):
        if not integer(value[field]) or value[field] != (requests if field == "requests" else 1):
            raise EvidenceError("SUMMARY_CARDINALITY")
    if not isinstance(value["checks"], dict) or value["checks"].keys() != checks:
        raise EvidenceError("SUMMARY_CHECKS")
    for result in value["checks"].values():
        if (not isinstance(result, dict) or result.keys() != {"passes", "fails"}
                or not integer(result["passes"]) or not integer(result["fails"])
                or result != {"passes": 1, "fails": 0}):
            raise EvidenceError("SUMMARY_CHECK_FAILED")
    return value


def delta(before, after, name):
    if name not in before or name not in after:
        raise EvidenceError("COUNTER_MISSING")
    if not integer(before[name]) or not integer(after[name]) or after[name] < before[name]:
        raise EvidenceError("COUNTER_RESET")
    return after[name] - before[name]


def upstream_5xx_delta(before, after, cluster):
    name = f"cluster.{cluster}.upstream_rq_5xx"
    # Envoy allocates this response-class counter on the first 5xx. Once
    # observed, it must remain present in the same Envoy incarnation.
    if name not in before:
        return delta({name: 0}, {name: after.get(name, 0)}, name)
    return delta(before, after, name)


def accept_san(good, bad, restored, incarnations):
    if (len(incarnations) != 3 or not incarnations[0]
            or len(set(incarnations)) != 1):
        raise EvidenceError("ENVOY_INCARNATION_CHANGED")
    for end in (bad, restored):
        if (delta(good, end, "cluster.iam.ssl.fail_verify_san") != 1
                or delta(good, end, "cluster.iam.ssl.fail_verify_error") != 0):
            raise EvidenceError("SAN_CAUSALITY")
    if delta(bad, restored, "cluster.iam.ssl.handshake") < 1:
        raise EvidenceError("SAN_RESTORATION")


OAUTH_CORRELATION = dict(iam_delta=23, browser_check_delta=13, provider_delta=3,
                         pkce_delta=3, users_delta=1, outbox_delta=0)
BROWSER_RECOVERY_CORRELATION = dict(stalled_apply=True, writer_unavailable_refused=True,
                                    caught_up=True, iam_requests=11)
BROWSER_LOGOUT_CORRELATION = dict(hive=1, manifesto=1, telegraph=1)


def accept_oauth(before, after, provider_before, provider_after, db_before, db_after, run_id):
    if (delta(before, after, "cluster.iam.upstream_rq_total") != OAUTH_CORRELATION["iam_delta"]
            or delta(before, after, "cluster.browser_check.upstream_rq_total") != OAUTH_CORRELATION["browser_check_delta"]
            or delta(before, after, "cluster.ext_authz.upstream_rq_total") != 0
            or upstream_5xx_delta(before, after, "browser_check") != 0
            or upstream_5xx_delta(before, after, "iam") != 0):
        raise EvidenceError("OAUTH_EDGE_CARDINALITY")
    for cluster in ("iam", "browser_check", "ext_authz"):
        for counter in ("upstream_cx_connect_fail", "upstream_cx_connect_timeout",
                        "ssl.fail_verify_san", "ssl.fail_verify_error"):
            if delta(before, after, f"cluster.{cluster}.{counter}") != 0:
                raise EvidenceError("OAUTH_TRANSPORT")
    for observation in (provider_before, provider_after):
        if observation.get("run_id") != run_id or observation.get("fixture_profile") != "hosted-link-email":
            raise EvidenceError("PROVIDER_RUN_ID")
    for name in ("authorize", "token", "profile", "pkce_validated"):
        if delta(provider_before, provider_after, name) != OAUTH_CORRELATION["provider_delta"]:
            raise EvidenceError("PROVIDER_CARDINALITY")
    if delta(db_before, db_after, "users") != 1 or delta(db_before, db_after, "outbox") != 0:
        raise EvidenceError("DATABASE_EFFECTS")
    expected = {"matching_accounts": 1, "terminated_sessions": 3}
    if any(db_before.get(name) != 0 or db_after.get(name) != count for name, count in expected.items()):
        raise EvidenceError("OAUTH_BROWSER_STATE")
    return OAUTH_CORRELATION.copy()


def accept_link_email(before, after, provider_before, provider_after, db_before, db_after, run_id):
    if (delta(before, after, "cluster.iam.upstream_rq_total") != LINK_EMAIL_CORRELATION["iam_delta"]
            or delta(before, after, "cluster.browser_check.upstream_rq_total") != LINK_EMAIL_CORRELATION["browser_check_delta"]
            or delta(before, after, "cluster.ext_authz.upstream_rq_total") != 0
            or upstream_5xx_delta(before, after, "browser_check") != 0
            or upstream_5xx_delta(before, after, "iam") != 0):
        raise EvidenceError("LINK_EMAIL_EDGE_CARDINALITY")
    for cluster in ("iam", "browser_check", "ext_authz"):
        for counter in ("upstream_cx_connect_fail", "upstream_cx_connect_timeout",
                        "ssl.fail_verify_san", "ssl.fail_verify_error"):
            if delta(before, after, f"cluster.{cluster}.{counter}") != 0:
                raise EvidenceError("LINK_EMAIL_TRANSPORT")
    for provider in (provider_before, provider_after):
        if (not isinstance(provider, dict) or provider.get("run_id") != run_id
                or provider.get("fixture_profile") != "hosted-link-email"):
            raise EvidenceError("LINK_EMAIL_PROVIDER_IDENTITY")
    for name in ("authorize", "token", "profile", "pkce_validated"):
        if delta(provider_before, provider_after, name) != LINK_EMAIL_CORRELATION["provider_delta"]:
            raise EvidenceError("LINK_EMAIL_PROVIDER_CARDINALITY")
    expected_fields = LINK_EMAIL_STATE.keys() | {"users", "outbox"}
    if any(not isinstance(view, dict) or view.keys() != expected_fields
           or not all(integer(count) for count in view.values())
           for view in (db_before, db_after)):
        raise EvidenceError("LINK_EMAIL_DATABASE_OBSERVATION")
    if (any(db_before[name] != LINK_EMAIL_BASELINE[name] or db_after[name] != count
            for name, count in LINK_EMAIL_STATE.items())
            or delta(db_before, db_after, "users") != LINK_EMAIL_CORRELATION["users_delta"]
            or delta(db_before, db_after, "outbox") != LINK_EMAIL_CORRELATION["outbox_delta"]):
        raise EvidenceError("LINK_EMAIL_DATABASE_EFFECTS")
    return LINK_EMAIL_CORRELATION.copy()


def accept_campaign(results, run_id):
    """Each phase supplies its own raw summary and actual native exit status."""
    if not isinstance(results, dict) or list(results) != list(CASES):
        raise EvidenceError("CAMPAIGN_PHASES")
    summaries = {}
    for case, result in results.items():
        if not isinstance(result, tuple) or len(result) != 2:
            raise EvidenceError("CAMPAIGN_NATIVE_RESULT")
        raw, exit_code = result
        summaries[case] = accept_summary(raw, run_id, case, exit_code)
    return summaries
