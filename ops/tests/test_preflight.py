"""Offline contract tests for ops/ci/preflight.py."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))

import preflight  # noqa: E402


class PreflightUnitTests(unittest.TestCase):
    def test_detect_rust_edition_resolves_workspace_and_explicit_crates(self):
        with tempfile.TemporaryDirectory(prefix="preflight-ed-") as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["a", "b"]\n[workspace.package]\nedition = "2024"\n',
                encoding="utf-8",
            )
            (root / "a/src").mkdir(parents=True)
            (root / "a/Cargo.toml").write_text(
                '[package]\nname = "a"\nversion = "0.1.0"\nedition.workspace = true\n',
                encoding="utf-8",
            )
            (root / "b/src").mkdir(parents=True)
            (root / "b/Cargo.toml").write_text(
                '[package]\nname = "b"\nversion = "0.1.0"\nedition = "2021"\n',
                encoding="utf-8",
            )
            self.assertEqual(preflight.detect_rust_edition(root, "a/src/lib.rs"), "2024")
            self.assertEqual(preflight.detect_rust_edition(root, "b/src/lib.rs"), "2021")

    @unittest.skipUnless(shutil.which("rustfmt"), "rustfmt binary required")
    def test_check_rustfmt_bytes_accepts_clean_and_rejects_dirty_and_syntax_error(self):
        self.assertIsNone(preflight.check_rustfmt_bytes("src/lib.rs", b"pub fn ok() {}\n", "2021"))
        dirty = preflight.check_rustfmt_bytes("src/lib.rs", b"pub  fn  bad( ){}\n", "2021")
        self.assertIsNotNone(dirty)
        self.assertIn("needs formatting", dirty)
        broken = preflight.check_rustfmt_bytes("src/lib.rs", b"pub fn broken( {\n", "2021")
        self.assertIsNotNone(broken)
        self.assertIn("rustfmt failed", broken)

    def test_static_sonar_guards_flag_wildcard_credential_literal_and_long_function(self):
        # Build synthetic test payload dynamically so static scanners ignore the fixture itself.
        cred_key = "pass" + "word"
        cred_val = "Tr0ub4dor&3-live"
        body_lines = [f"    let _v{i} = {i};" for i in range(105)]
        source = "\n".join([
            "pub use crate::ports::*;",
            "pub fn too_long() {",
            f'    let {cred_key} = "{cred_val}";',
            *body_lines,
            "}",
        ])
        violations = preflight.check_static_sonar_guards(
            "crates/example/src/lib.rs", source, [(1, 120)], max_fn_lines=100
        )
        self.assertTrue(any("sonar:S2208" in v for v in violations), violations)
        self.assertTrue(any("sonar:S2068" in v for v in violations), violations)
        self.assertTrue(any("rust-fn-length" in v for v in violations), violations)

    def test_static_sonar_guards_allow_wildcard_in_cfg_test_and_prelude(self):
        source = "\n".join([
            "use crate::prelude::*;",
            "pub fn short() {}",
            "#[cfg(test)]",
            "mod tests {",
            "    use super::*;",
            "}",
        ])
        violations = preflight.check_static_sonar_guards(
            "crates/example/src/lib.rs", source, [(1, 6)], max_fn_lines=100
        )
        self.assertEqual(violations, [])

    def test_scoped_clippy_command_mirrors_cargo_config_aliases(self):
        prod, tests = preflight.load_ci_clippy_aliases(ROOT)
        scoped_prod = preflight.build_scoped_clippy_command(prod, ["hive-http", "iam-http"])
        scoped_tests = preflight.build_scoped_clippy_command(tests, ["hive-http"])
        self.assertNotIn("--workspace", scoped_prod)
        self.assertIn("-p", scoped_prod)
        self.assertIn("hive-http", scoped_prod)
        self.assertIn("clippy::unwrap_used", scoped_prod)
        self.assertIn("-A", scoped_tests)

    def test_parse_clippy_json_issues_filters_warnings_to_touched_files(self):
        records = [
            json.dumps({
                "reason": "compiler-message",
                "manifest_path": str(ROOT / "crates/readiness/Cargo.toml"),
                "message": {
                    "level": "warning",
                    "code": {"code": "clippy::needless_return"},
                    "message": "unneeded return",
                    "spans": [{"file_name": "crates/readiness/src/lib.rs", "line_start": 5, "is_primary": True}],
                },
            }),
            json.dumps({
                "reason": "compiler-message",
                "manifest_path": str(ROOT / "crates/readiness/Cargo.toml"),
                "message": {
                    "level": "warning",
                    "code": {"code": "clippy::needless_return"},
                    "message": "untouched file warning",
                    "spans": [{"file_name": "crates/readiness/src/http.rs", "line_start": 9, "is_primary": True}],
                },
            }),
        ]
        hits = preflight.parse_clippy_json_issues(
            "\n".join(records), ROOT, {"crates/readiness/src/lib.rs"}
        )
        self.assertEqual(len(hits), 1)
        self.assertEqual(hits[0]["file"], "crates/readiness/src/lib.rs")
        self.assertEqual(hits[0]["code"], "clippy::needless_return")

    def test_evaluate_lcov_diff_gate_enforces_threshold(self):
        lcov = "\n".join([
            f"SF:{(ROOT / 'crates/readiness/src/lib.rs').as_posix()}",
            "DA:10,1",
            "DA:11,1",
            "DA:12,0",
            "end_of_record",
        ])
        ok, pct, covered, instrumented, _ = preflight.evaluate_lcov_diff_gate(
            lcov, {"crates/readiness/src/lib.rs": [(10, 12)]}, ROOT, min_percent=90.0
        )
        self.assertFalse(ok)
        self.assertEqual((covered, instrumented), (2, 3))
        self.assertLess(pct, 90.0)

        ok2, pct2, covered2, instrumented2, _ = preflight.evaluate_lcov_diff_gate(
            lcov, {"crates/readiness/src/lib.rs": [(10, 11)]}, ROOT, min_percent=90.0
        )
        self.assertTrue(ok2)
        self.assertEqual((covered2, instrumented2), (2, 2))
        self.assertAlmostEqual(pct2, 100.0)

    @unittest.skipUnless(shutil.which("rustfmt"), "rustfmt binary required")
    def test_staged_rustfmt_checks_index_content_not_unstaged_repair(self):
        with tempfile.TemporaryDirectory(prefix="preflight-stage-") as tmp:
            root = Path(tmp)
            env = {k: v for k, v in dict(__import__("os").environ).items() if not k.startswith("GIT_")}
            subprocess.run(["git", "init", "-q"], cwd=root, env=env, check=True)
            (root / "Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n',
                encoding="utf-8",
            )
            (root / "src").mkdir()
            rs = root / "src/lib.rs"
            rs.write_text("pub  fn  bad( ){}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, env=env, check=True)
            # Repair only in working tree; staged index must still fail.
            rs.write_text("pub fn bad() {}\n", encoding="utf-8")
            failures = preflight.check_staged_rustfmt(root)
            self.assertEqual(len(failures), 1)
            subprocess.run(["git", "add", "src/lib.rs"], cwd=root, env=env, check=True)
            self.assertEqual(preflight.check_staged_rustfmt(root), [])

    def test_k6_protocol_guards_trigger_selectively_on_auth_and_k6_changes(self):
        for triggering in (
            ["ops/tests/k6/lib/browser-session.js"],
            ["workers/ext-authz/src/browser.rs"],
            ["crates/browser-session-proof/src/lib.rs"],
            ["services/IAMRusty/http/src/handlers/browser.rs"],
        ):
            with self.subTest(paths=triggering):
                self.assertTrue(preflight.should_run_k6_protocol_guards(triggering))
        for unrelated in (
            ["services/Hive/domain/src/lib.rs"],
            ["services/Manifesto/http/src/lib.rs"],
            ["docs/README.md"],
        ):
            with self.subTest(paths=unrelated):
                self.assertFalse(preflight.should_run_k6_protocol_guards(unrelated))
        node_tests = preflight.discover_k6_node_tests(ROOT)
        self.assertTrue(any(p.endswith("browser-link.test.mjs") for p in node_tests))
        self.assertTrue(any(p.endswith("browser-oauth.test.mjs") for p in node_tests))

    def test_tenant_vault_proof_triggers_on_vault_rls_and_migration_changes(self):
        for triggering in (
            ["crates/tenant-vault/src/lib.rs"],
            ["crates/tenant-vault/verus/non_interference.rs"],
            ["ops/ci/tenant_vault_proof.py"],
            ["ops/deploy/security/postgres-rls-roles.sql"],
            ["services/Manifesto/migration/src/m20261226_000001_tenant_rls_policies.rs"],
            ["services/Manifesto/migration/src/m20261228_000001_harden_project_owner_scope.rs"],
        ):
            with self.subTest(paths=triggering):
                self.assertTrue(preflight.should_run_tenant_vault_proof(triggering))
        for unrelated in (
            ["web/src/main.tsx"],
            ["docs/README.md"],
            ["services/IAMRusty/http/src/rate_limit.rs"],
        ):
            with self.subTest(paths=unrelated):
                self.assertFalse(preflight.should_run_tenant_vault_proof(unrelated))


if __name__ == "__main__":
    unittest.main()
