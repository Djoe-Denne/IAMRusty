"""Screen the local IAM verifier with a fixed, synthetic, valid workload only."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import subprocess

from measure import counters, ROOT


def observe(executable, phase):
    env = {**os.environ, "OODHIVE_QUALIFY_PASSWORD": phase}
    report = None
    with subprocess.Popen([executable, "--ignored", "--exact", "isolated_password_component",
                           "--nocapture", "--test-threads=1"], cwd=ROOT, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        try:
            for _ in range(24):
                line = child.stdout.readline(8192)
                if not line:
                    break
                if line.startswith(b"OODHIVE_COMPONENT="):
                    report = json.loads(line.split(b"=", 1)[1])
                    resources = counters(child)
                    child.stdin.write(b"\x01")
                    break
            else:
                raise ValueError("unrecognized measurement output")
        finally:
            child.stdin.close()
        tail = child.stdout.read(16384)
        if child.wait() or report is None or b"1 passed; 0 failed" not in tail:
            raise ValueError("component test failed or incomplete")
    return {**validate(report, phase), **resources}


def validate(report, phase):
    if (type(report["workers"]) is not int or report["workers"] != int(phase[-1])
            or report["memory_kib"] != 524288 or report["kind"] != "iam-password-component"
            or report["provider_denied"] is not True or report["scheduler"] != "native-deadline-v2"):
        raise ValueError("different component or worker policy")
    seconds = (120, 600, 10) if phase == "steady-2" else (3, 12, 2)
    for window, duration, rate in zip(("warmup", "measured", "overload"), seconds, (60, 60, 120), strict=True):
        row = report[window]
        fields = ("completed", "shed", "scheduler_missed", "unavailable", "timeout", "mismatch")
        counters_to_check = (*fields, "offered", "seconds", "rate", "within_window", "peak_in_flight", "through_drain_ns")
        if (row["offered"] != rate * duration or row["seconds"] != duration or row["rate"] != rate
                or any(type(row[k]) is not int or row[k] < 0 for k in counters_to_check)
                or sum(row[k] for k in fields) != row["offered"]
                or row["through_drain_ns"] < duration * 1_000_000_000
                or not 0 <= row["within_window"] <= row["completed"] or row["mismatch"]
                or not 0 < row["peak_in_flight"] <= report["workers"]):
            raise ValueError("invalid accounting")
        row["in_window_per_second"] = row["within_window"] / duration
        row["through_drain_per_second"] = row["completed"] * 1_000_000_000 / row["through_drain_ns"]
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="release password_capacity test executable")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("phase", choices=("pilot-1", "pilot-2", "pilot-4", "pilot-8", "steady-2"))
    args = parser.parse_args()
    exe = args.binary.resolve(strict=True)
    if not exe.name.startswith("password_capacity-") or exe.parent.parts[-2:] != ("release", "deps"):
        raise ValueError("expected release component test")
    header = {"revision": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, encoding="ascii").strip(),
              "binary_sha256": sha256(exe.read_bytes()).hexdigest(), "platform": platform.platform(),
              "phase": args.phase, "workload": "oodhive-022-v1", "provider": "OpenBao 2.6.2"}
    with args.output.open("x", encoding="utf-8", newline="\n") as out:
        print(json.dumps(header), file=out, flush=True)
        print(json.dumps(observe(exe, args.phase)), file=out, flush=True)
    print("Completed synthetic password component:", args.phase)


if __name__ == "__main__":
    main()
