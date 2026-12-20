"""Screen isolated session admission modes, excluding networked application traffic."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from measure import ROOT, SIGNATURES, percentiles, sample
from session_lookup import experiment


def validate(row, size, mode):
    pair = mode in SIGNATURES[1:]
    operations = ["issue", "admit"]
    if pair:
        operations.extend(("cache_fill", "cache_read", "cache_miss"))
    if row["mode"] != mode or row["reference_bytes"] != size or row["confirmed"] != 11:
        raise ValueError("incorrect admission sample")
    if row["reference_chars"] != (43 if size == 32 else 86) or row["lookup_bytes"] != 64:
        raise ValueError("incorrect lookup size")
    if row["negative_controls"] is not True:
        raise ValueError("incomplete refusal controls")
    if pair and row["cms_bytes"] != (34837 if mode.endswith("s") else 54901):
        raise ValueError("unexpected CMS authorization size")
    if mode == "ML-DSA-87" and (row["signature_chars"] != 6170 or row["jwks_bytes"] > 1048576):
        raise ValueError("unexpected JWS size")
    for name in operations:
        durations = row[name + "_ns"]
        if len(durations) != 11:
            raise ValueError("missing observations")
        row[name] = {"cold_ns": durations[0], **percentiles(durations[1:]),
                     "warm_per_second": 10_000_000_000 / sum(durations[1:])}
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    exe = (args.release_dir / ("sessions.exe" if os.name == "nt" else "sessions")).resolve(strict=True)
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, encoding="ascii").strip()
    with args.output.open("x", encoding="utf-8", newline="\n") as result:
        print(json.dumps({"revision": revision, "binary_sha256": digest}), file=result, flush=True)
        with experiment() as (indices, summary):
            for size, index in zip((32, 64), indices, strict=True):
                for mode in ("opaque", *SIGNATURES):
                    if hashlib.sha256(exe.read_bytes()).hexdigest() != digest:
                        raise ValueError("admission binary changed")
                    row = validate(sample(exe, (size, mode), fixture=index), size, mode)
                    print(json.dumps(row), file=result, flush=True)
                    print("Verified", size, mode, flush=True)
        print(json.dumps({"provider_observations": summary}), file=result, flush=True)


if __name__ == "__main__":
    main()
