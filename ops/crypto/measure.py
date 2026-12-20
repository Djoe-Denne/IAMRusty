"""Screen the fixed STORY-022 matrix. No arbitrary passwords, input data or credentials."""
import argparse
import ctypes
from hashlib import sha256
import itertools
import json
import math
import os
from pathlib import Path
import platform
import subprocess
import time


ROOT = Path(__file__).resolve().parents[2]
MEMORY = (64, 128, 256, 512, 1024, 2048)
LANES = (1, 2, 4)
PASSES = (1, 2, 3)
SIGNATURES = ("ML-DSA-87", "SLH-DSA-SHAKE-256s", "SLH-DSA-SHAKE-256f",
              "SLH-DSA-SHA2-256s", "SLH-DSA-SHA2-256f")


def windows_counters(child):
    """Observe CPU and peak working set. Never infer work limits from RAM."""
    from ctypes import wintypes as w

    class Memory(ctypes.Structure):
        _fields_ = [("cb", w.DWORD), ("faults", w.DWORD), ("peak", ctypes.c_size_t),
                    ("current", ctypes.c_size_t), ("other", ctypes.c_size_t * 6)]

    system = ctypes.WinDLL("kernel32", use_last_error=True)
    counters = Memory()
    counters.cb = ctypes.sizeof(counters)
    handle = w.HANDLE(int(child._handle))
    stamps = [ctypes.c_ulonglong() for _ in range(4)]
    if not system.GetProcessTimes(handle, *(ctypes.byref(stamp) for stamp in stamps)):
        raise ctypes.WinError(ctypes.get_last_error())
    if not system.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    return {"cpu_ns": (stamps[2].value + stamps[3].value) * 100, "peak_rss_bytes": counters.peak}


def counters(child):
    if os.name == "nt":
        return windows_counters(child)
    proc = Path("/proc") / str(child.pid)
    status = (proc / "status").read_text(encoding="ascii").splitlines()
    peak = next(int(line.split()[1]) * 1024 for line in status if line.startswith("VmHWM:"))
    times = (proc / "stat").read_text(encoding="ascii").rsplit(")", 1)[1].split()
    ticks = int(times[11]) + int(times[12])
    return {"cpu_ns": ticks * 1_000_000_000 // os.sysconf("SC_CLK_TCK"), "peak_rss_bytes": peak}


def sample(executable, args, *, fixture=None):
    start = time.perf_counter_ns()
    with subprocess.Popen([str(executable), *map(str, args)], cwd=ROOT, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          env={**os.environ, "OODHIVE_QUALIFY_PIPE": "1"}) as child:
        try:
            if fixture is not None:
                # The session lab accepts exactly eleven public-width lookup
                # results over its own pipe. Never put them into argv or logs.
                if executable.stem != "sessions" or len(fixture) != 11 * 64:
                    raise ValueError("unexpected private input")
                child.stdin.write(fixture)
                child.stdin.flush()
            line = child.stdout.readline(1048576)
            elapsed = time.perf_counter_ns() - start
            if not line.endswith(b"\n"):
                raise ValueError(f"{executable.name}: incomplete result {args}")
            observation = counters(child)
            child.stdin.write(b"\x01")
        finally:
            child.stdin.close()
        if child.stdout.read(1) or child.wait():
            raise ValueError(f"{executable.name}: failed measurement {args}")
    return {**json.loads(line), **observation, "wall_ns": elapsed}


def percentiles(values):
    if not values or any(type(n) is not int or n <= 0 for n in values):
        raise ValueError("invalid duration")
    ordered = sorted(values)
    return {f"p{q}_ns": ordered[math.ceil(q * len(ordered) / 100) - 1] for q in (50, 95, 99)}


def profiles(kind):
    if kind == "password":
        return itertools.product(MEMORY, PASSES, LANES)
    return [(algorithm,) for algorithm in SIGNATURES]


def validate(kind, args, data):
    if kind == "password":
        if (data["mib"], data["t"], data["p"]) != args or data["rfc9106"] is not True:
            raise ValueError("password experiment mismatch")
        operations = ("derive",)
    else:
        if data["algorithm"] != args[0] or data["verified"] is not True:
            raise ValueError("signature experiment mismatch")
        operations = ("keygen", "sign", "verify")
    for operation in operations:
        values = data[operation + "_ns"]
        if len(values) != 11:
            raise ValueError("incorrect sample count")
        data[operation] = {"cold_ns": values[0], **percentiles(values[1:]),
                           "warm_per_second": 10_000_000_000 / sum(values[1:])}
    if data["peak_rss_bytes"] <= 0 or data["wall_ns"] <= 0 or data["cpu_ns"] < 0:
        raise ValueError("invalid resource observation")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("password", "signatures"))
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    executable = (args.release_dir / (args.kind + (".exe" if os.name == "nt" else ""))).resolve(strict=True)
    digest = sha256(executable.read_bytes()).hexdigest()
    header = {"schema": 1, "kind": args.kind, "platform": platform.platform(),
              "cpu_count": os.cpu_count(), "binary_sha256": digest, "profile": "release",
              "workload": "oodhive-022-v1", "revision": subprocess.check_output(
                  ["git", "rev-parse", "HEAD"], cwd=ROOT, encoding="ascii").strip()}
    with args.output.open("x", encoding="utf-8", newline="\n") as result:
        print(json.dumps(header), file=result, flush=True)
        for profile in profiles(args.kind):
            if sha256(executable.read_bytes()).hexdigest() != digest:
                raise ValueError("measurement binary changed")
            data = validate(args.kind, profile, sample(executable, profile))
            print(json.dumps(data, sort_keys=True), file=result, flush=True)
            print(args.kind, profile, "complete", flush=True)


if __name__ == "__main__":
    main()
