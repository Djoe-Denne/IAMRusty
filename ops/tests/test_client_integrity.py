"""Offline contract tests for STORY-041.01 and STORY-041.02 client code integrity."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


class ClientIntegrityContractTests(unittest.TestCase):
    def test_mv3_extension_manifest_is_strict_self_hosted_csp(self) -> None:
        manifest_path = REPO_ROOT / "extensions" / "verifier-mv3" / "manifest.json"
        self.assertTrue(manifest_path.is_file())
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(data["manifest_version"], 3)
        csp = data["content_security_policy"]["extension_pages"]
        self.assertIn("default-src 'none'", csp)
        self.assertIn("script-src 'self'", csp)
        self.assertNotIn("unsafe-inline", csp)
        self.assertNotIn("unsafe-eval", csp)
        blocked_html = (REPO_ROOT / "extensions" / "verifier-mv3" / "blocked.html").read_text(encoding="utf-8")
        self.assertNotIn("style=", blocked_html)
        self.assertNotIn("<style", blocked_html)
        self.assertIn("blocked.css", blocked_html)
        self.assertTrue((REPO_ROOT / "extensions" / "verifier-mv3" / "blocked.css").is_file())

    def test_tauri_desktop_shell_blocks_all_remote_executable_javascript(self) -> None:
        conf_path = REPO_ROOT / "desktop" / "tauri" / "src-tauri" / "tauri.conf.json"
        self.assertTrue(conf_path.is_file())
        conf = json.loads(conf_path.read_text(encoding="utf-8"))
        csp = conf["app"]["security"]["csp"]
        self.assertIn("default-src 'none'", csp)
        self.assertIn("script-src 'self'", csp)
        self.assertNotIn("unsafe-inline", csp)
        self.assertNotIn("unsafe-eval", csp)
        self.assertNotIn("https://*.oodhive.app", csp)
        self.assertIn("https://app.oodhive.app", csp)
        self.assertFalse(conf["app"]["withGlobalTauri"])
        updater = conf["plugins"]["updater"]
        self.assertTrue(updater["active"])
        self.assertIn("rekor.sigstore.dev", updater["rekorTransparencyLog"])

    def test_node_manifest_signing_and_mv3_verifier_suites_pass(self) -> None:
        proc = subprocess.run(
            [
                "node",
                "--test",
                "web/tooling/release/manifest-sign.test.mjs",
                "extensions/verifier-mv3/test/verifier.test.mjs",
            ],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=f"node --test failed:\n{proc.stdout}\n{proc.stderr}")


if __name__ == "__main__":
    unittest.main()
