"""Correlate the run-owned Samba DC, Kerberos provider, sealed exports and writers."""
from hashlib import sha256
import json
from pathlib import Path
import re
import uuid

import campaign_browser
import samba_lab
from samba_dc import EXPORT_READER, PEOPLE, PHASES as STEPS, domain_password
from binaries import require, strict_json
from directory_lab import DirectoryLab, _uuid
from runtime import NS, write_json
from work_connect_bridge import create_enterprise
from work_connect_peers import AD_PEER, _DirectoryEndpoint, _deploy, _leaf, operator_phases

PHASES = STEPS[1:-1]


def material():
    credentials = {key: domain_password() for key in ("password", "reader_password", "export_password")}
    return {**credentials, "replacement": str(uuid.uuid4()), "seals": [str(uuid.uuid4()), str(uuid.uuid4())]}


def deploy_peer(campaign, seed):
    name = campaign.state["name"] + "-" + AD_PEER
    require(campaign.state.get("shard") == "enterprise-ad" and re.fullmatch(r"k6-[a-f0-9]{32}-ad-contract", name),
            "E2E_AD_DISPOSABLE_SHARD")
    host = f"{name}.{NS}.svc.cluster.local"
    crt, key = _leaf(campaign, AD_PEER, f"DNS:{host},DNS:{name}")
    ca = (campaign.root / "private/pki/ca.crt").read_text(encoding="ascii")
    scripts = {file: Path(__file__).with_name(file).read_bytes()
               for file in ("ad_peer.py", "samba_dc.py", "samba_faults.py")}
    files = {**scripts, "seed.json": json.dumps(seed), "tls.crt": crt, "tls.key": key, "ca.crt": ca}
    _deploy(campaign, AD_PEER, 1000, 6360, files, {key: "/fixture/" + key for key in files},
            ["/run/ad", "/tmp"], {}, {"exec": {"command": ["test", "-f", "/run/ad/ready"]}})
    peer = _DirectoryEndpoint(campaign, AD_PEER)
    identities = strict_json(peer._exec("cat", "/run/ad/ids.json"))
    require(identities.keys() == {"reader", "person", "team", "primary"}
            and len({_uuid(value) for value in identities.values()} | {_uuid(seed["replacement"])}) == 5,
            "E2E_AD_IDENTITIES")
    seed.update(identities)
    seed["peer_uid"] = peer.uid
    seed["http_key"] = peer._exec("cat", "/run/ad/http.keytab")
    campaign.forward(AD_PEER, samba_lab.KDC_FORWARD, 88)
    return {"ldap_endpoint": f"ldaps://{host}:6360", "ldap_ca": ca}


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
    return [dict(endpoint=f"ldaps://{host}:6360", password=seed["export_password"], suffix=PEOPLE, reader_dn=EXPORT_READER,
                 manifest=manifest(binding, seed, n)) for n in (1, 2)]


def verify_peer(phases, faults, before, after):
    """Each phase closes the preceding observation window. Require both independent peers."""
    require(list(phases) == list(STEPS[1:]), "E2E_AD_ORDER")
    first = phases["unticketed"]
    kerberos = [item for item in first if item in ("tgt", "http-ticket")]
    require(kerberos == ["tgt", "http-ticket"], "E2E_AD_KDC")
    require(before == [401, 303] * 4 and after[:len(before)] == before
            and len(after) > len(before) and set(after[len(before):]) == {401}, "E2E_AD_NEGOTIATE")
    require(faults == ["who-mutable", "who-mismatch", "guid-changed", "outage", "interrupted"],
            "E2E_AD_FAULTS")
    expected = {phase: [] for phase in STEPS[1:]}
    # Test, refused first use and confirmed linking, followed by one wrong password.
    expected["unticketed"] = ["reader", "original", "reader"] * 3 + ["reader", "invalid"]
    for window in ("disabled", "sealed", "closed"):
        expected[window] = ["reader", "renamed", "reader"]
    for window in ("mutable", "outage"):
        expected[window] = ["reader"]
    for window in ("interrupted", "recreated"):
        expected[window] = ["export"]
    actual = phases | {"unticketed": [item for item in first if item not in ("tgt", "http-ticket")]}
    require(actual == expected, "E2E_AD_WIRE")
    return dict(kerberos_callbacks=before.count(303), kerberos_tickets=kerberos.count("http-ticket"),
                samba_exports=sum(events.count("export") for events in actual.values()),
                samba_user_binds=sum(events.count("original") + events.count("renamed") for events in actual.values()))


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
    samba_lab.build(campaign)
    campaign.seed_work_organizations_fixture(accounts)
    campaign.seed_work_directory_fixture()
    organization, other, archive = campaign.work_tenants
    seed = material()
    slot = create_enterprise(campaign, campaign.work_directory[0], organization, archive,
                             *campaign.enterprise_config, ad_seed=seed)
    lab = DirectoryLab(campaign, campaign.work_tenants, slot, ad_seed=seed)
    peer = _DirectoryEndpoint(campaign, AD_PEER)
    require(peer.uid == seed["peer_uid"], "E2E_AD_PEER_ID")
    provider = campaign.pod("dex")["metadata"]["uid"]
    employee = accounts["owner-attested"]
    administrator = accounts["auth-browser-logout"]
    users = int(campaign.sql("SELECT count(*) FROM users", state["values"]["database"]))
    scope = lab.bindings[0]["scope"]
    observations = {}
    audit = []
    callbacks = []

    def advance(phase):
        require(phase in STEPS[1:] and phase not in observations, "E2E_AD_PHASE")
        observed = strict_json(peer._exec("python3", "-B", "/fixture/samba_dc.py", phase))
        require(isinstance(observed, list) and observed[:len(audit)] == audit, "E2E_AD_AUDIT")
        observations[phase] = observed[len(audit):]
        audit[:] = observed
        if phase == "unticketed":
            callbacks.extend(samba_lab.callback_status(campaign, provider))
            campaign_browser.end_domain_sign_in(campaign.r)
        elif phase == "interrupted":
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
        try:
            campaign.scenario(case)
        except Exception:
            process = state["process_evidence"].get(case)
            if process is not None:
                try:
                    process["provider_readiness"] = samba_lab.readiness_status(campaign, provider)
                    campaign.publish("processes.json", state["process_evidence"])
                except Exception:
                    process["provider_readiness"] = None
            raise
    advance("closed")
    faults = peer._exec("cat", "/run/ad/faults").decode("ascii").splitlines()
    facts = verify_peer(observations, faults, callbacks, samba_lab.callback_status(campaign, provider))
    result = observe(campaign, lab, employee, administrator, slot, users)
    result.update(facts)
    require(result == expected and all(type(value) is int for value in result.values()), "E2E_AD_EFFECTS")
    return result
