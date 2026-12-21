"""Disposable LDAPS protocol peer for the AD profile. Only accepts campaign-generated identities.

The bridge and the snapshot reader connect over real TLS. The peer has no
access to their sessions, writer databases, expected projection or results.
Only fixed operator phases change the synthetic directory. No LDAP writes.
"""
import io
import json
from pathlib import Path
import secrets
import socketserver
import ssl
import sys
import uuid


ROOT = Path("/fixture")
STATE = Path("/run/ad")
SUFFIX = b"dc=example,dc=org"
PEOPLE = b"ou=people," + SUFFIX
READER = b"cn=reader," + SUFFIX
WHO = b"1.3.6.1.4.1.4203.1.11.3"
PAGED = b"1.2.840.113556.1.4.319"
OK = b"\x0a\x01\x00\x04\x00\x04\x00"
INVALID = b"\x0a\x01\x31\x04\x00\x04\x00"
PHASES = ("initial", "renamed", "disabled", "mutable", "mismatch", "rechecked", "recreated", "moved",
          "outage", "restored", "interrupted", "resumed")
SAMBA_CONTROLS = ("samba-valid", "samba-domain", "samba-account", "samba-oid", "samba-unnamed")


class Rejected(ValueError):
    """A closed failure. Never include a request or credential in an error."""


def check(condition):
    if not condition:
        raise Rejected()


def field(tag, data):
    n = len(data)
    size = bytes([n]) if n < 128 else bytes([0x81, n]) if n <= 255 else b"\x82" + n.to_bytes(2, "big")
    return bytes([tag]) + size + data


def take(stream, n):
    data = stream.read(n)
    if len(data) != n:
        raise EOFError()
    return data


def decode(stream, expected=None):
    tag, size = take(stream, 2)
    check(expected is None or tag == expected)
    if size >= 128:
        check(size in (129, 130))
        size = int.from_bytes(take(stream, size - 128), "big")
    check(size <= 8192)
    return tag, take(stream, size)


def request(stream):
    _, raw = decode(stream, 0x30)
    message = io.BytesIO(raw)
    _, number = decode(message, 2)
    check(1 <= len(number) <= 4 and 0 < int.from_bytes(number, "big", signed=True) < 128)
    tag, body = decode(message)
    controls = message.read()
    if controls:
        check(tag == 0x63 and controls.startswith(b"\xa0") and PAGED in controls)
    return number, tag, body, bool(controls)


def bind_request(name, secret):
    return b"\x02\x01\x03" + field(4, name.encode()) + field(0x80, secret.encode())


def matches(body, name, secret):
    return secrets.compare_digest(body, bind_request(name, secret))


def entry(dn, attrs):
    encoded = b"".join(field(0x30, field(4, key) + field(0x31, field(4, val))) for key, val in attrs)
    return 0x64, field(4, dn) + field(0x30, encoded)


def sid(rid):
    return b"\x01\x05\x00\x00\x00\x00\x00\x05" + b"".join(
        n.to_bytes(4, "little") for n in (21, 1, 2, 3, rid))


def identifiers(guid, rid):
    return [(b"objectGUID", uuid.UUID(guid).bytes_le), (b"objectSid", sid(rid))]


def login_name(body):
    check(body.startswith(field(4, PEOPLE)) and b"objectGUID" in body and b"objectSid" in body)
    check(b"objectCategory" in body and b"sAMAccountType" in body and b"servicePrincipalName" in body)
    check(body.count(b"1.2.840.113556.1.4.803") == 2)
    for login in (b"alex", b"alex@example.org", b"sam", b"sam@example.org"):
        if all(field(0xa3, field(4, attribute) + field(4, login)) in body
               for attribute in (b"userPrincipalName", b"sAMAccountName")):
            return login
    raise Rejected()


class Login:
    def __init__(self, seed, phase):
        self.seed = seed
        self.phase = phase
        self.step = 0
        self.guid = None
        self.search = None
        self.events = []

    def principal(self, name):
        short = b"alex" if self.phase == "initial" else b"sam"
        if self.phase in ("disabled", "moved") or name not in (short, short + b"@example.org"):
            return None
        return self.seed["replacement" if self.phase == "recreated" else "person"]

    def who(self):
        if self.phase == "mutable":
            return b"u:EXAMPLE\\sam"
        rid = 1025 if self.phase in ("mismatch", "recreated") else 1024
        return f"u:S-1-5-21-1-2-3-{rid}".encode()

    def answer(self, tag, body):
        self.step += 1
        check(self.step <= 6 and tag == (0x60, 0x63, 0x60, 0x77, 0x60, 0x63)[self.step - 1])
        if tag == 0x60:
            user = self.step == 3
            guid = self.guid if user else self.seed["reader"]
            check(guid is not None)
            valid = matches(body, "{" + guid + "}", self.seed["password" if user else "reader_password"])
            if not valid:
                self.step = 6
                self.events.append("invalid-bind")
            return [(0x61, OK if valid else INVALID)]
        if tag == 0x77:
            check(body == field(0x80, WHO))
            self.events.append("who-" + self.phase)
            name = field(0x8a, WHO) if self.phase == "echo" else b""
            return [(0x78, OK + name + field(0x8b, self.who()))]
        login = login_name(body)
        if self.step == 6:
            check(body == self.search)
            self.events.append("rechecked-" + self.phase)
        self.search = body
        self.guid = self.principal(login)
        if self.phase == "rechecked" and self.step == 6:
            # Only the second reader lookup differs. The successful user
            # bind and Who Am I both identified the original principal.
            self.guid = self.seed["replacement"]
            self.events.append("guid-changed")
        if self.guid is None:
            self.events.append("absent-" + self.phase)
            self.step = 6
            return [(0x65, OK)]
        self.events.append("upn" if b"@" in login else "short")
        dn = b"cn=" + login.split(b"@")[0] + b"," + PEOPLE
        return [entry(dn, identifiers(self.guid, 1025 if self.phase == "recreated" else 1024)), (0x65, OK)]


class Export:
    def __init__(self, seed, phase):
        self.seed = seed
        self.phase = phase
        self.step = 0
        self.events = []

    def answer(self, tag, body):
        self.step += 1
        if self.step == 1:
            check(tag == 0x60 and matches(body, READER.decode(), self.seed["export_password"]))
            return [(0x61, OK)]
        check(tag == 0x63 and body.startswith(field(4, SUFFIX)))
        revised = self.phase in ("interrupted", "resumed")
        if self.step in (2, 5):
            check(b"description" in body)
            marker = self.seed["seals"][int(revised)].encode()
            if self.step == 5:
                self.events.append("complete-" + str(int(revised) + 1))
            return [entry(SUFFIX, [(b"description", marker)]), (0x65, OK)]
        name = b"Sam" if revised else b"Alex"
        dn = b"cn=" + name + b"," + PEOPLE
        if self.step == 3:
            check(b"primaryGroupID" in body and b"userAccountControl" in body and b"objectCategory" in body)
            attrs = identifiers(self.seed["person"], 1024) + [
                (b"userAccountControl", b"514" if revised else b"512"), (b"primaryGroupID", b"513"), (b"cn", name)]
            return [entry(dn, attrs), (0x65, OK)]
        check(self.step == 4 and b"member;range=0-*" in body and b"group" in body)
        if self.phase == "interrupted":
            self.events.append("interrupted")
            raise EOFError()
        primary = identifiers(self.seed["primary"], 513) + [(b"cn", b"Primary")]
        team = identifiers(self.seed["team"], 514) + [(b"cn", b"Research")]
        if not revised:
            team.append((b"member;range=0-*", dn))
        return [entry(b"cn=Primary," + SUFFIX, primary), entry(b"cn=Research," + SUFFIX, team), (0x65, OK)]


def response(number, tag, body, paged):
    payload = field(2, number) + field(tag, body)
    if paged and tag == 0x65:
        control = field(4, PAGED) + field(4, field(0x30, b"\x02\x01\x00\x04\x00"))
        payload += field(0xa0, field(0x30, control))
    return field(0x30, payload)


def samba_login(stream, write, seed, phase):
    """Keep the other proofs valid when varying one piece of identity evidence."""
    check(phase in (*SAMBA_CONTROLS, "mutable", "mismatch", "rechecked"))
    query = None
    for step, expected in enumerate((0x60, 0x63, 0x60, 0x77, 0x63, 0x60, 0x63)):
        number, tag, body, paged = request(stream)
        check(tag == expected and not paged)
        if tag == 0x60:
            who, secret = ("person", "password") if step == 2 else ("reader", "reader_password")
            check(matches(body, "<GUID=" + seed[who] + ">", seed[secret]))
            write(response(number, 0x61, OK, False))
        elif tag == 0x77:
            check(body == field(0x80, WHO))
            authz = {"samba-domain": b"u:OTHER\\sam", "samba-account": b"u:EXAMPLE\\alex"}.get(
                phase, b"u:EXAMPLE\\sam")
            oid = WHO + b"0" if phase == "samba-oid" else WHO
            name = b"" if phase == "samba-unnamed" else field(0x8a, oid)
            write(response(number, 0x78, OK + name + field(0x8b, authz), False))
        elif step == 4:
            check(body.startswith(field(4, b"")) and b"tokenGroups" in body)
            if phase != "mutable":
                # The expected SID in a later position must never identify the user.
                values = field(4, sid(1024))
                if phase == "mismatch":
                    values = field(4, sid(1025)) + values
                attr = field(0x30, field(4, b"tokenGroups") + field(0x31, values))
                write(response(number, 0x64, field(4, b"") + field(0x30, attr), False))
            write(response(number, 0x65, OK, False))
            if phase in ("mutable", "mismatch"):
                check(not stream.read(1))
                return "who-" + phase
        else:
            check(login_name(body) == b"sam" and b"sAMAccountName" in body)
            check(query is None or query == body)
            query = body
            guid = seed["replacement" if step == 6 and phase == "rechecked" else "person"]
            attrs = identifiers(guid, 1024) + [(b"sAMAccountName", b"sam")]
            write(response(number, *entry(b"CN=Alex,OU=Moved," + PEOPLE, attrs), False))
            write(response(number, 0x65, OK, False))
    check(not stream.read(1))
    return "guid-changed" if phase == "rechecked" else phase


def serve(stream, write, seed, phase, audit):
    if phase in SAMBA_CONTROLS:
        audit([samba_login(stream, write, seed, phase)])
        return
    number, tag, body, paged = request(stream)
    check(tag == 0x60 and not paged)
    export = matches(body, READER.decode(), seed["export_password"])
    session = Export(seed, phase) if export else Login(seed, phase)
    try:
        if phase == "outage":
            session.events.append("outage")
            return
        while True:
            check(paged == (export and session.step in (2, 3)))
            for kind, data in session.answer(tag, body):
                write(response(number, kind, data, paged))
            if session.step == (5 if export else 6):
                # The async LDAP client drives its socket and final search in
                # parallel. A server EOF can win before SearchResultDone has
                # been consumed. The caller owns normal connection shutdown.
                if not export:
                    check(not stream.read(1))
                return
            number, tag, body, paged = request(stream)
    finally:
        audit(session.events)


def main(loopback):
    root = Path.cwd() if loopback else ROOT
    state = root if loopback else STATE
    seed = json.loads((root / "seed.json").read_bytes())
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(root / "tls.crt", root / "tls.key")

    def audit(events):
        with (state / "events").open("a", encoding="ascii") as output:
            for event in events:
                output.write(event + "\n")

    class Handler(socketserver.BaseRequestHandler):
        def handle(self):
            self.request.settimeout(8)
            phase = (state / "phase").read_text(encoding="ascii").strip()
            try:
                check(phase in PHASES or (loopback and phase in (*SAMBA_CONTROLS, "echo")))
                with context.wrap_socket(self.request, server_side=True) as conn, conn.makefile("rb") as stream:
                    serve(stream, conn.sendall, seed, phase, audit)
            except Rejected:
                audit(["unexpected-operation"])
            except (EOFError, OSError):
                pass

    address = ("127.0.0.1", 0) if loopback else ("0.0.0.0", 6360)
    with socketserver.TCPServer(address, Handler) as server:
        (state / "phase").write_text("initial", encoding="ascii")
        if loopback:
            print(server.server_address[1], flush=True)
        server.serve_forever()


if __name__ == "__main__":
    check(sys.argv[1:] in ([], ["--loopback"]))
    main(sys.argv[1:] == ["--loopback"])
