"""Unit tests for ops/ci/web_allure.py (Playwright JSON -> sanitized Allure + k6 site merge)."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

OPS_CI = Path(__file__).resolve().parents[1] / "ci"
sys.path.insert(0, str(OPS_CI))
import web_allure as wa


REPO_ROOT = Path(__file__).resolve().parents[2]
SHA = "a" * 40


def make_playwright_report(specs: list[dict[str, object]]) -> dict[str, object]:
    return {
        "config": {"rootDir": "/private/secret/path"},
        "suites": [
            {
                "title": "sign-in.spec.ts",
                "file": "sign-in.spec.ts",
                "suites": [],
                "specs": specs,
            }
        ],
    }


def write_json(path: Path, payload: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload), encoding="utf-8")


class WebAllureProjectionTests(unittest.TestCase):
    def test_projects_allowlisted_fields_and_strips_raw_playwright_internals(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            report = make_playwright_report([
                {
                    "title": "UI-login-direct: exposes sign-in form",
                    "file": "sign-in.spec.ts",
                    "tags": ["STORY-002", "STORY-007.03", "ignored-custom-tag"],
                    "tests": [
                        {
                            "status": "expected",
                            "results": [
                                {
                                    "status": "passed",
                                    "shardIndex": 3,
                                    "stdout": [{"text": "SECRET_STDOUT_TOKEN"}],
                                    "attachments": [{"name": "trace", "path": "/secret/trace.zip"}],
                                }
                            ],
                        }
                    ],
                },
                {
                    "title": "UI-login-work: organization choices",
                    "file": "sign-in.spec.ts",
                    "tags": ["@STORY-025"],
                    "tests": [
                        {
                            "status": "unexpected",
                            "results": [
                                {
                                    "status": "failed",
                                    "error": {
                                        "message": "SECRET_COOKIE_VALUE=abc123",
                                        "stack": "/home/runner/secret.ts:99",
                                    },
                                }
                            ],
                        }
                    ],
                },
            ])
            report_path = tmp / "playwright-e2e.json"
            write_json(report_path, report)
            output = tmp / "out"

            summary = wa.project(
                root=REPO_ROOT,
                report_path=report_path,
                output_dir=output,
                repository="Djoe-Denne/IAMRusty",
                job_run="42",
                attempt="1",
                sha=SHA,
                require_stories=True,
            )

            self.assertEqual(summary["schema"], wa.SCHEMA)
            self.assertEqual(summary["status"], "failed")
            self.assertEqual(summary["passed"], 1)
            self.assertEqual(summary["failed"], 1)
            self.assertEqual(summary["total"], 2)
            self.assertEqual(sorted(summary["stories"].keys()), ["STORY-002", "STORY-007.03", "STORY-025"])

            files = sorted((output / "allure-results").glob("*-result.json"))
            self.assertEqual(len(files), 2)
            raw_joined = "\n".join(p.read_text(encoding="utf-8") for p in files)
            for forbidden in ("SECRET_STDOUT_TOKEN", "SECRET_COOKIE_VALUE", "/secret/trace.zip", "/private/secret/path"):
                self.assertNotIn(forbidden, raw_joined)

            records = {json.loads(p.read_text(encoding="utf-8"))["name"]: json.loads(p.read_text(encoding="utf-8")) for p in files}
            passed_rec = records["UI-login-direct: exposes sign-in form"]
            labels = {(item["name"], item["value"]) for item in passed_rec["labels"]}
            self.assertIn(("parentSuite", "Web E2E"), labels)
            self.assertIn(("suite", "sign-in.spec.ts"), labels)
            self.assertIn(("feature", "Sign-in surface"), labels)
            self.assertIn(("epic", "Account & Authentication"), labels)
            self.assertIn(("story", "STORY-002 — Sign back in with email and password"), labels)
            self.assertIn(("story", "STORY-007.03 — Deliver Web sign-in with linked GitHub"), labels)
            self.assertIn(("tag", "web-e2e"), labels)
            self.assertIn(("tag", "web-shard-3"), labels)
            self.assertNotIn("statusDetails", passed_rec)

            failed_rec = records["UI-login-work: organization choices"]
            self.assertEqual(failed_rec["status"], "failed")
            self.assertFalse(any(label["value"].startswith("web-shard-") for label in failed_rec["labels"]))
            self.assertIn("inspect private GitHub Actions run logs", failed_rec["statusDetails"]["message"])
            self.assertEqual(failed_rec["links"][0]["url"], "https://github.com/Djoe-Denne/IAMRusty/actions/runs/42")

    def test_shard_tag_accepts_only_a_positive_matrix_index(self):
        for value in (True, 0, -1, 257, "1", "private-output"):
            with self.subTest(value=value), self.assertRaisesRegex(wa.WebAllureError, "shard"):
                wa._shard_number({"results": [{"shardIndex": value}]})

    def test_refuses_missing_or_unknown_story_tags(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            untagged = tmp / "untagged.json"
            write_json(untagged, make_playwright_report([
                {"title": "untagged case", "file": "sign-in.spec.ts", "tags": [], "tests": [{"status": "expected", "results": []}]}
            ]))
            with self.assertRaisesRegex(wa.WebAllureError, "missing @STORY"):
                wa.project(REPO_ROOT, untagged, tmp / "out1", "Djoe-Denne/IAMRusty", "1", "1", SHA, require_stories=True)

            unknown = tmp / "unknown.json"
            write_json(unknown, make_playwright_report([
                {"title": "unknown story", "file": "sign-in.spec.ts", "tags": ["@STORY-999"], "tests": [{"status": "expected", "results": []}]}
            ]))
            with self.assertRaisesRegex(wa.WebAllureError, "Unknown @STORY"):
                wa.project(REPO_ROOT, unknown, tmp / "out2", "Djoe-Denne/IAMRusty", "1", "1", SHA, require_stories=True)

    def test_refuses_symlinks_duplicate_keys_and_existing_output(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            dup = tmp / "dup.json"
            dup.write_text('{"suites": [], "suites": []}', encoding="utf-8")
            with self.assertRaisesRegex(wa.WebAllureError, "Duplicate JSON key"):
                wa.project(REPO_ROOT, dup, tmp / "out-dup", "Djoe-Denne/IAMRusty", "1", "1", SHA)

            existing = tmp / "existing"
            existing.mkdir()
            with self.assertRaisesRegex(wa.WebAllureError, "overwrite"):
                wa.project(REPO_ROOT, dup, existing, "Djoe-Denne/IAMRusty", "1", "1", SHA)

            with patch.object(Path, "is_symlink", return_value=True):
                with self.assertRaisesRegex(wa.WebAllureError, "Symlink"):
                    wa.project(REPO_ROOT, dup, tmp / "out-sym", "Djoe-Denne/IAMRusty", "1", "1", SHA)

    def test_merges_web_allure_into_staged_k6_site_and_rejects_sha_mismatch(self):
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            report = make_playwright_report([
                {"title": "public project read", "file": "public-project.spec.ts", "tags": ["@STORY-002"],
                 "tests": [{"status": "expected", "results": [{"status": "passed"}]}]}
            ])
            report_path = tmp / "playwright-e2e.json"
            write_json(report_path, report)
            web_dir = tmp / "web-allure"
            wa.project(REPO_ROOT, report_path, web_dir, "Djoe-Denne/IAMRusty", "99", "1", SHA)

            site = tmp / "e2e-site"
            (site / "allure-results").mkdir(parents=True)
            (site / "allure").mkdir(parents=True)
            (site / "allure/old.html").write_text("stale", encoding="utf-8")
            write_json(site / "status.json", {
                "schema": "aiforall.e2e-status/v1",
                "status": "passed",
                "passed": 392,
                "expected": 392,
                "source_sha": SHA,
            })
            write_json(site / "badge.json", {
                "schemaVersion": 1, "label": "E2E", "message": "392/392", "color": "brightgreen", "cacheSeconds": 300,
            })
            write_json(site / "allure-results/11111111-1111-1111-1111-111111111111-result.json", {"uuid": "11111111-1111-1111-1111-111111111111"})
            (site / "index.html").write_text("<!doctype html><html><body><h1>E2E</h1></body></html>", encoding="utf-8")

            merged = wa.merge(site, web_dir)
            self.assertEqual(merged["merged_results"], 1)
            self.assertFalse((site / "allure").exists())
            self.assertEqual(len(list((site / "allure-results").glob("*-result.json"))), 2)
            self.assertTrue((site / "web-e2e-status.json").is_file())
            badge = json.loads((site / "badge.json").read_text(encoding="utf-8"))
            self.assertEqual(badge, {
                "schemaVersion": 1, "label": "E2E", "message": "393/393", "color": "brightgreen", "cacheSeconds": 300,
            })
            index_html = (site / "index.html").read_text(encoding="utf-8")
            self.assertIn("Web E2E (Playwright): passed — 1/1 tests across 1 stories", index_html)
            self.assertIn("web-e2e-status.json", index_html)

            # Parent contract failure keeps badge red even when all checks/tests passed
            red_site = tmp / "red-site"
            (red_site / "allure-results").mkdir(parents=True)
            write_json(red_site / "status.json", {
                "schema": "aiforall.e2e-status/v1",
                "status": "failed",
                "passed": 392,
                "expected": 392,
                "source_sha": SHA,
            })
            (red_site / "index.html").write_text("<html></html>", encoding="utf-8")
            wa.merge(red_site, web_dir)
            red_badge = json.loads((red_site / "badge.json").read_text(encoding="utf-8"))
            self.assertEqual(red_badge["color"], "red")
            self.assertEqual(red_badge["message"], "failed (393/393)")

            # Reject mismatched source SHA
            bad_site = tmp / "bad-site"
            (bad_site / "allure-results").mkdir(parents=True)
            write_json(bad_site / "status.json", {
                "schema": "aiforall.e2e-status/v1",
                "status": "passed",
                "passed": 392,
                "expected": 392,
                "source_sha": "b" * 40,
            })
            (bad_site / "index.html").write_text("<html></html>", encoding="utf-8")
            with self.assertRaisesRegex(wa.WebAllureError, "source SHA"):
                wa.merge(bad_site, web_dir)


if __name__ == "__main__":
    unittest.main()
