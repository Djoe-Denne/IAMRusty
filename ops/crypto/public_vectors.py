"""Verify the independently published NIST pure-mode signature verification examples."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import urllib.request

from conformance import SIGNATURES

REVISION = "a7f283cdc87d2d6dd93c1bac59e5622c5f9f8324"
ROOT = f"https://raw.githubusercontent.com/usnistgov/ACVP-Server/{REVISION}/gen-val/json-files/"
FILES = (
    ("ML-DSA-sigVer-FIPS204", (
        ("078-ml-public.json", "e2cba4589389756fa0bea1a7e6837138bf0a81f9d14234c9ee8f6d33caa1654e"),
        ("080-ml-expected.json", "e1d84ef1b2f35196278ab0b0ed6a46ec62cc03d2dfa92c564199e1999bfb8ea6"))),
    ("SLH-DSA-sigVer-FIPS205", (
        ("079-slh-public.json", "4e7beb1233e47baa0acdd36417c66c45811aa40a4e32ffdb1a35d93b13b289fb"),
        ("081-slh-expected.json", "259f5e2a0665de0adc0fefa45b5db3a2a6ed13c3c44d14bdaf64a80aee12c687"))),
)


def load(family, files, offline):
    results = []
    for (name, digest), remote in zip(files, ("prompt.json", "expectedResults.json"), strict=True):
        if offline:
            with (offline / name).open("rb") as stream:
                data = stream.read(32_000_001)
        else:
            with urllib.request.urlopen(ROOT + family + "/" + remote, timeout=60) as stream:
                data = stream.read(32_000_001)
        if len(data) > 32_000_000 or hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("unrecognized public vector revision")
        document = json.loads(data)
        if f"{document['algorithm']}-{document['mode']}-{document['revision']}" != family:
            raise ValueError("wrong ACVP profile")
        results.append(document["testGroups"])
    return results


def select(groups, answers):
    for group, answer in zip(groups, answers, strict=True):
        if group["tgId"] != answer["tgId"]:
            raise ValueError("ACVP group mismatch")
        suite = group["parameterSet"]
        if suite not in SIGNATURES or group["signatureInterface"] != "external" or group["preHash"] != "pure":
            continue
        for case, expected in zip(group["tests"], answer["tests"], strict=True):
            if case["tcId"] != expected["tcId"] or type(expected["testPassed"]) is not bool:
                raise ValueError("ACVP case mismatch")
            fields = {k: base64.b64encode(bytes.fromhex(case[k])).decode("ascii")
                      for k in ("pk", "signature", "message", "context")}
            yield {"algorithm": suite, "expected": expected["testPassed"], **fields}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("--offline", type=Path, help="directory with the four hash-pinned public inputs")
    args = parser.parse_args()
    exe = (args.release_dir / ("vectors.exe" if os.name == "nt" else "vectors")).resolve(strict=True)
    cases = [case for family, files in FILES for case in select(*load(family, files, args.offline))]
    result = subprocess.run([exe], input=json.dumps(cases).encode("ascii"), check=True,
                            capture_output=True, timeout=60)
    observed = json.loads(result.stdout)
    if observed != {"groups": 5, "confirmed": 11, "rejected": 60}:
        raise ValueError("unexpected signature conformance summary")
    print(json.dumps({"revision": REVISION, **observed}))


if __name__ == "__main__":
    main()
