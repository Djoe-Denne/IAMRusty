import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import contextmanager
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "ops/ci/web_coverage.py"
sys.path.insert(0, str(ROOT / "ops/ci"))
import web_coverage


VALID_REPORT = """TN:
SF:web/src/main.tsx
FNF:0
FNH:0
DA:1,1
LF:1
LH:1
BRF:0
BRH:0
end_of_record
"""


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


@unittest.skipUnless(shutil.which("git") and shutil.which("node"), "Git and Node are required")
class WebCoverageCliTests(unittest.TestCase):
    @contextmanager
    def repository(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / "web/src").mkdir(parents=True)
            (root / "web/tooling").mkdir(parents=True)
            (root / "web/e2e-login").mkdir()
            (root / "web/e2e-login/coverageFixture.ts").write_text("export {};\n", encoding="utf-8")
            (root / "web/tooling/playwright-shards.ts").write_text("export {};\n", encoding="utf-8")
            (root / "web/tooling/run-merged-coverage.mjs").write_text("export {};\n", encoding="utf-8")
            (root / "web/src/main.tsx").write_text("export const main = 1;\n", encoding="utf-8")
            (root / "web/package.json").write_text(
                json.dumps({"devDependencies": {"vitest": "5.1.2", "@playwright/test": "^1.65.2"}}),
                encoding="utf-8",
            )
            (root / "web/package-lock.json").write_text("{}\n", encoding="utf-8")
            (root / "web/vitest.config.ts").write_text("export default {};\n", encoding="utf-8")
            (root / "web/playwright.login.config.ts").write_text("export default {};\n", encoding="utf-8")
            (root / "web/tooling/merge-coverage.mjs").write_text("export {};\n", encoding="utf-8")
            (root / ".gitignore").write_text("target/\ncoverage/\n", encoding="utf-8")
            git(root, "init", "-q")
            git(root, "config", "user.email", "tests@example.invalid")
            git(root, "config", "user.name", "Coverage Tests")
            git(root, "add", ".")
            git(root, "commit", "-q", "-m", "fixture")
            environment = dict(os.environ)
            environment.update({
                "GITHUB_SHA": git(root, "rev-parse", "HEAD"),
                "GITHUB_RUN_ID": "123",
                "GITHUB_RUN_ATTEMPT": "1",
            })
            yield root, environment

    def cli(self, root, environment, *args):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args], cwd=root, env=environment,
            capture_output=True, text=True, encoding="utf-8", errors="strict", check=False)

    def create(self, root, environment, report=VALID_REPORT):
        if report is not None:
            destination = root / "web/coverage/lcov.info"
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(report if isinstance(report, bytes) else report.encode("utf-8"))
        return self.cli(root, environment, "create", "--root", ".", "--report",
                        "web/coverage/lcov.info", "--output", "target/raw")

    def admit(self, root, environment, producer_attempt=None):
        attempt = producer_attempt or environment["GITHUB_RUN_ATTEMPT"]
        return self.cli(root, environment, "admit", "--root", ".", "--source",
                        "target/raw", "--output", "target/admitted", "--producer-attempt", attempt)

    def test_valid_report_create_and_admit(self):
        with self.repository() as (root, environment):
            created = self.create(root, environment)
            self.assertEqual(created.returncode, 0, created.stderr)
            admitted = self.admit(root, environment)
            self.assertEqual(admitted.returncode, 0, admitted.stderr)
            admission = json.loads((root / "target/admitted/admission.json").read_text(encoding="utf-8"))
            receipt = json.loads((root / "target/admitted/receipt.json").read_text(encoding="utf-8"))
            self.assertIs(admission["validated"], True)
            self.assertEqual(receipt["source_files"], ["web/src/main.tsx"])
            self.assertEqual(receipt["identity"]["GITHUB_RUN_ATTEMPT"], "1")

    def test_missing_empty_malformed_and_mismatched_reports_are_rejected(self):
        cases = {
            "missing": None,
            "zero-byte": b"",
            "no-sf": "TN:\nend_of_record\n",
            "sf-only": "TN:\nSF:web/src/main.tsx\nend_of_record\n",
            "absolute": VALID_REPORT.replace("web/src/main.tsx", "/web/src/main.tsx"),
            "outside": VALID_REPORT.replace("web/src/main.tsx", "README.md"),
            "nonexistent": VALID_REPORT.replace("web/src/main.tsx", "web/src/missing.ts"),
            "traversal": VALID_REPORT.replace("web/src/main.tsx", "web/src/../README.md"),
            "parent-traversal": VALID_REPORT.replace("web/src/main.tsx", "../outside.ts"),
            "backslash": VALID_REPORT.replace("web/src/main.tsx", r"web\src\main.tsx"),
            "double-slash": VALID_REPORT.replace("web/src/main.tsx", "web//src/main.tsx"),
            "duplicate": VALID_REPORT + VALID_REPORT,
            "malformed-da": VALID_REPORT.replace("DA:1,1", "DA:nope,1"),
            "missing-summary": VALID_REPORT.replace("LF:1\n", ""),
            "summary-without-da": VALID_REPORT.replace("DA:1,1\n", ""),
            "da-zero-lh-one": VALID_REPORT.replace("DA:1,1", "DA:1,0"),
            "duplicate-da": VALID_REPORT.replace("DA:1,1", "DA:1,1\nDA:1,1"),
            "function-summary": VALID_REPORT.replace("FNF:0", "FNF:1"),
            "branch-summary": VALID_REPORT.replace("BRF:0", "BRF:1"),
        }
        for name, report in cases.items():
            with self.subTest(name=name), self.repository() as (root, environment):
                result = self.create(root, environment, report)
                self.assertNotEqual(result.returncode, 0, result.stdout)

    def test_admission_rejects_stale_attempt_tree_hash_and_receipt(self):
        for name in ("attempt", "tree", "dirty-tree", "report-hash", "receipt-status", "duplicate-json"):
            with self.subTest(name=name), self.repository() as (root, environment):
                self.assertEqual(self.create(root, environment).returncode, 0)
                if name == "attempt":
                    environment["GITHUB_RUN_ATTEMPT"] = "2"
                elif name == "tree":
                    (root / "web/src/main.tsx").write_text("export const main = 2;\n", encoding="utf-8")
                    git(root, "add", ".")
                    git(root, "commit", "-q", "-m", "stale tree")
                elif name == "dirty-tree":
                    (root / "web/src/main.tsx").write_text("export const main = 2;\n", encoding="utf-8")
                elif name == "report-hash":
                    report = root / "target/raw/lcov.info"
                    report.write_text(report.read_text(encoding="utf-8").replace("DA:1,1", "DA:1,2"),
                                      encoding="utf-8")
                elif name == "receipt-status":
                    receipt = root / "target/raw/receipt.json"
                    value = json.loads(receipt.read_text(encoding="utf-8"))
                    value["test_status"] = 1
                    receipt.write_text(json.dumps(value), encoding="utf-8")
                elif name == "duplicate-json":
                    receipt = root / "target/raw/receipt.json"
                    receipt.write_text(receipt.read_text(encoding="utf-8").replace(
                        '"test_status": 0', '"test_status": 0, "test_status": 0'), encoding="utf-8")
                result = self.admit(root, environment)
                self.assertNotEqual(result.returncode, 0, result.stdout)

    def test_partial_rerun_uses_producer_attempt_and_rejects_future_attempt(self):
        with self.repository() as (root, environment):
            self.assertEqual(self.create(root, environment).returncode, 0)
            environment["GITHUB_RUN_ATTEMPT"] = "2"
            admitted = self.admit(root, environment, producer_attempt="1")
            self.assertEqual(admitted.returncode, 0, admitted.stderr)
            admission = json.loads((root / "target/admitted/admission.json").read_text(encoding="utf-8"))
            self.assertEqual(admission["producer_identity"]["GITHUB_RUN_ATTEMPT"], "1")
            self.assertEqual(admission["admission_identity"]["GITHUB_RUN_ATTEMPT"], "2")
        for attempt in ("0", "3", "not-a-number"):
            with self.subTest(attempt=attempt), self.repository() as (root, environment):
                self.assertEqual(self.create(root, environment).returncode, 0)
                environment["GITHUB_RUN_ATTEMPT"] = "2"
                result = self.admit(root, environment, producer_attempt=attempt)
                self.assertNotEqual(result.returncode, 0, result.stdout)

    def test_admission_rejects_non_integer_test_status(self):
        for value in (False, True, 0.0, "0"):
            with self.subTest(value=value), self.repository() as (root, environment):
                self.assertEqual(self.create(root, environment).returncode, 0)
                receipt = root / "target/raw/receipt.json"
                content = json.loads(receipt.read_text(encoding="utf-8"))
                content["test_status"] = value
                receipt.write_text(json.dumps(content), encoding="utf-8")
                result = self.admit(root, environment)
                self.assertNotEqual(result.returncode, 0, result.stdout)

    def test_source_inventory_and_stale_output_are_rejected(self):
        with self.repository() as (root, environment):
            (root / "web/src/other.ts").write_text("export const other = 1;\n", encoding="utf-8")
            git(root, "add", ".")
            git(root, "commit", "-q", "-m", "add source")
            environment["GITHUB_SHA"] = git(root, "rev-parse", "HEAD")
            result = self.create(root, environment)
            self.assertNotEqual(result.returncode, 0, result.stdout)
        with self.repository() as (root, environment):
            self.assertEqual(self.create(root, environment).returncode, 0)
            result = self.create(root, environment)
            self.assertNotEqual(result.returncode, 0, result.stdout)

    def test_tool_identity_tracks_lockfile_playwright_and_merge_script_changes(self):
        with self.repository() as (root, _):
            before = web_coverage.tool_identity(root, "v26.13.1")
            self.assertEqual(before["tool"]["playwright"], "^1.65.2")
            (root / "web/package-lock.json").write_text('{"changed":true}\n', encoding="utf-8")
            after_lock = web_coverage.tool_identity(root, "v26.13.1")
            self.assertNotEqual(before["package_lock_sha256"], after_lock["package_lock_sha256"])

            (root / "web/playwright.login.config.ts").write_text("export default { workers: 2 };\n", encoding="utf-8")
            after_pw = web_coverage.tool_identity(root, "v26.13.1")
            self.assertNotEqual(before["playwright_login_config_sha256"], after_pw["playwright_login_config_sha256"])

            (root / "web/tooling/merge-coverage.mjs").write_text("export const v = 2;\n", encoding="utf-8")
            after_merge = web_coverage.tool_identity(root, "v26.13.1")
            self.assertNotEqual(before["merge_script_sha256"], after_merge["merge_script_sha256"])

            (root / "web/tooling/playwright-shards.ts").write_text("export const v = 2;\n", encoding="utf-8")
            after_shards = web_coverage.tool_identity(root, "v26.13.1")
            self.assertNotEqual(before["playwright_shards_sha256"], after_shards["playwright_shards_sha256"])

            (root / "web/package.json").write_text(
                json.dumps({"devDependencies": {"vitest": "5.1.2"}}), encoding="utf-8"
            )
            with self.assertRaisesRegex(ValueError, "Playwright version"):
                web_coverage.tool_identity(root, "v26.13.1")

    def test_symlink_is_rejected_by_validator(self):
        with self.repository() as (root, _), patch.object(Path, "is_symlink", return_value=True):
            with self.assertRaisesRegex(ValueError, "symlink"):
                web_coverage.read_bytes(root, "web/package.json", 1024)


if __name__ == "__main__":
    unittest.main()
