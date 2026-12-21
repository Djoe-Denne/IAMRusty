"""A disposable, non-root Samba AD domain. Only the fixture operator changes the DIT."""
import json
import logging
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import time
import uuid

from ad_peer import check

FILES = Path("/fixture")
STATE = Path("/run/ad")
DC = STATE / "domain"
CONFIG = DC / "etc/smb.conf"
BASE = "DC=example,DC=org"
PEOPLE = "OU=People," + BASE
MOVED = "OU=Moved," + PEOPLE
OUTSIDE = "OU=Outside," + BASE
EXPORT_READER = "CN=export-reader,CN=Users," + BASE
SPN = "HTTP/work-dex.aiforall-local-full.svc.cluster.local"
PHASES = ("initial", "unticketed", "renamed", "disabled", "mutable", "mismatch", "rechecked",
          "moved", "outage", "restored", "sealed", "interrupted", "resumed", "recreated", "closed")


def domain_password():
    """Keep 32 random bytes and meet the test domain's complexity policy on every draw."""
    for _ in range(16):
        value = secrets.token_urlsafe(32)
        if any(c.isdigit() for c in value) and any(c.islower() for c in value) and any(c.isupper() for c in value):
            return value
    raise RuntimeError("Domain password generation failed")


def account(db, name):
    row, = db.search(BASE, expression=f"(sAMAccountName={name})",
                     attrs=["objectGUID", "objectSid", "cn", "userAccountControl", "primaryGroupID"])
    return row


def identity(row):
    return str(uuid.UUID(bytes_le=bytes(row["objectGUID"][0])))


def replace(db, dn, name, value):
    db.modify_ldif(f"dn: {dn}\nchangetype: modify\nreplace: {name}\n{name}: {value}\n")


def seed_directory(db, seed):
    for ou in (PEOPLE, MOVED, OUTSIDE):
        db.create_ou(ou)
    db.newuser("login-reader", domain_password())
    db.newuser("export-reader", seed["export_password"])
    db.newuser("alex", seed["password"], givenname="Alex", userou="OU=People")
    db.newuser("http-test", domain_password())
    replace(db, account(db, "http-test").dn, "servicePrincipalName", SPN)
    for group in ("Primary", "Research"):
        db.newgroup(group, groupou="OU=People")
        db.add_remove_group_members(group, ["alex"])
    rid = int.from_bytes(bytes(account(db, "Primary")["objectSid"][0])[-4:], "little")
    replace(db, account(db, "alex").dn, "primaryGroupID", rid)
    reader = identity(account(db, "login-reader"))
    db.setpassword("(sAMAccountName=login-reader)", seed["reader_password"])
    check(identity(account(db, "login-reader")) == reader)
    ids = dict(reader=reader, person=identity(account(db, "alex")),
               primary=identity(account(db, "Primary")), team=identity(account(db, "Research")))
    check(len(set(ids.values())) == 4)
    (STATE / "ids.json").write_text(json.dumps(ids), encoding="ascii")


def provision_domain():
    import samba
    from samba.auth import system_session
    from samba.net import Net
    from samba.provision import provision

    check(os.geteuid() != 0 and samba.version.startswith("4.19.5"))
    DC.mkdir(mode=0o700)
    result = provision(logging.getLogger("lab"), system_session(), targetdir=str(DC),
                       realm="EXAMPLE.ORG", domain="EXAMPLE", hostname="dc", hostip="127.0.0.1",
                       serverrole="active directory domain controller", dns_backend="NONE",
                       adminpass=domain_password(), skip_sysvolacl=True)
    seed_directory(result.samdb, json.loads((FILES / "seed.json").read_bytes()))
    samba.enable_net_export_keytab()
    Net(None, result.lp).export_keytab(keytab=str(STATE / "http.keytab"), principal=SPN + "@EXAMPLE.ORG")
    # No shares, RPC, DNS, NetBIOS or replication. Only the TLS pass-through
    # listener can reach LDAP. The KDC is forwarded to the owned browser.
    (STATE / "tls.key").write_bytes((FILES / "tls.key").read_bytes())
    with CONFIG.open("a", encoding="ascii") as output:
        output.write(f"""
[global]
server services = ldap, kdc
interfaces = lo
bind interfaces only = yes
pid directory = {DC}
ncalrpc dir = {DC}/ncalrpc
winbindd socket directory = {DC}/winbindd
log file = {DC}/log
log level = 0
tls enabled = yes
tls keyfile = {STATE}/tls.key
tls certfile = {FILES}/tls.crt
tls cafile = {FILES}/ca.crt
ldap server require strong auth = yes
""")


def controller():
    from samba.auth import system_session
    from samba.param import LoadParm
    from samba.samdb import SamDB
    parameters = LoadParm()
    parameters.load(str(CONFIG))
    return SamDB(url=str(DC / "private/sam.ldb"), session_info=system_session(), lp=parameters)


def revision(db):
    """Include the scope marker, both groups, all people and their containers."""
    return sorted((identity(row), int(row["uSNChanged"][0]))
                  for row in db.search(PEOPLE, expression="(objectClass=*)", attrs=["objectGUID", "uSNChanged"]))


def seal(db, marker):
    replace(db, PEOPLE, "description", str(uuid.UUID(marker)))
    (STATE / "cut").write_text(json.dumps(revision(db)), encoding="ascii")


def unchanged(db):
    check(json.dumps(revision(db)) == (STATE / "cut").read_text(encoding="ascii"))


def change(db, phase, seed):
    if phase == "renamed":
        old = account(db, "alex").dn
        replace(db, old, "userPrincipalName", "sam@example.org")
        replace(db, old, "sAMAccountName", "sam")
        db.rename(old, "CN=Alex," + MOVED)
    elif phase == "disabled":
        db.disable_account("(sAMAccountName=sam)")
    elif phase == "moved":
        db.enable_account("(sAMAccountName=sam)")
        db.rename(account(db, "sam").dn, "CN=Alex," + OUTSIDE)
    elif phase == "restored":
        db.rename(account(db, "sam").dn, "CN=Alex," + MOVED)
    elif phase == "sealed":
        seal(db, seed["seals"][0])
    elif phase == "interrupted":
        unchanged(db)
        db.add_remove_group_members("Research", ["sam"], add_members_operation=False)
        db.disable_account("(sAMAccountName=sam)")
        db.rename(account(db, "sam").dn, "CN=Sam," + MOVED)
        seal(db, seed["seals"][1])
    elif phase == "resumed":
        unchanged(db)
    elif phase == "recreated":
        unchanged(db)
        db.deleteuser("sam")
        db.newuser("sam", seed["password"], givenname="Sam", userou="OU=Moved,OU=People")
    if phase not in ("unticketed", "closed"):
        row = account(db, "sam")
        check((identity(row) != seed["person"]) == (phase == "recreated"))
        check(bool(int(row["userAccountControl"][0]) & 2) ==
              (phase in ("disabled", "mutable", "mismatch", "rechecked", "interrupted", "resumed")))


def events():
    """Return only closed observations. Raw audit data stays on the private volume."""
    log = STATE / "audit"
    check(0 < log.stat().st_size <= 4 * 1024**2)
    for line in log.read_text(encoding="utf-8").splitlines():
        if not line.lstrip().startswith("{"):
            continue
        item = json.loads(line)
        kind = item["type"]
        record = item[kind]
        if kind == "dsdbChange":
            # Local bookkeeping (e.g. last logon) has no remote endpoint.
            check(not record["remoteAddress"])
        elif kind == "Authentication" and record["status"] == "NT_STATUS_OK":
            if record["serviceDescription"] == "LDAP":
                check(record["authDescription"] == "simple bind/TLS")
                yield {"login-reader": "reader", "export-reader": "export",
                       "alex": "original", "sam": "renamed"}[record["becameAccount"]]
            elif record["serviceDescription"] == "Kerberos KDC" and record["becameAccount"] == "alex":
                yield "tgt"
        elif kind == "KDC Authorization" and record["status"] == "NT_STATUS_OK":
            if record["serviceDescription"] == SPN + "@EXAMPLE.ORG":
                yield "http-ticket"
        elif kind == "Authentication" and record["serviceDescription"] == "LDAP":
            check(record["status"] == "NT_STATUS_WRONG_PASSWORD")
            yield "invalid"


def advance(phase):
    current = (STATE / "phase").read_text(encoding="ascii")
    check(phase == PHASES[PHASES.index(current) + 1])
    seed = json.loads((FILES / "seed.json").read_bytes()) | json.loads((STATE / "ids.json").read_bytes())
    change(controller(), phase, seed)
    facts = list(events())
    check(len(facts) <= 128)
    (STATE / "next").write_text(phase, encoding="ascii")
    (STATE / "next").replace(STATE / "phase")
    print(json.dumps(facts))


def serve():
    from samba_faults import listen
    provision_domain()
    (STATE / "phase").write_text("initial", encoding="ascii")
    with (STATE / "audit").open("xb") as audit, subprocess.Popen(
            ["samba", "-s", str(CONFIG), "-i", "-M", "single", "--debug-stdout",
             "-d", "0 auth_json_audit:4 dsdb_json_audit:5"],
            stdin=subprocess.PIPE, stdout=audit, stderr=subprocess.STDOUT) as dc:
        try:
            for _ in range(100):
                check(dc.poll() is None)
                try:
                    with socket.create_connection(("127.0.0.1", 636), timeout=0.2):
                        break
                except OSError:
                    time.sleep(0.1)
            else:
                raise TimeoutError()
            listen(FILES, STATE, dc)
        finally:
            if dc.poll() is None:
                dc.terminate()


if __name__ == "__main__":
    os.umask(0o077)
    try:
        if sys.argv[1:] == ["serve"]:
            serve()
        else:
            check(len(sys.argv) == 2 and sys.argv[1] in PHASES[1:])
            advance(sys.argv[1])
    except Exception:
        sys.exit("Samba fixture operation failed")
