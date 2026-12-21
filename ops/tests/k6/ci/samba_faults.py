"""Pass real LDAPS through unchanged except for four explicit negative controls."""
import json
import selectors
import socket
import socketserver
import ssl

from ad_peer import (OK, WHO, Rejected, check, entry, field, identifiers, login_name,
                     matches, request, response, sid)
from samba_dc import EXPORT_READER, PEOPLE

FAULTS = ("mutable", "mismatch", "rechecked", "interrupted")


def forward(client):
    """Keep the original TLS stream between WorkConnect and Samba."""
    with socket.create_connection(("127.0.0.1", 636), timeout=3) as dc, selectors.DefaultSelector() as selector:
        selector.register(client, selectors.EVENT_READ, dc)
        selector.register(dc, selectors.EVENT_READ, client)
        while ready := selector.select(timeout=10):
            for key, _ in ready:
                data = key.fileobj.recv(16384)
                if not data:
                    return
                key.data.sendall(data)


def interrupt(stream, write, seed):
    """End the connection after the people page, before any groups are returned."""
    base = PEOPLE.encode()
    for step, expected in enumerate((0x60, 0x63, 0x63, 0x63)):
        number, tag, body, paged = request(stream)
        check(tag == expected and paged == (step >= 2))
        if step == 0:
            check(matches(body, EXPORT_READER, seed["export_password"]))
            write(response(number, 0x61, OK, False))
            continue
        check(body.startswith(field(4, base)))
        if step == 1:
            check(b"description" in body)
            data = entry(base, [(b"description", seed["seals"][1].encode())])
        elif step == 2:
            check(b"primaryGroupID" in body and b"userAccountControl" in body)
            data = entry(b"CN=Sam,OU=Moved," + base, identifiers(seed["person"], 1024) + [
                (b"userAccountControl", b"514"), (b"primaryGroupID", b"513"), (b"cn", b"Sam")])
        else:
            check(b"member;range=0-*" in body)
            return "interrupted"
        write(response(number, *data, False))
        write(response(number, 0x65, OK, paged))


def deny(stream, write, seed, phase):
    """The same name may hide missing, mismatched or changed immutable identity."""
    for step, expected in enumerate((0x60, 0x63, 0x60, 0x77, 0x63, 0x60, 0x63)):
        number, tag, body, paged = request(stream)
        check(tag == expected and not paged)
        if tag == 0x60:
            who, secret = ("person", "password") if step == 2 else ("reader", "reader_password")
            check(matches(body, "<GUID=" + seed[who] + ">", seed[secret]))
            write(response(number, 0x61, OK, False))
        elif tag == 0x77:
            check(body == field(0x80, WHO))
            write(response(number, 0x78, OK + field(0x8a, WHO) + field(0x8b, b"u:EXAMPLE\\sam"), False))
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
            if phase != "rechecked":
                check(not stream.read(1))
                return "who-" + phase
        else:
            check(login_name(body) == b"sam" and b"sAMAccountName" in body)
            guid = seed["replacement" if step == 6 else "person"]
            attrs = identifiers(guid, 1024) + [(b"sAMAccountName", b"sam")]
            write(response(number, *entry(b"CN=Alex,OU=Moved," + PEOPLE.encode(), attrs), False))
            write(response(number, 0x65, OK, False))
    check(not stream.read(1))
    return "guid-changed"


def listen(files, state, dc):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(files / "tls.crt", state / "tls.key")
    seed = json.loads((files / "seed.json").read_bytes()) | json.loads((state / "ids.json").read_bytes())

    def record(event):
        with (state / "faults").open("a", encoding="ascii") as output:
            output.write(event + "\n")

    class Handler(socketserver.BaseRequestHandler):
        def handle(self):
            phase = (state / "phase").read_text(encoding="ascii")
            self.request.settimeout(8)
            try:
                if phase == "outage":
                    record("outage")
                elif phase in FAULTS:
                    with context.wrap_socket(self.request, server_side=True) as tls, tls.makefile("rb") as stream:
                        record(interrupt(stream, tls.sendall, seed) if phase == "interrupted"
                               else deny(stream, tls.sendall, seed, phase))
                else:
                    forward(self.request)
            except (Rejected, EOFError):
                record("unexpected-operation")
            except OSError:
                if phase in FAULTS:
                    record("unexpected-operation")

    with socketserver.TCPServer(("0.0.0.0", 6360), Handler) as server:
        server.timeout = 1
        (state / "ready").touch()
        while dc.poll() is None:
            server.handle_request()
    raise RuntimeError("Domain controller exited")
