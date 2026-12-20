"""Verify exact negotiated TLS 1.3 groups on disposable loopback listeners only."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import ctypes
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from measure import ROOT, percentiles

sys.path.insert(0, str(ROOT / "ops/tests"))
from custody.openbao import certificate, FixtureError, require, temporary_authority

BASELINE = "X25519MLKEM768"
MAXIMUM = "SecP384r1MLKEM1024"
TLS = ("-tls1_3", "-ciphersuites", "TLS_AES_256_GCM_SHA384", "-no_ticket")


@contextmanager
def listener(openssl, directory, group):
    """Wait for OpenSSL's bind receipt; never accept an external host or port."""
    args = [openssl, "s_server", "-accept", "127.0.0.1:0", "-cert", "server.crt", "-key", "server.key",
            *TLS, "-groups", group, "-www"]
    with ThreadPoolExecutor(max_workers=1) as reader, subprocess.Popen(
            args, cwd=directory, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL) as child:
        try:
            for _ in range(5):
                line = reader.submit(child.stdout.readline, 512).result(timeout=8)
                require(line, "TLS server exited before bind")
                match = re.fullmatch(rb"ACCEPT (?:127\.0\.0\.1:)?(\d{1,5})", line.strip())
                if match:
                    port = int(match[1])
                    require(1024 <= port <= 65535, "invalid listener port")
                    yield port
                    return
            raise FixtureError("missing listener address")
        finally:
            if child.poll() is None:
                child.terminate()
            child.wait(timeout=10)


def cpu_after_exit(child):
    if os.name != "nt":
        return None
    stamps = [ctypes.c_ulonglong() for _ in range(4)]
    ok = ctypes.WinDLL("kernel32", use_last_error=True).GetProcessTimes(
        ctypes.c_void_p(int(child._handle)), *(ctypes.byref(stamp) for stamp in stamps))
    require(ok, "client CPU counter unavailable")
    return (stamps[2].value + stamps[3].value) * 100


def connect(openssl, root, port, group, health):
    require(group in (BASELINE, MAXIMUM), "unknown policy")
    path = "/v1/sys/health" if health else "/"
    request = f"GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".encode("ascii")
    args = [openssl, "s_client", "-connect", f"127.0.0.1:{port}", "-verify_ip", "127.0.0.1",
            "-verify_return_error", "-CAfile", "ca.crt", "-no-CApath", "-no-CAstore", "-nocommands",
            "-ign_eof", *TLS, "-groups", group]
    start = time.perf_counter_ns()
    with subprocess.Popen(args, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as child:
        try:
            response, diagnostics = child.communicate(request, timeout=10)
        except subprocess.TimeoutExpired:
            child.terminate()
            child.wait(timeout=10)
            raise FixtureError("handshake timeout") from None
        elapsed = time.perf_counter_ns() - start
        cpu = cpu_after_exit(child)
    if child.returncode:
        # s_client can report X509_V_OK when processing stopped before any
        # certificate arrived. Require the actual alert and no negotiated cipher.
        require(b"alert handshake failure" in diagnostics.lower(), "expected TLS handshake alert")
        require(b"no peer certificate available" in response and b"Cipher is (NONE)" in response,
                "expected pre-certificate refusal")
        # 3.5.4 prints the literal <NULL> even with no shared group.
        names = re.findall(rb"^Negotiated TLS1\.3 group: ([^\r\n]+)", response, re.M)
        require(b"HTTP/1." not in response and names == [b"<NULL>"]
                and b"Peer Temp Key:" not in response, "unexpected negotiated connection")
        return None
    require(b"Verification: OK" in response and b"Protocol: TLSv1.3" in response
            and b"Cipher is TLS_AES_256_GCM_SHA384" in response, "unverified TLS negotiation")
    selected = re.findall(rb"^(?:Negotiated TLS1\.3 group|Peer Temp Key): ([A-Za-z0-9]+)", response, re.M)
    require(selected == [group.encode("ascii")], "different or missing group")
    size = re.search(rb"SSL handshake has read (\d+) bytes and written (\d+) bytes", response)
    require(size and re.search(rb"HTTP/1\.[01] 200\b", response), "missing handshake or application confirmation")
    return {"wall_ns": elapsed, "cpu_ns": cpu, "read_bytes": int(size[1]), "written_bytes": int(size[2])}


def measure(openssl, peer, root, port, group):
    rows = [connect(openssl, root, port, group, peer == "OpenBao")]
    if rows[0] is None:
        require(peer == "OpenBao", "required OpenSSL group not negotiated")
        return {"peer": peer, "group": group, "accepted": False, "handshake_refused": True}
    for _ in range(10):
        trial = connect(openssl, root, port, group, peer == "OpenBao")
        require(trial is not None, "unstable negotiation")
        rows.append(trial)
    return {"peer": peer, "group": group, "accepted": True, "verified": True, "version": "TLSv1.3",
            "cipher": "TLS_AES_256_GCM_SHA384", "cold": rows[0], "warm": rows[1:],
            "wall": percentiles([row["wall_ns"] for row in rows[1:]])}


def main():
    openssl = Path(os.environ["OPENSSL"])
    require(openssl.is_absolute() and openssl.is_file(), "absolute OpenSSL path required")
    require(subprocess.check_output([openssl, "version"], timeout=8).startswith(b"OpenSSL 3.5.4 "),
            "unexpected OpenSSL version")
    with tempfile.TemporaryDirectory(prefix="oodhive-groups-") as directory:
        root = Path(directory)
        certificate(root, openssl)
        for group in (BASELINE, MAXIMUM):
            with listener(openssl, root, group) as port:
                print(json.dumps(measure(openssl, "OpenSSL", root, port, group)), flush=True)
        with listener(openssl, root, "X25519") as port:
            require(connect(openssl, root, port, MAXIMUM, False) is None, "classical peer accepted")
            print(json.dumps({"peer": "classical-only", "policy": MAXIMUM, "accepted": False}), flush=True)
    with temporary_authority() as (authority, root, _):
        for group in (BASELINE, MAXIMUM):
            print(json.dumps(measure(openssl, "OpenBao", root, authority.port, group)), flush=True)


if __name__ == "__main__":
    try:
        main()
    except FixtureError as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
    except Exception as error:
        print("TLS fixture unavailable: " + type(error).__name__, file=sys.stderr)
        sys.exit(1)
