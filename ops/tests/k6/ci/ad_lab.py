"""Own the isolated AD protocol fixture, its sealed projections and its writer observations."""
from hashlib import sha256
import json
from pathlib import Path
import re
import secrets
import uuid

from ad_peer import PHASES as STEPS
from binaries import require, strict_json
from directory_lab import DirectoryLab, _uuid
from runtime import NS, write_json
from work_connect_bridge import create_enterprise
from work_connect_peers import AD_PEER, _DirectoryEndpoint, _deploy, _leaf, operator_phases

PHASES = STEPS[1:]


def material():
    ids = {key: str(uuid.uuid4()) for key in ("person", "reader", "replacement", "primary", "team")}
    credentials = {key: secrets.token_urlsafe(32) for key in ("password", "reader_password", "export_password")}
    return {**ids, **credentials, "seals": [str(uuid.uuid4()), str(uuid.uuid4())]}


def deploy_peer(campaign, seed):
    name = campaign.state["name"] + "-" + AD_PEER
    require(campaign.state.get("shard") == "enterprise-ad" and re.fullmatch(r"k6-[a-f0-9]{32}-ad-contract", name),
            "E2E_AD_DISPOSABLE_SHARD")
    host = f"{name}.{NS}.svc.cluster.local"
    crt, key = _leaf(campaign, AD_PEER, f"DNS:{host},DNS:{name}")
    files = {"ad_peer.py": Path(__file__).with_name("ad_peer.py").read_bytes(),
             "seed.json": json.dumps(seed), "tls.crt": crt, "tls.key": key}
    _deploy(campaign, AD_PEER, 1000, 6360, files, {key: "/fixture/" + key for key in files},
            ["/run/ad"], {}, {"tcpSocket": {"port": 6360}})
    return {"ldap_endpoint": f"ldaps://{host}:6360",
            "ldap_ca": (campaign.root / "private/pki/ca.crt").read_text(encoding="ascii")}


def manifest(binding, seed, position):
    """Sealed by the parent, from the intended population, independent of LDAP responses."""
    if binding["kind"] != "Ad" or position not in (1, 2):
        raise ValueError("Invalid AD export")
    scope = binding["scope"]
    prefix = b"".join(uuid.UUID(_uuid(scope[name])).bytes for name in ("organization", "population", "source"))

    def key(name):
        return prefix + b"\x02" + uuid.UUID(_uuid(seed[name])).bytes

    def count(n):
        return n.to_bytes(8, "big")

    def label(text):
        return count(len(text)) + text

    digest = sha256(b"work-connect/provisioning/v1\x05" + prefix + b"\x02" + bytes(binding["fingerprint"]))
    digest.update(count(binding["epoch"]) + count(binding["config"]) + count(position))
    digest.update(count(1) + key("person") + (label(b"Alex") + b"\x02" if position == 1 else label(b"Sam") + b"\x01"))
    groups = sorted(((key("primary"), b"Primary"), (key("team"), b"Research")))
    digest.update(count(2) + b"".join(identity + label(name) for identity, name in groups))
    edges = [identity + key("person") for identity, name in groups if position == 1 or name == b"Primary"]
    digest.update(count(len(edges)) + b"".join(edges))
    return dict(binding=binding, export_id=_uuid(seed["seals"][position - 1]),
                position=position, projection=list(digest.digest()))


def exports(campaign, binding, seed):
    host = f"{campaign.state['name']}-{AD_PEER}.{NS}.svc.cluster.local"
    return [dict(endpoint=f"ldaps://{host}:6360", password=seed["export_password"],
                 manifest=manifest(binding, seed, n)) for n in (1, 2)]


def verify_peer(events):
    """Require both the provider evidence and the second lookup by the original reader."""
    required = {"short", "upn", "rechecked-initial", "rechecked-renamed", "rechecked-restored",
                "absent-disabled", "absent-moved", "who-mutable", "who-mismatch", "guid-changed",
                "rechecked-recreated", "outage", "interrupted", "complete-1", "complete-2", "invalid-bind"}
    require(required <= set(events) and "unexpected-operation" not in events
            and events.count("guid-changed") == 1, "E2E_AD_WIRE")
    require(all(events.count(name) == 1 for name in ("interrupted", "complete-1", "complete-2"))
            and events.index("complete-1") < events.index("interrupted") < events.index("complete-2"),
            "E2E_AD_RESTART")


def observe(campaign, lab, employee, administrator, slot, users):
    db = campaign.state["values"]["database"]
    subject = _uuid(employee["id"])
    operator = _uuid(administrator["id"])
    primary = _uuid(slot["connection"])
    other = _uuid(slot["second"]["connection"])
    oidc = _uuid(slot["oidc"]["connection"])
    result = strict_json(campaign.sql(f"""SELECT json_build_object(
        'links', count(*) FILTER (WHERE user_id='{subject}' AND provider='orion'
                                 AND work_connection_id='{primary}'),
        'oidc_links', count(*) FILTER (WHERE user_id='{subject}' AND provider='vega'
                                      AND work_connection_id='{oidc}'),
        'tested_authorities', (SELECT count(DISTINCT h.connection_id) FROM iam_work_connection_test_results r
                               JOIN iam_work_connection_history h USING(test_id)
                               WHERE r.passed AND h.connection_id IN ('{primary}','{other}','{oidc}')),
        'credentials', count(*) FILTER (WHERE access_token IS NOT NULL OR refresh_token IS NOT NULL),
        'total_links', count(*),
        'users_delta', (SELECT count(*) FROM users) - {users},
        'open_sessions', (SELECT count(*) FROM iam_browser_states WHERE kind='session' AND NOT terminated
                          AND user_id IN ('{subject}','{operator}')),
        'factors', (SELECT count(*) FROM totp_credentials WHERE user_id='{subject}' AND last_used_step IS NOT NULL)
        ) FROM provider_tokens WHERE provider IN ('orion','nova','vega','lyra','altair')""", db))
    result.update(lab.effects())
    result["outstanding"] = int(campaign.sql("SELECT count(*) FROM work_connect_proofs WHERE payload IS NOT NULL",
                                           db + "_orion"))
    return result


def run(campaign, accounts, case, expected):
    """Use a separate disposable deployment; no external DC, tenant or workstation is contacted."""
    state = campaign.state
    require(state.get("shard") == "enterprise-ad" and re.fullmatch(r"[a-f0-9]{32}", state["run_id"])
            and state["values"]["database"] == "k6_" + state["run_id"], "E2E_AD_SCOPE")
    campaign.seed_work_organizations_fixture(accounts)
    campaign.seed_work_directory_fixture()
    organization, other, archive = campaign.work_tenants
    seed = material()
    slot = create_enterprise(campaign, campaign.work_directory[0], organization, archive,
                             *campaign.enterprise_config, ad_seed=seed)
    lab = DirectoryLab(campaign, campaign.work_tenants, slot, ad_seed=seed)
    peer = _DirectoryEndpoint(campaign, AD_PEER)
    employee = accounts["owner-attested"]
    administrator = accounts["auth-browser-logout"]
    users = int(campaign.sql("SELECT count(*) FROM users", state["values"]["database"]))
    scope = lab.bindings[0]["scope"]

    def advance(phase):
        require(phase in PHASES, "E2E_AD_PHASE")
        # A run-owned file is the only control channel. The server never accepts mutations.
        peer._exec("/bin/sh", "-ec", 'printf "%s" "$1" > /run/ad/next && mv /run/ad/next /run/ad/phase',
                   "advance", phase)
        if phase == "interrupted":
            lab.replace_export(lab._files("directory", next_export=True))
        elif phase == "resumed":
            marker = _uuid(seed["seals"][1])
            interrupted = campaign.sql(
                "SELECT count(*) FROM work_connect_openldap_runs "
                f"WHERE organization_id='{_uuid(organization)}' AND run='{marker}' AND attempt IS NULL "
                "AND lease_until IS NULL AND outcome::jsonb->>'Incomplete'='Interrupted'",
                lab.db, record_stage=False)
            require(interrupted == "1", "E2E_AD_INTERRUPTION")

    path = campaign.root / "private/work-ad-fixture.json"
    require(not path.exists() and not path.is_symlink(), "E2E_AD_REPLAY")
    with operator_phases(PHASES, advance, "E2E_AD_PHASES") as phases:
        write_json(path, dict(run_id=state["run_id"], owner=employee, administrator=administrator,
                              organization=organization, other=other, directory_password=seed["password"],
                              directory_phases=phases, source=dict(binding_id=scope["population"], profile_id=scope["source"]),
                              **{k: slot[k] for k in ("registration", "connection", "issuer", "second", "oidc")}))
        campaign.scenario(case)
    verify_peer(peer._exec("cat", "/run/ad/events").decode("ascii").splitlines())
    result = observe(campaign, lab, employee, administrator, slot, users)
    require(result == expected and all(type(value) is int for value in result.values()), "E2E_AD_EFFECTS")
    return result
