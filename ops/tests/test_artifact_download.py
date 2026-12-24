"""Offline unit tests for ops/ci/artifact_download.py."""

from __future__ import annotations

import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
import zipfile


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))

import artifact_download as ad  # noqa: E402


def _make_zip(name: str, partition: str, *, extra: str | None = None) -> tuple[bytes, str]:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        archive.writestr(f"{name}/{partition}.json", json.dumps({"ok": True}))
        archive.writestr(f"{name}/{partition}.info", "TN:\nend_of_record\n")
        if extra is not None:
            archive.writestr(extra, "bad")
    raw = buf.getvalue()
    return raw, "sha256:" + hashlib.sha256(raw).hexdigest()


class ArtifactDownloadTests(unittest.TestCase):
    def test_selects_only_highest_attempt_per_shard_and_skips_expired(self):
        items = [
            {"id": 1, "name": "lcov-iam-tests-0-a1", "expired": False},
            {"id": 2, "name": "lcov-iam-tests-0-a2", "expired": False},
            {"id": 3, "name": "lcov-iam-tests-1-a1", "expired": False},
            {"id": 4, "name": "lcov-iam-tests-1-a2", "expired": True},
            {"id": 5, "name": "k6-binaries-iam-123-1", "expired": False},
        ]
        selected = ad.select_latest_coverage_artifacts(items)
        self.assertEqual([item["name"] for item in selected], ["lcov-iam-tests-0-a2", "lcov-iam-tests-1-a1"])

    def test_retries_transient_500_on_download_and_extracts_verified_files(self):
        raw, digest = _make_zip("lcov-iam-unit-0-a2", "lcov-iam-unit-0")
        calls = {"list": 0, "zip": 0}
        sleeps: list[float] = []

        class FakeOpener:
            def open(self, req, timeout=30):
                if "artifacts?per_page=100" in req.full_url:
                    calls["list"] += 1
                    body = json.dumps({
                        "total_count": 2,
                        "artifacts": [
                            {"id": 10, "name": "lcov-iam-unit-0-a1", "expired": False, "digest": digest},
                            {"id": 11, "name": "lcov-iam-unit-0-a2", "expired": False, "digest": digest},
                        ],
                    }).encode("utf-8")
                    return io.BytesIO(body)
                calls["zip"] += 1
                if calls["zip"] <= 2:
                    raise urllib.error.HTTPError(
                        req.full_url, 500, "Failed to generate URL to download artifact", {}, io.BytesIO(b"{}")
                    )
                return io.BytesIO(raw)

        with tempfile.TemporaryDirectory(prefix="cov-dl-") as tmp:
            dest = Path(tmp)
            names = ad.download_coverage_artifacts(
                "owner/repo", "tok", "999", dest, opener=FakeOpener(), sleep=sleeps.append
            )
            self.assertEqual(names, ["lcov-iam-unit-0-a2"])
            self.assertEqual(calls["zip"], 3)
            self.assertEqual(sleeps, [2.0, 5.0])
            self.assertTrue((dest / "lcov-iam-unit-0-a2/lcov-iam-unit-0.json").is_file())
            self.assertTrue((dest / "lcov-iam-unit-0-a2/lcov-iam-unit-0.info").is_file())

    def test_rejects_digest_mismatch_403_and_traversal_immediately(self):
        raw, digest = _make_zip("lcov-hive-unit-0-a1", "lcov-hive-unit-0")
        bad_zip, bad_digest = _make_zip("lcov-hive-unit-0-a1", "lcov-hive-unit-0", extra="../escape.txt")
        sleeps: list[float] = []

        class StaticOpener:
            def __init__(self, payload: bytes):
                self.payload = payload

            def open(self, req, timeout=30):
                return io.BytesIO(self.payload)

        with tempfile.TemporaryDirectory(prefix="cov-bad-") as tmp:
            dest = Path(tmp)
            with self.assertRaisesRegex(RuntimeError, "Digest mismatch"):
                ad.download_and_extract_artifact(
                    "owner/repo",
                    "tok",
                    {"id": 1, "name": "lcov-hive-unit-0-a1", "digest": "sha256:" + "0" * 64},
                    dest,
                    opener=StaticOpener(raw),
                    sleep=sleeps.append,
                )
            with self.assertRaisesRegex(RuntimeError, "Unexpected archive members"):
                ad.download_and_extract_artifact(
                    "owner/repo",
                    "tok",
                    {"id": 1, "name": "lcov-hive-unit-0-a1", "digest": bad_digest},
                    dest,
                    opener=StaticOpener(bad_zip),
                    sleep=sleeps.append,
                )
        self.assertEqual(sleeps, [])

    def test_redirect_strips_auth_on_blob_host_and_blocks_foreign_hosts(self):
        req = urllib.request.Request(
            "https://api.github.com/repos/owner/repo/actions/artifacts/1/zip",
            headers={"Authorization": "Bearer secret", "Cookie": "priv"},
        )
        redirected = ad._SafeArtifactRedirect().redirect_request(
            req, None, 302, "", {}, "https://store.blob.core.windows.net/item?sig=1"
        )
        self.assertIsNone(redirected.get_header("Authorization"))
        self.assertIsNone(redirected.get_header("Cookie"))
        with self.assertRaises(ValueError):
            ad._SafeArtifactRedirect().redirect_request(req, None, 302, "", {}, "https://evil.invalid/item")


if __name__ == "__main__":
    unittest.main()
