"""Regression tests for advisory service scope and changed-code evidence."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_ci_pipeline import fixture_metadata
import clippy_regressions as clippy_delta
import pr_scope as scope


class ServiceScopeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.data = fixture_metadata(self.root)

    def dependency(self, consumer, producer, kind=None):
        packages = {item["name"]: item for item in self.data["packages"]}
        packages[consumer]["dependencies"].append({
            "path": str(Path(packages[producer]["manifest_path"]).parent), "kind": kind,
        })

    def test_cargo_build_edges_not_runtime_or_dev_edges_expand_builds(self):
        self.dependency("oodhive-monolith", "telegraph-domain")
        self.dependency("hive-service", "telegraph-domain", "dev")
        plan = scope.shadow_plan(
            ["services/Telegraph/telegraph-domain/src/lib.rs"], self.data, self.root
        )
        self.assertEqual(set(plan["build"]), {"telegraph", "monolith"})
        self.assertEqual(set(plan["integration"]), {"telegraph", "hive"})
        self.assertNotIn("sentinel-sync", plan["integration"])
        self.assertIn("Conservative runtime dependency on telegraph",
                      plan["runtime_advisory"]["sentinel-sync"])

    def test_fixture_rust_change_only_selects_own_integration_lane(self):
        plan = scope.shadow_plan(
            ["services/Telegraph/telegraph-service/tests/fixtures/data.rs"], self.data, self.root
        )
        self.assertEqual(plan["build"], {})
        self.assertEqual(set(plan["integration"]), {"telegraph"})

    def test_unknown_global_and_unmapped_inputs_default_to_full(self):
        for paths in (None, [], ["Cargo.lock"], ["unexpected/file.rs"],
                      ["services/Hive/hive-service/config/default.toml"],
                      ["crates/iam-events/src/lib.rs"], ["rustycog"]):
            with self.subTest(paths=paths):
                self.assertTrue(scope.shadow_plan(paths, self.data, self.root)["full"])

    def test_docs_only_keep_build_and_integration_lists_empty(self):
        plan = scope.shadow_plan(["docs/guide.md"], self.data, self.root)
        self.assertEqual(plan, {"full": False, "web": False, "build": {}, "integration": {}})

    def test_changes_in_two_owners_are_unioned(self):
        plan = scope.shadow_plan(
            ["services/Telegraph/telegraph-service/src/old.rs",
             "services/Hive/hive-service/src/new.rs"], self.data, self.root,
        )
        self.assertEqual(set(plan["build"]), {"telegraph", "hive"})

    def test_execution_scope_enables_verified_hybrid_changes_and_prunes_non_producer_builds(self):
        source = "services/Telegraph/telegraph-service/src/lib.rs"
        iam_source = "services/IAMRusty/iam-service/src/lib.rs"
        iam_sql = "services/IAMRusty/iam-migration/src/m20261220_init.sql"
        fixture = "services/Telegraph/telegraph-service/tests/fixtures/data.rs"
        with patch.object(scope, "git", return_value=b"100644 blob sha\tfile\0"):
            plan = scope.service_scope([fixture], "base", "merge", self.data, self.root)
            self.assertEqual(plan["mode"], "services")
            self.assertFalse(plan["web"])
            self.assertFalse(any(plan["build"].values()))
            self.assertEqual(plan["coverage"], ["telegraph"])

            # Telegraph is not a standalone k6 bundle producer (monolith builds it when needed).
            plan = scope.service_scope([source, "docs/guides/notes.md"], "base", "merge", self.data, self.root)
            self.assertEqual(plan["mode"], "services")
            self.assertEqual({k for k, v in plan["build"].items() if v}, set())
            self.assertEqual(plan["coverage"], ["telegraph"])

            # IAMRusty + SQL migration + Web source stays selective and enables Web smoke + build-iam only.
            plan = scope.service_scope(
                [iam_source, iam_sql, "web/src/main.tsx"], "base", "merge", self.data, self.root
            )
            self.assertEqual(plan["mode"], "services")
            self.assertTrue(plan["web"])
            self.assertEqual({k for k, v in plan["build"].items() if v}, {"iam"})
            self.assertEqual(plan["coverage"], ["iam"])

            # Web-only PR runs Web smoke + lightweight readiness anchor instead of all 9 Rust services.
            plan = scope.service_scope(["web/src/main.tsx"], "base", "merge", self.data, self.root)
            self.assertEqual(plan["mode"], "services")
            self.assertTrue(plan["web"])
            self.assertFalse(any(plan["build"].values()))
            self.assertEqual(plan["coverage"], ["readiness"])

            for paths in (None, [source, "Cargo.lock"], ["crates/readiness/src/lib.rs"],
                          ["web/package-lock.json"], [source, "AGENTS.md"],
                          ["runtime/web/src/main.rs"], ["unclassified.rs"]):
                with self.subTest(paths=paths):
                    full_plan = scope.service_scope(paths, "base", "merge", self.data, self.root)
                    self.assertTrue(full_plan["full"])
                    self.assertEqual({k for k, v in full_plan["build"].items() if v},
                                     set(scope.K6_PRODUCER_BUILDS))
        with patch.object(scope, "git", side_effect=[b"100644 blob sha\tfile\0", b"120000 blob "]):
            self.assertTrue(scope.service_scope([source], "base", "merge", self.data, self.root)["full"])


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.ranges = {"src/lib.rs": [(2, 4)]}

    def test_docs_fast_path_accepts_regular_markdown_at_any_depth(self):
        guide = "docs/guides/ci-cache-and-service-lanes.md"
        with patch.object(scope, "git", return_value=b"100644 blob sha\tfile\0"):
            self.assertTrue(scope.docs_only([
                guide, "README.md", "docs/fixtures/nested/README.MD",
                "services/Telegraph/README.md", "obsidian/AI FOR ALL/tasks/story-021.md",
                "obsidian/AI FOR ALL/.manifest.json",
                "obsidian/AI FOR ALL/projects/aiforall/map.canvas",
                "obsidian/AI FOR ALL/_sources/session/inventory.json",
            ], "base", "merge", self.root))
            for paths in ([], [guide, "Cargo.lock"], ["docs/guides/example.rs"],
                          ["docs/guides/example.md.bak"], [".github/workflows/ci.yml"],
                          ["extensions/verifier-mv3/manifest.json"]):
                with self.subTest(paths=paths):
                    self.assertFalse(scope.docs_only(paths, "base", "merge", self.root))

    def test_docs_fast_path_does_not_skip_agent_instruction_changes(self):
        instruction_paths = (
            "AGENTS.md", "web/agents.MD", ".opencode/agents/product-designer.md",
            ".agents/skills/design/references/method.md", ".cursor/commands/design.md",
            ".claude/skills/design/SKILL.md", ".github/copilot-instructions.md",
            ".github/agents/design.md", ".github/instructions/web.md",
            ".github/prompts/design.md", "CLAUDE.md", "web/GEMINI.md",
            "obsidian/AI FOR ALL/AGENTS.md", "obsidian/AI FOR ALL/.cursor/rule.md",
        )
        with patch.object(scope, "git", return_value=b"100644 blob sha\tfile\0"):
            for path in instruction_paths:
                with self.subTest(path=path):
                    self.assertFalse(scope.docs_only(
                        ["DESIGN.md", path], "base", "merge", self.root))
            self.assertTrue(scope.docs_only(["PRODUCT.md", "DESIGN.md"], "base", "merge", self.root))

    def test_docs_fast_path_requires_regular_blobs_in_both_trees(self):
        guide = "docs/guides/ci-cache-and-service-lanes.md"
        for mode in (b"120000 blob ", b"100755 blob ", b"160000 commit "):
            normal = b"100644 blob sha\tfile\0"
            for entries in ([normal, mode], [mode, normal], [b"", mode]):
                with self.subTest(entries=entries), patch.object(scope, "git", side_effect=entries):
                    self.assertFalse(scope.docs_only([guide], "base", "merge", self.root))
        with patch.object(scope, "git", side_effect=[b"100644 blob sha\tfile\0", b""]):
            self.assertTrue(scope.docs_only([guide], "base", "merge", self.root))
        with patch.object(scope, "git", return_value=b""):
            self.assertFalse(scope.docs_only([guide], "base", "merge", self.root))

    def test_lcov_counts_zero_and_unknown_separately(self):
        report = [
            f"SF:{(self.root / 'src/lib.rs').as_posix()}\n", "DA:1,200\n",
            "DA:2,0\n", "DA:3,1\n", "end_of_record\n",
            "SF:src/lib.rs\n", "DA:3,0\n", "end_of_record\n",
            "SF:src/foreign.rs\n", "DA:4,99\n", "end_of_record\n",
        ]
        self.assertEqual(scope.patch_coverage(report, self.ranges, self.root), {
            "src/lib.rs": {"instrumented": 2, "covered": 1, "unmapped": 1},
        })

    def test_clippy_import_only_retains_warnings_with_a_changed_primary_span(self):
        source = self.root / "src/lib.rs"
        source.parent.mkdir()
        source.touch()
        external = self.root.parent / "external.rs"

        def warning(path, start, end, *, primary=True, code="clippy::fixture"):
            return json.dumps({
                "reason": "compiler-message", "message": {
                    "level": "warning", "code": {"code": code},
                    "spans": [{"file_name": str(path), "line_start": start,
                               "line_end": end, "is_primary": primary}],
                },
            }) + "\n"

        wanted = warning(source, 1, 2)
        lines = [wanted, warning("src/lib.rs", 5, 5), warning("src/lib.rs", 3, 3, primary=False),
                 warning(external, 3, 3), warning("src/lib.rs", 3, 3, code="unused_variables"),
                 '{"reason":"build-finished","success":true}\n']
        self.assertEqual(list(scope.filter_clippy(lines, self.ranges, self.root)), [wanted])

    def test_clippy_gate_rejects_a_new_warning_in_an_untouched_file(self):
        self.git("init", "-b", "master")
        (self.root / "consumer.rs").write_text("fn consumer() {}\n", encoding="utf-8")
        provider = self.root / "provider.rs"
        provider.write_text("fn provider() {}\n", encoding="utf-8")
        base = self.commit("base")
        self.git("switch", "-c", "topic")
        provider.write_text("fn provider() -> u8 { 1 }\n", encoding="utf-8")
        head = self.commit("change provider")
        self.git("switch", "master")
        self.git("merge", "--no-ff", "--no-edit", head)
        tested = self.git("rev-parse", "HEAD")
        baseline = self.root / "baseline"
        self.git("worktree", "add", "--detach", str(baseline), base)

        warning = self.warning("consumer.rs", 1)
        ranges = scope.changed_rust_ranges(base, tested, ["provider.rs"], self.root)
        self.assertEqual(list(scope.filter_clippy([warning], ranges, self.root)), [])
        before = baseline / "target/sonar"
        after = self.root / "target/sonar"
        self.write_clippy(before)
        self.write_clippy(after, warning)

        args = ["clippy_regressions", "--base", base, "--head", head, "--tested", tested,
                "--base-checkout", str(baseline), "--tested-report", str(after)]
        with patch.object(sys, "argv", args), patch.object(clippy_delta, "ROOT", self.root):
            with patch.object(clippy_delta, "summary") as summary, patch("builtins.print") as output:
                self.assertEqual(clippy_delta.main(), 1)
            self.assertIn("1 warning", summary.call_args.args[0])
            self.assertIn("consumer.rs", output.call_args.args[0])

            self.write_clippy(before, warning)
            with patch.object(clippy_delta, "summary"):
                self.assertEqual(clippy_delta.main(), 0)

            (before / "clippy-tests.jsonl").write_text(warning, encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "terminal Clippy"):
                clippy_delta.main()

    def test_clippy_gate_matches_shifted_renamed_sites_but_counts_new_ones(self):
        old = "old.rs"
        new = "renamed.rs"
        for path in (old, new):
            (self.root / path).touch()
        baseline = clippy_delta.warnings(
            self.warning(old, 1).encode(), self.root, {old}, {old: new},
        )
        moved = self.warning(new, 10)
        expected = clippy_delta.warnings((moved + moved).encode(), self.root, {new})
        self.assertEqual(list(clippy_delta.introduced_warnings(baseline, expected)), [])
        extra = clippy_delta.warnings((moved + self.warning(new, 12)).encode(), self.root, {new})
        self.assertEqual([item["line"] for item in clippy_delta.introduced_warnings(baseline, extra)], [12])

    @staticmethod
    def warning(path, line):
        return json.dumps({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "code": {"code": "clippy::fixture"},
                "message": "fixture warning",
                "spans": [{
                    "file_name": path, "line_start": line, "line_end": line,
                    "column_start": 1, "column_end": 4, "is_primary": True,
                    "text": [{"text": "fn consumer() {}"}],
                }],
            },
        }) + "\n"

    @staticmethod
    def write_clippy(directory, warning=""):
        directory.mkdir(parents=True, exist_ok=True)
        lane = (warning + '{"reason":"build-finished","success":true}\n').encode()
        for name in ("clippy-production.jsonl", "clippy-tests.jsonl"):
            (directory / name).write_bytes(lane)
        (directory / "clippy.json").write_bytes(lane * 2)

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "core.autocrlf=false", "-c", "user.name=CI Test",
             "-c", "user.email=ci@example.invalid", "-c", "commit.gpgsign=false",
             "-c", f"core.hooksPath={self.root / 'no-hooks'}", *args],
            cwd=self.root, text=True,
        ).strip()

    def commit(self, message):
        self.git("add", "--all")
        self.git("commit", "-m", message)
        return self.git("rev-parse", "HEAD")

    def test_markdown_rename_qualifies_but_renaming_code_to_markdown_does_not(self):
        self.git("init", "-b", "master")
        (self.root / "notes.md").write_text("# Notes\n", encoding="utf-8")
        (self.root / "code.rs").write_text("fn example() {}\n", encoding="utf-8")
        base = self.commit("base")
        self.git("mv", "notes.md", "notes [2].md")
        markdown = self.commit("rename Markdown")
        paths = scope.changed_paths(base, markdown, self.root)
        self.assertCountEqual(paths, ["notes.md", "notes [2].md"])
        self.assertTrue(scope.docs_only(paths, base, markdown, self.root))
        self.git("mv", "code.rs", "code.md")
        mixed = self.commit("rename code")
        paths = scope.changed_paths(base, mixed, self.root)
        self.assertIn("code.rs", paths)
        self.assertFalse(scope.docs_only(paths, base, mixed, self.root))

    def test_exact_merge_tree_and_added_line_ranges(self):
        self.git("init", "-b", "master")
        file = self.root / "code[1].rs"
        old = self.root / "removed.rs"
        file.write_text("a\nb\nc\nd\n", encoding="utf-8")
        old.write_text("only\n", encoding="utf-8")
        base = self.commit("base")
        self.git("switch", "-c", "topic")
        file.write_text("a\nB\nc\n", encoding="utf-8")
        old.unlink()
        head = self.commit("topic")
        self.git("switch", "master")
        self.git("merge", "--no-ff", "--no-edit", head)
        tested = self.git("rev-parse", "HEAD")
        paths = scope.pr_paths(base, head, tested, self.root)
        self.assertCountEqual(paths, ["code[1].rs", "removed.rs"])
        self.assertEqual(scope.changed_rust_ranges(base, tested, paths, self.root),
                         {"code[1].rs": [(2, 2)]})
        with self.assertRaisesRegex(ValueError, "merge parents"):
            scope.pr_paths(head, base, tested, self.root)

    def moved_base_merge(self):
        self.git("init", "-b", "master")
        (self.root / "base.rs").write_text("base\n", encoding="utf-8")
        (self.root / "topic.rs").write_text("topic\n", encoding="utf-8")
        base = self.commit("declared base")
        self.git("switch", "-c", "topic")
        (self.root / "topic.rs").write_text("topic changed\n", encoding="utf-8")
        head = self.commit("topic change")
        self.git("switch", "master")
        (self.root / "base.rs").write_text("base advanced\n", encoding="utf-8")
        moved = self.commit("base advances after the PR was opened")
        self.git("merge", "--no-ff", "--no-edit", head)
        tested = self.git("rev-parse", "HEAD")
        return base, head, moved, tested

    def test_pr_paths_accepts_a_moved_base_branch(self):
        base, head, moved, tested = self.moved_base_merge()
        self.assertEqual(
            self.git("rev-list", "--parents", "-n", "1", tested).split(),
            [tested, moved, head],
        )
        paths = scope.pr_paths(base, head, tested, self.root)
        self.assertCountEqual(paths, ["topic.rs"])
        self.git("switch", "--detach", moved)
        with self.assertRaisesRegex(ValueError, "merge parents"):
            scope.pr_paths(base, head, tested, self.root)
        self.git("switch", "--orphan", "unrelated")
        self.git("read-tree", "--empty")
        for name in ("base.rs", "topic.rs"):
            (self.root / name).unlink(missing_ok=True)
        (self.root / "foreign.rs").write_text("foreign\n", encoding="utf-8")
        self.commit("unrelated root")
        self.git("merge", "--allow-unrelated-histories", "--no-ff", "--no-edit", head)
        forged = self.git("rev-parse", "HEAD")
        with self.assertRaisesRegex(ValueError, "merge parents"):
            scope.pr_paths(base, head, forged, self.root)

    def test_pr_paths_rejects_head_already_contained_in_moved_base(self):
        self.git("init", "-b", "master")
        (self.root / "topic.rs").write_text("topic\n", encoding="utf-8")
        base = self.commit("declared base")
        self.git("switch", "-c", "topic")
        (self.root / "topic.rs").write_text("topic changed\n", encoding="utf-8")
        head = self.commit("topic change")
        self.git("switch", "master")
        self.git("merge", "--no-ff", "--no-edit", head)
        moved = self.git("rev-parse", "HEAD")
        tree = self.git("rev-parse", f"{moved}^{{tree}}")
        forged = self.git("commit-tree", tree, "-p", moved, "-p", head, "-m", "already merged")
        self.git("switch", "--detach", forged)
        with self.assertRaisesRegex(ValueError, "merge parents"):
            scope.pr_paths(base, head, forged, self.root)

    def test_pr_paths_scope_is_relative_to_the_effective_base(self):
        self.git("init", "-b", "master")
        (self.root / "reverted.rs").write_text("0\n", encoding="utf-8")
        (self.root / "other.rs").write_text("a\n", encoding="utf-8")
        base = self.commit("declared base")
        self.git("switch", "-c", "topic")
        self.git("switch", "master")
        (self.root / "reverted.rs").write_text("1\n", encoding="utf-8")
        advanced_once = self.commit("base advances once")
        self.git("switch", "topic")
        self.git("merge", "--no-ff", "--no-edit", advanced_once)
        (self.root / "reverted.rs").write_text("0\n", encoding="utf-8")
        (self.root / "other.rs").write_text("topic\n", encoding="utf-8")
        head = self.commit("topic reverts the file to its declared-base value")
        self.git("switch", "master")
        (self.root / "base2.rs").write_text("b2\n", encoding="utf-8")
        moved = self.commit("base advances again without touching the file")
        self.assertEqual(
            self.git("rev-list", "--parents", "-n", "1", moved).split()[0], moved,
        )
        self.git("merge", "--no-ff", "--no-edit", head)
        tested = self.git("rev-parse", "HEAD")
        self.assertEqual(
            self.git("rev-list", "--parents", "-n", "1", tested).split(),
            [tested, moved, head],
        )
        # Relative to the declared base the reverted file looks untouched, but
        # relative to the effective first parent the PR does change it. The
        # scope must therefore be computed from the effective base: it neither
        # omits reverted.rs nor includes base-only base2.rs.
        self.assertCountEqual(
            scope.pr_paths(base, head, tested, self.root),
            ["other.rs", "reverted.rs"],
        )

    def test_pr_paths_in_shallow_checkout_needs_fetched_histories(self):
        base, head, moved, tested = self.moved_base_merge()
        clone = self.root / "clone"
        subprocess.run(
            ["git", "clone", "--depth", "2", "--branch", "master",
             self.root.as_uri(), str(clone)],
            check=True, capture_output=True, text=True,
        )

        def clone_git(*args):
            return subprocess.check_output(
                ["git", *args], cwd=clone, text=True,
            ).strip()

        self.assertEqual(clone_git("rev-parse", "HEAD"), tested)
        with self.assertRaisesRegex(ValueError, "merge parents"):
            scope.pr_paths(base, head, tested, clone)
        clone_git("fetch", "--unshallow", "origin")
        self.assertCountEqual(scope.pr_paths(base, head, tested, clone), ["topic.rs"])


if __name__ == "__main__":
    unittest.main()
