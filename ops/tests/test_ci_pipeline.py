"""CI DAG, cache provenance, selection, partitions and report refusal regressions."""

import copy
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch
from urllib.error import HTTPError

import yaml

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))
import pipeline as p
import compiler_cache as cache
import reports
import build


IDENTITY = {"GITHUB_SHA": "a" * 40, "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1"}


def sonar_match(path, pattern):
    regex = re.escape(pattern).replace(r"\*\*/", "\x00").replace(r"\*\*", "\x01")
    regex = regex.replace(r"\*", "[^/]*").replace(r"\?", "[^/]")
    regex = regex.replace("\x00", "(?:.*/)?").replace("\x01", ".*")
    return re.fullmatch(regex, path) is not None


def fixture_metadata(root):
    packages = []
    for group, (prefix, _) in p.GROUPS.items():
        names = p.INVENTORY["packages"][group]
        for name in names:
            packages.append({
                "name": name,
                "manifest_path": str(root / prefix / name / "Cargo.toml"),
                "dependencies": [], "features": {},
                "targets": [
                    {"name": name.replace("-", "_"), "kind": ["lib"], "test": True},
                    {"name": "case_a", "kind": ["test"], "test": True},
                    {"name": "case_b", "kind": ["test"], "test": True},
                    {"name": "live", "kind": ["test"], "test": True, "required-features": ["live"]},
                ],
            })
    telegraph = next(package for package in packages if package["name"] == "telegraph-service")
    telegraph["targets"].extend(
        {"name": name, "kind": ["test"], "test": True}
        for name in ("notification_created_routing_test", "user_email_verified_event_test")
    )
    return {"packages": packages}


class PlannerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "rust-toolchain.toml").write_text('[toolchain]\nchannel="1.99.1"\n')
        self.data = fixture_metadata(self.root)
        environment = patch.dict(os.environ, {"GITHUB_OUTPUT": ""})
        environment.start()
        self.addCleanup(environment.stop)

    def test_registered_inventory_preserves_baseline_not_all_workspace_coverage(self):
        p.validate_inventory(self.data, self.root)
        self.assertEqual(p.coverage_packages(self.data, "lazaret", self.root), [])
        self.assertEqual(set(p.INVENTORY["builds"]), {
            "iam", "telegraph", "hive", "manifesto", "monolith", "sentinel-sync", "ext-authz", "oauth", "work-connect"})
        for group, command_package in (("oauth", "oauth-connect-application"),
                                       ("work-connect", "work-connect-application")):
            self.assertIn(command_package, {item["name"] for item in p.coverage_packages(self.data, group, self.root)})
            self.assertTrue(p.execution_scope("full")["integration"][group])
        self.assertEqual(build.build_arguments("iam")[:2], ["build", "--locked"])

    def test_shared_coverage_runs_the_server_gated_connect_contract(self):
        contract = next(pkg for pkg in self.data["packages"] if pkg["name"] == "idp-connect-contract")
        contract["targets"].append({"name": "v2_contract", "kind": ["test"], "test": True})
        reference = next(pkg for pkg in self.data["packages"] if pkg["name"] == "apparatus-reference-kv")
        reference["dependencies"].append({"name": "apparatus-contracts"})
        commands = p.coverage_commands(self.data, "shared", "tests", 0, self.root)
        selected = [cmd for cmd in commands if "v2_contract" in cmd]
        self.assertEqual(len(selected), 1)
        command = selected[0]
        self.assertEqual(command[command.index("--package") + 1], contract["name"])
        # Without the feature, Cargo can report success with zero v2 tests.
        self.assertEqual(command[command.index("--features") + 1], "idp-connect-contract/server")
        for cmd in commands:
            if "v2_contract" not in cmd:
                self.assertFalse(any("idp-connect-contract/server" in arg for arg in cmd))
            if reference["name"] in cmd:
                self.assertEqual(cmd[cmd.index("--features") + 1], "apparatus-contracts/test-harness")
        unit, = p.coverage_commands(self.data, "shared", "unit", 0, self.root)
        self.assertIn(contract["name"], unit)
        self.assertIn("apparatus-contracts/test-harness", unit[unit.index("--features") + 1].split(","))

    def test_unknown_workspace_package_is_not_silently_omitted(self):
        self.data["packages"].append({
            "name": "unknown", "manifest_path": str(self.root / "new/Cargo.toml")})
        with self.assertRaisesRegex(ValueError, "Unregistered"):
            p.validate_inventory(self.data, self.root)

    def test_new_package_under_known_owner_is_also_rejected(self):
        self.data["packages"].append({
            "name": "new-iam-crate",
            "manifest_path": str(self.root / "services/IAMRusty/new-crate/Cargo.toml")})
        with self.assertRaisesRegex(ValueError, "Unregistered"):
            p.validate_inventory(self.data, self.root)

    def test_master_unknown_shared_manifest_and_submodule_changes_select_everything(self):
        for event, paths in [
            ("push", ["docs/guide.md"]), ("pull_request", ["unknown/file"]),
            ("pull_request", ["crates/iam-events/src/lib.rs"]),
            ("pull_request", ["rustycog"]),
            ("pull_request", ["services/Hive/Cargo.toml"]),
            ("pull_request", ["AGENTS.md"]),
        ]:
            with self.subTest(event=event, paths=paths):
                self.assertEqual(p.selected_groups(paths, self.data, event=event, root=self.root), set(p.GROUPS))

    def test_plain_documentation_pr_can_be_selective_but_not_fixtures(self):
        self.assertEqual(p.selected_groups(["docs/guide.md"], self.data,
                                          event="pull_request", root=self.root), set())
        self.assertEqual(p.selected_groups(["docs/fixture/Cargo.toml"], self.data,
                                          event="pull_request", root=self.root), set(p.GROUPS))

    def test_source_change_includes_runtime_consumers(self):
        groups = p.selected_groups(["services/Telegraph/domain/src/lib.rs"],
                                   self.data, event="pull_request", root=self.root)
        self.assertTrue({"telegraph", "sentinel-sync", "monolith"}.issubset(groups))
        self.assertNotIn("readiness", groups)

    def test_selective_selection_includes_files_reverted_to_declared_base(self):
        repo = self.root / "select-repo"
        repo.mkdir()

        def git(*args):
            return subprocess.check_output(
                ["git", "-c", "core.autocrlf=false", "-c", "user.name=CI Test",
                 "-c", "user.email=ci@example.invalid", "-c", "commit.gpgsign=false", *args],
                cwd=repo, text=True,
            ).strip()

        def commit(message):
            git("add", "--all")
            git("commit", "-m", message)
            return git("rev-parse", "HEAD")

        reverted = repo / "services/Telegraph/telegraph-service/src/reverted.rs"
        other = repo / "services/Hive/hive-service/src/other.rs"
        reverted.parent.mkdir(parents=True)
        other.parent.mkdir(parents=True)
        git("init", "-b", "master")
        reverted.write_text("0\n", encoding="utf-8")
        other.write_text("a\n", encoding="utf-8")
        base = commit("declared base")
        git("switch", "-c", "topic")
        git("switch", "master")
        reverted.write_text("1\n", encoding="utf-8")
        advanced_once = commit("base advances once")
        git("switch", "topic")
        git("merge", "--no-ff", "--no-edit", advanced_once)
        reverted.write_text("0\n", encoding="utf-8")
        other.write_text("topic\n", encoding="utf-8")
        head = commit("topic reverts the file to its declared-base value")
        paths = p.changed_paths(p.merge_base(base, head, root=repo), head, root=repo)
        groups = p.selected_groups(paths, self.data, event="pull_request", root=self.root)
        self.assertIn("telegraph", groups)
        self.assertIn("hive", groups)

    def test_cargo_reverse_dependency_is_included(self):
        producer = next(x for x in self.data["packages"] if x["name"] == "hive-domain")
        consumer = next(x for x in self.data["packages"] if x["name"] == "iam-domain")
        consumer["dependencies"] = [{"path": str(Path(producer["manifest_path"]).parent)}]
        groups = p.selected_groups(["services/Hive/domain/src/lib.rs"],
                                   self.data, event="pull_request", root=self.root)
        self.assertIn("iam", groups)

    def test_whole_targets_are_complete_disjoint_stable_and_live_features_stay_off(self):
        for group in p.INVENTORY["coverage"]:
            targets = p.test_targets(self.data, group, self.root)
            defined = {}
            for pkg_name, target_name in targets:
                defined.setdefault(pkg_name, set()).add(target_name)
            rows = [p.test_partition(targets, group, i) for i in range(p.GROUPS[group][1])]
            flattened = [target for row in rows for target in row]
            self.assertCountEqual(flattened, targets)
            self.assertEqual(len(flattened), len(set(flattened)))
            self.assertFalse(any(name == "live" for _, name in targets))
            for row in p.matrix_for(self.data, group, self.root)["include"]:
                commands = p.coverage_commands(self.data, group, row["lane"], row["shard"], self.root)
                self.assertTrue(commands)
                for command in commands:
                    self.assertNotIn("--tests", command)
                    self.assertIn("--no-report", command)
                    if row["lane"] == "tests":
                        self.assertNotIn("--lib", command)
                if row["lane"] == "tests":
                    executed = []
                    for command in commands:
                        cmd_pkgs = [command[i + 1] for i, v in enumerate(command) if v == "--package"]
                        cmd_tests = [command[i + 1] for i, v in enumerate(command) if v == "--test"]
                        for pkg_name in cmd_pkgs:
                            for test_name in cmd_tests:
                                if test_name in defined.get(pkg_name, ()):
                                    executed.append(f"{pkg_name}|test|{test_name}")
                    self.assertCountEqual(
                        executed, p.target_assignment(self.data, group, "tests", row["shard"], self.root))
        with self.assertRaises(ValueError):
            p.partition([], 2, 2)
        with self.assertRaises(ValueError):
            p.lpt_partition([], 2, 2)

    def test_only_dedicated_provider_binaries_run_opt_in_tests_on_the_provisioned_shard(self):
        for group, binary in (("hive", "organization_custody"), ("iam", "auth_password_authority")):
            service = next(pkg for pkg in self.data["packages"] if pkg["name"] == group + "-service")
            service["targets"].append({"name": binary, "kind": ["test"], "test": True})
            owners = []
            targets = p.test_targets(self.data, group, self.root)
            for row in p.matrix_for(self.data, group, self.root)["include"]:
                shard = row["shard"]
                assigned = row["lane"] == "tests" and (service["name"], binary) in p.test_partition(targets, group, shard)
                self.assertIs(row.get("transit", False), assigned)
                for command in p.coverage_commands(self.data, group, row["lane"], shard, self.root):
                    if binary in command:
                        owners.append(shard)
                        self.assertTrue(assigned)
                        self.assertEqual(command[-4:], ["--test", binary, "--", "--include-ignored"])
                        self.assertEqual(command.count("--test"), 1)
                        self.assertEqual(command.count("--package"), 1)
                        self.assertIn(service["name"], command)
                    else:
                        self.assertNotIn("--include-ignored", command)
            self.assertEqual(len(owners), 1)

    def test_lpt_shards_isolate_heavy_targets_and_balance_loads(self):
        targets = p.test_targets(self.data, "telegraph", self.root)
        rows = [p.test_partition(targets, "telegraph", index) for index in range(4)]
        heavy_a = ("telegraph-service", "notification_created_routing_test")
        heavy_b = ("telegraph-service", "user_email_verified_event_test")
        shard_a = next(i for i, row in enumerate(rows) if heavy_a in row)
        shard_b = next(i for i, row in enumerate(rows) if heavy_b in row)
        self.assertNotEqual(shard_a, shard_b)
        loads = [sum(p.target_weight(item) for item in row) for row in rows]
        self.assertLessEqual(max(loads) - min(loads), 80)
        self.assertEqual(p.matrix_for(self.data, "telegraph", self.root)["include"], [
            {"lane": "unit", "shard": 0},
            *[{"lane": "tests", "shard": index} for index in range(4)],
        ])
        with self.assertRaises(ValueError):
            p.test_partition(targets, "telegraph", 4)

    def test_failed_tests_are_not_masked_by_successful_reporting(self):
        output = self.root / "out/lcov.info"
        calls = []

        def run(command, **kwargs):
            calls.append(command)
            if "report" in command:
                output.write_text("TN:\nSF:source.rs\nDA:1,1\nend_of_record\n")
                return type("Result", (), {"returncode": 0})()
            return type("Result", (), {"returncode": 7})()

        status = p.run_coverage(self.data, "iam", "unit", 0, output, self.root, run,
                                {**IDENTITY, "CI_COVERAGE_SCOPE": "full"})
        self.assertEqual(status, 7)
        receipt = json.loads(output.with_suffix(".json").read_text())
        self.assertEqual(receipt["test_status"], 7)
        self.assertEqual(calls[-1][0:3], ["cargo", "llvm-cov", "report"])
        with self.assertRaisesRegex(ValueError, "stale"):
            p.run_coverage(self.data, "iam", "unit", 0, output, self.root, run,
                           {**IDENTITY, "CI_COVERAGE_SCOPE": "full"})

    def complete_receipts(self, groups=None):
        directory = self.root / "coverage"
        directory.mkdir()
        for group in p.coverage_scope(groups):
            for row in p.matrix_for(self.data, group, self.root)["include"]:
                name = f"lcov-{group}-{row['lane']}-{row['shard']}.info"
                report = directory / name
                report.write_text("TN:\nSF:source.rs\nDA:1,1\nend_of_record\n")
                value = {
                    "schema": "aiforall.ci-coverage/v1", "identity": IDENTITY,
                    "scope": "full" if groups is None else "partial",
                    "inventory_sha256": hashlib.sha256(p.INVENTORY_PATH.read_bytes()).hexdigest(),
                    "toolchain_sha256": hashlib.sha256((self.root / "rust-toolchain.toml").read_bytes()).hexdigest(),
                    "service": group, "lane": row["lane"], "shard": row["shard"],
                    "features": p.FEATURES.get(group, []),
                    "targets": p.target_assignment(self.data, group, row["lane"], row["shard"], self.root),
                    "test_status": 0, "report_status": 0, "report": name,
                    "report_sha256": hashlib.sha256(report.read_bytes()).hexdigest(),
                }
                report.with_suffix(".json").write_text(json.dumps(value))
        return directory

    def test_coverage_requires_complete_compatible_successful_and_disjoint_receipts(self):
        directory = self.complete_receipts()
        self.assertTrue(p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root))
        receipt = next(directory.glob("*.json"))
        original = receipt.read_text()
        for key, value in [
            ("scope", "partial"), ("identity", {**IDENTITY, "GITHUB_RUN_ATTEMPT": "2"}),
            ("targets", []), ("test_status", 1), ("report_status", 1),
            ("report_sha256", "f" * 64), ("report", "../outside.info"),
            ("toolchain_sha256", "f" * 64), ("inventory_sha256", "f" * 64),
        ]:
            changed = json.loads(original)
            changed[key] = value
            receipt.write_text(json.dumps(changed))
            with self.subTest(key=key), self.assertRaises(ValueError):
                p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)
        receipt.write_text(original)
        duplicate = directory / "duplicate.json"
        duplicate.write_text(original)
        with self.assertRaises(ValueError):
            p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)
        duplicate.unlink()
        receipt.unlink()
        with self.assertRaises(ValueError):
            p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)

    def test_failed_telegraph_receipt_names_the_test_failure_not_the_successful_report(self):
        directory = self.complete_receipts()
        receipt = directory / "lcov-telegraph-tests-0.json"
        value = json.loads(receipt.read_text())
        value["test_status"] = 101
        receipt.write_text(json.dumps(value))
        with self.assertRaisesRegex(
                ValueError,
                r"lcov-telegraph-tests-0\.json.*test_status \(test_status=101, report_status=0\)"):
            p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)

    def test_receipt_identity_failure_is_distinguished_from_test_failure(self):
        directory = self.complete_receipts()
        receipt = directory / "lcov-iam-unit-0.json"
        value = json.loads(receipt.read_text())
        value["identity"]["GITHUB_RUN_ATTEMPT"] = "2"
        receipt.write_text(json.dumps(value))
        with self.assertRaisesRegex(ValueError, r"lcov-iam-unit-0\.json.*: identity$"):
            p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)

    def test_partial_rerun_uses_reports_from_each_shards_latest_job(self):
        groups = ["iam"]
        directory = self.complete_receipts(groups)
        jobs = []
        current = {**IDENTITY, "GITHUB_RUN_ATTEMPT": "2"}
        for path in sorted(directory.glob("*.json")):
            receipt = json.loads(path.read_text())
            attempt = 2 if receipt["lane"] == "unit" else 1
            name = f"Coverage (IAMRusty) / iam / {receipt['lane']} / {receipt['shard']}"
            jobs.append(dict(name=name, run_attempt=attempt, run_id=int(IDENTITY["GITHUB_RUN_ID"]),
                             status="completed", conclusion="success", runner_id=attempt,
                             created_at=f"2026-12-11T09:00:0{attempt}Z",
                             started_at=f"2026-12-11T09:00:0{attempt}Z",
                             completed_at=f"2026-12-11T09:00:1{attempt}Z"))
            artifact = directory / f"{path.stem}-a{attempt}"
            artifact.mkdir()
            receipt["identity"] = {**IDENTITY, "GITHUB_RUN_ATTEMPT": str(attempt)}
            (artifact / path.name).write_text(json.dumps(receipt))
            report = path.with_suffix(".info")
            report.rename(artifact / report.name)
            path.unlink()
        output = self.root / "rerun"
        self.assertEqual(p.aggregate_coverage(self.data, directory, output, identity=current, root=self.root,
                                               run=self.merge_tracefiles, pr_groups=groups,
                                               job_pages=[{"jobs": jobs}]), 0)
        summary = p.verify_merged_coverage(output / "pr", identity=current, root=self.root, pr_groups=groups)
        self.assertEqual({row["lane"]: row["producer_attempt"] for row in summary["partitions"]},
                         {"tests": 1, "unit": 2})

        inherited = next(directory.glob("*-a1/*.json"))
        original = inherited.read_text()
        foreign = json.loads(original)
        foreign["identity"]["GITHUB_SHA"] = "f" * 40
        inherited.write_text(json.dumps(foreign))
        with self.assertRaisesRegex(ValueError, "identity"):
            p.aggregate_coverage(self.data, directory, self.root / "foreign", identity=current, root=self.root,
                                 run=self.merge_tracefiles, pr_groups=groups, job_pages=[{"jobs": jobs}])
        inherited.write_text(original)

        older = next(job for job in jobs if job["run_attempt"] == 1)
        older["conclusion"] = "failure"
        with self.assertRaisesRegex(ValueError, "Cannot inherit unsuccessful coverage job"):
            p.aggregate_coverage(self.data, directory, self.root / "failed", identity=current, root=self.root,
                                 run=self.merge_tracefiles, pr_groups=groups, job_pages=[{"jobs": jobs}])
        older["conclusion"] = "success"
        copied = {**older, "run_attempt": 2, "created_at": "2026-12-11T09:05:00Z"}
        self.assertEqual(p.aggregate_coverage(self.data, directory, self.root / "copied", identity=current,
                                               root=self.root, run=self.merge_tracefiles, pr_groups=groups,
                                               job_pages=[{"jobs": [copied]}, {"jobs": jobs}]), 0)
        copied["runner_id"] = 99
        with self.assertRaisesRegex(ValueError, "Cannot identify original execution"):
            p.aggregate_coverage(self.data, directory, self.root / "mismatched", identity=current, root=self.root,
                                 run=self.merge_tracefiles, pr_groups=groups, job_pages=[{"jobs": [copied, *jobs]}])
        jobs.append({**older, "run_attempt": 2, "conclusion": "failure"})
        with self.assertRaisesRegex(ValueError, "Missing or incomplete coverage artifact.*-a2"):
            p.aggregate_coverage(self.data, directory, self.root / "missing", identity=current, root=self.root,
                                 run=self.merge_tracefiles, pr_groups=groups, job_pages=[{"jobs": jobs}])

    def merge_tracefiles(self, command, **kwargs):
        self.assertEqual(command[0], "lcov")
        self.assertTrue(all(Path(command[index + 1]).is_file()
                            for index, value in enumerate(command) if value == "--add-tracefile"))
        Path(command[command.index("--output-file") + 1]).write_text(
            "TN:\nSF:source.rs\nDA:1,1\nend_of_record\n")
        return type("Result", (), {"returncode": 0})()

    def test_only_complete_selected_receipts_qualify_partial_pr_coverage(self):
        groups = ["telegraph"]
        directory = self.complete_receipts(groups)
        output = self.root / "merged"
        runner = Mock(side_effect=self.merge_tracefiles)
        self.assertEqual(p.aggregate_coverage(
            self.data, directory, output, identity=IDENTITY,
            root=self.root, run=runner, pr_groups=groups,
        ), 0)
        self.assertFalse((output / "authoritative").exists())
        value = p.verify_merged_coverage(output / "pr", identity=IDENTITY,
                                         root=self.root, pr_groups=groups)
        self.assertEqual(value["pr_groups"], groups)
        self.assertFalse(value["authoritative"])
        for wrong in (None, ["hive"], ["telegraph", "hive"]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                p.verify_merged_coverage(output / "pr", identity=IDENTITY,
                                         root=self.root, pr_groups=wrong)
        next(directory.glob("*.json")).unlink()
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            p.aggregate_coverage(self.data, directory, self.root / "missing", identity=IDENTITY,
                                 root=self.root, run=runner, pr_groups=groups)
        runner.assert_called_once()

    def test_partial_failed_tests_stay_diagnostic(self):
        groups = ["telegraph"]
        directory = self.complete_receipts(groups)
        receipt = next(directory.glob("*.json"))
        value = json.loads(receipt.read_text())
        value["test_status"] = 101
        receipt.write_text(json.dumps(value))
        output = self.root / "merged"
        self.assertEqual(p.aggregate_coverage(
            self.data, directory, output, identity=IDENTITY,
            root=self.root, run=self.merge_tracefiles, pr_groups=groups,
        ), 0)
        self.assertFalse((output / "pr").exists())
        self.assertTrue((output / "diagnostic" / "coverage-summary.json").is_file())

    def test_failed_test_command_still_merges_diagnostically_without_rewriting_evidence(self):
        directory = self.complete_receipts()
        receipt = directory / "lcov-telegraph-tests-3.json"
        value = json.loads(receipt.read_text())
        value["test_status"] = 101
        receipt.write_text(json.dumps(value))
        original = receipt.read_bytes()
        runner = Mock(side_effect=self.merge_tracefiles)
        output = self.root / "merged"
        self.assertEqual(p.aggregate_coverage(self.data, directory, output, identity=IDENTITY,
                                             root=self.root, run=runner), 0)
        runner.assert_called_once()
        self.assertEqual(receipt.read_bytes(), original)
        self.assertFalse((output / "authoritative").exists())
        summary = json.loads((output / "diagnostic/coverage-summary.json").read_text())
        self.assertFalse(summary["authoritative"])
        self.assertTrue(summary["reports_complete"])
        self.assertFalse(summary["all_test_commands_succeeded"])
        self.assertEqual(summary["execution_completeness"], "unproven")
        self.assertEqual(summary["failed_partitions"], [
            dict(service="telegraph", lane="tests", shard=3, test_status=101, report_status=0)])
        with self.assertRaises(ValueError):
            p.verify_merged_coverage(output / "diagnostic", identity=IDENTITY, root=self.root)
        with self.assertRaisesRegex(ValueError, "test_status"):
            p.validate_reports(self.data, directory, identity=IDENTITY, root=self.root)

    def test_successful_complete_merge_publishes_and_verifies_authoritative_coverage(self):
        directory = self.complete_receipts()
        output = self.root / "merged"
        self.assertEqual(p.aggregate_coverage(self.data, directory, output, identity=IDENTITY,
                                             root=self.root, run=self.merge_tracefiles), 0)
        canonical = output / "authoritative"
        summary = p.verify_merged_coverage(canonical, identity=IDENTITY, root=self.root)
        self.assertTrue(summary["authoritative"])
        self.assertEqual(summary["failed_partitions"], [])
        self.assertEqual((canonical / "lcov.info").read_bytes(),
                         (output / "diagnostic/diagnostic-lcov.info").read_bytes())
        manifest = canonical / "coverage-summary.json"
        original = manifest.read_text()
        for field, changed in (
            ("authoritative", False), ("authoritative", 1),
            ("identity", {**IDENTITY, "GITHUB_RUN_ATTEMPT": "2"}),
            ("report_sha256", "f" * 64), ("expected_partitions", []),
            ("failed_partitions", [{"test_status": 101}]),
        ):
            bad = json.loads(original)
            bad[field] = changed
            manifest.write_text(json.dumps(bad))
            with self.subTest(field=field, changed=changed), self.assertRaises(ValueError):
                p.verify_merged_coverage(canonical, identity=IDENTITY, root=self.root)
        bad = json.loads(original)
        bad["partitions"][0]["test_status"] = 101
        manifest.write_text(json.dumps(bad))
        with self.assertRaisesRegex(ValueError, "unsuccessful"):
            p.verify_merged_coverage(canonical, identity=IDENTITY, root=self.root)

    def test_diagnostic_merge_still_rejects_invalid_outcomes_and_reports_before_running_lcov(self):
        directory = self.complete_receipts()
        receipt = next(directory.glob("*.json"))
        original = receipt.read_text()
        for field, changed in (
            ("report_status", 1), ("report_status", False), ("test_status", False),
            ("test_status", "101"), ("report_sha256", "f" * 64),
            ("identity", {**IDENTITY, "GITHUB_RUN_ID": "999"}),
            ("targets", []),
        ):
            bad = json.loads(original)
            bad[field] = changed
            receipt.write_text(json.dumps(bad))
            runner = Mock()
            with self.subTest(field=field, changed=changed), self.assertRaises(ValueError):
                p.aggregate_coverage(self.data, directory, self.root / "merged",
                                     identity=IDENTITY, root=self.root, run=runner)
            runner.assert_not_called()
        receipt.write_text(original)
        duplicate = directory / "duplicate.json"
        duplicate.write_text(original)
        with self.assertRaises(ValueError):
            p.aggregate_coverage(self.data, directory, self.root / "merged",
                                 identity=IDENTITY, root=self.root, run=Mock())
        duplicate.unlink()
        receipt.unlink()
        with self.assertRaises(ValueError):
            p.aggregate_coverage(self.data, directory, self.root / "merged",
                                 identity=IDENTITY, root=self.root, run=Mock())

    def test_merger_failure_or_missing_output_does_not_publish_qualification(self):
        directory = self.complete_receipts()
        output = self.root / "failed-merge"
        runner = Mock(return_value=type("Result", (), {"returncode": 9})())
        self.assertEqual(p.aggregate_coverage(self.data, directory, output, identity=IDENTITY,
                                             root=self.root, run=runner), 9)
        self.assertFalse((output / "diagnostic/coverage-summary.json").exists())
        self.assertFalse((output / "authoritative").exists())
        with self.assertRaisesRegex(ValueError, "nonempty"):
            p.aggregate_coverage(self.data, directory, self.root / "missing-output",
                                 identity=IDENTITY, root=self.root,
                                 run=Mock(return_value=type("Result", (), {"returncode": 0})()))

    def test_sonar_verification_cli_never_runs_cargo_metadata(self):
        with patch.dict(os.environ, IDENTITY), patch.object(p, "metadata") as metadata, patch.object(
                p, "verify_merged_coverage") as verify:
            self.assertEqual(p.main(["verify-merged", "--directory", str(self.root)]), 0)
            verify.assert_called_once()
            metadata.assert_not_called()

    def test_merge_qualification_output_is_emitted_only_after_successful_aggregation(self):
        directory = self.complete_receipts()
        output_file = self.root / "github-output"
        with patch.dict(os.environ, {"GITHUB_OUTPUT": str(output_file)}):
            failed = Mock(return_value=type("Result", (), {"returncode": 9})())
            self.assertEqual(p.aggregate_coverage(
                self.data, directory, self.root / "failed", identity=IDENTITY,
                root=self.root, run=failed), 9)
            self.assertFalse(output_file.exists())
            receipt = directory / "lcov-telegraph-tests-3.json"
            value = json.loads(receipt.read_text())
            value["test_status"] = 101
            receipt.write_text(json.dumps(value))
            self.assertEqual(p.aggregate_coverage(
                self.data, directory, self.root / "diagnostic-result", identity=IDENTITY,
                root=self.root, run=self.merge_tracefiles), 0)
            self.assertEqual(output_file.read_text(), "authoritative=false\n")
            value["test_status"] = 0
            receipt.write_text(json.dumps(value))
            self.assertEqual(p.aggregate_coverage(
                self.data, directory, self.root / "canonical-result", identity=IDENTITY,
                root=self.root, run=self.merge_tracefiles), 0)
            self.assertEqual(output_file.read_text(), "authoritative=false\nauthoritative=true\n")


class BuildTests(unittest.TestCase):
    def test_all_builds_keep_their_packages_without_precompiling_test_targets(self):
        for service, packages in p.INVENTORY["builds"].items():
            with self.subTest(service=service):
                self.assertEqual(build.build_arguments(service), [
                    "build", "--locked",
                    *[arg for package in packages for arg in ("--package", package)],
                ])

    def test_only_a_successful_build_exports_the_exact_command_for_native_provenance(self):
        with tempfile.TemporaryDirectory() as temporary:
            environment = Path(temporary) / "github-env"
            for status in (101, 0):
                with self.subTest(status=status), patch.dict(os.environ, {"GITHUB_ENV": str(environment)}), \
                        patch.object(sys, "argv", ["build.py", "--service", "iam"]), \
                        patch.object(build.subprocess, "run",
                                     return_value=Mock(returncode=status)) as runner:
                    self.assertEqual(build.main(), status)
                    actual = runner.call_args.args[0]
                    self.assertEqual(actual, ["cargo", *build.build_arguments("iam")])
                    if status:
                        self.assertFalse(environment.exists())
                    else:
                        text = environment.read_text()
                        self.assertTrue(text.startswith("K6_BUILD_ARGS_JSON="))
                        self.assertEqual(json.loads(text.split("=", 1)[1]), actual[1:])
                        self.assertNotIn("--all-targets", text)


class WorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)
        cls.jobs = cls.workflow["jobs"]

    def test_browser_dependencies_use_ubuntu_sources_only_in_the_install_step(self):
        k6 = yaml.load((ROOT / ".github/workflows/k6-e2e.yml").read_text(), Loader=yaml.BaseLoader)
        for job, command in (
            (self.jobs["web-e2e"], "npx --no-install playwright install --with-deps chromium"),
            (self.jobs["web"], "npx --no-install playwright install --with-deps chromium"),
            (k6["jobs"]["e2e"], "sudo apt-get update"),
        ):
            step, = [s for s in job["steps"] if command in s.get("run", "")]
            self.assertEqual(job["runs-on"], "ubuntu-24.04")
            directory = ROOT / step.get("working-directory", ".")
            lines = step["run"].strip().splitlines()
            self.assertTrue(lines[0].startswith("source "), "scope APT before the browser installer")
            self.assertEqual((directory / lines[0].removeprefix("source ")).resolve(), ROOT / "ops/ci/browser-apt.sh")
            self.assertTrue(lines[1].startswith(command))
            self.assertNotIn("continue-on-error", step)
        script = (ROOT / "ops/ci/browser-apt.sh").read_text(encoding="utf-8")
        self.assertIn('Dir::Etc::sourcelist "/etc/apt/sources.list.d/ubuntu.sources";', script)
        self.assertIn('Dir::Etc::sourceparts "-";', script)
        self.assertNotRegex(script.lower(), r"allowunauthenticated|allowinsecurerepositories|trusted=yes|-delete")

    def test_browser_apt_scope_is_removed_on_success_and_failure(self):
        bash = os.environ.get("AIFORALL_BASH") or (shutil.which("bash") if os.name != "nt" else None)
        if not bash:
            self.skipTest("An explicit Git Bash is required on Windows")
        # No external commands, privileged operations or host files. Model
        # only the Ubuntu release and the root-owned temporary fragment.
        script = r"""
        PATH=/no-external-programs
        grep() { [[ $* == '-qx VERSION_CODENAME=noble /etc/os-release' ]]; }
        test() { [[ $* == '-s /etc/apt/sources.list.d/ubuntu.sources' ]]; }
        fragment=/etc/apt/apt.conf.d/99oodhive-browser-12345678
        sudo() {
            case "$*" in
                'mktemp /etc/apt/apt.conf.d/99oodhive-browser-XXXXXXXX') echo "$fragment" ;;
                "tee $fragment") while IFS= read -r line; do echo "$line" >&2; done ;;
                "rm -- $fragment") echo released ;;
                *) return 44 ;;
            esac
        }
        source ops/ci/browser-apt.sh
        echo installing
        exit "$1"
        """
        for runner, result in (("github-hosted", 0), ("github-hosted", 41), ("self-hosted", 0)):
            with self.subTest(runner=runner, result=result):
                env = dict(os.environ, GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT=runner, RUNNER_OS="Linux",
                           BASH_ENV="", ENV="")
                observed = subprocess.run([bash, "--noprofile", "--norc", "-c", script, "test", str(result)],
                                          cwd=ROOT, env=env, text=True, capture_output=True, timeout=10)
                if runner == "self-hosted":
                    self.assertEqual((observed.returncode, observed.stdout), (1, ""))
                    self.assertNotIn("Dir::Etc", observed.stderr)
                else:
                    self.assertEqual(observed.returncode, result)
                    self.assertEqual(observed.stdout.splitlines(), ["installing", "released"])
                    # APT moves Binary::apt-get into the root, including empty
                    # parent values. That can reset Dir and make lists relative.
                    self.assertEqual(observed.stderr.splitlines(), [
                        'Dir::Etc::sourcelist "/etc/apt/sources.list.d/ubuntu.sources";',
                        'Dir::Etc::sourceparts "-";',
                        'APT::Update::Error-Mode "any";',
                    ])

    def test_coverage_and_clippy_start_directly_after_plan_without_build_or_fmt_barriers(self):
        self.assertIn("matrices", self.jobs["plan"]["outputs"])
        for service in ("iam", "telegraph", "hive", "manifesto", "oauth", "work-connect", "sentinel",
                        "readiness", "shared"):
            job = self.jobs[f"test-{service}"]
            self.assertEqual(job["needs"], ["plan"])
            self.assertIn(".integration", job["if"])
            self.assertNotIn("build-", job["if"])
            self.assertIn("matrix", job["with"])
        for build_job in p.BUILD_JOBS.values():
            self.assertEqual(self.jobs[build_job]["needs"], ["plan"])
        self.assertEqual(self.jobs["ext-authz-unit"]["needs"], ["plan"])
        self.assertEqual(self.jobs["apparatus-p0"]["needs"], ["plan"])
        self.assertEqual(
            self.jobs["k6-e2e"]["needs"],
            ["build-iam", "build-oauth", "build-ext-authz", "build-monolith", "web"],
        )
        self.assertEqual(self.jobs["clippy"]["needs"], ["plan"])
        self.assertEqual(self.jobs["clippy"]["if"], "needs.plan.outputs.docs_only != 'true'")
        self.assertEqual(self.jobs["sonar"]["needs"],
                         ["merge-coverage", "clippy", "plan", "web", "web-coverage-admission"])
        self.assertNotIn("build", self.jobs)
        coverage = yaml.load((ROOT / ".github/workflows/ci-coverage.yml").read_text(),
                             Loader=yaml.BaseLoader)
        self.assertEqual(set(coverage["jobs"]), {"coverage"})
        self.assertNotIn("needs", coverage["jobs"]["coverage"])
        self.assertEqual(coverage["jobs"]["coverage"]["strategy"]["matrix"], "${{ fromJSON(inputs.matrix) }}")
        transit, = [step for step in coverage["jobs"]["coverage"]["steps"] if "OODHIVE_TEST_BAO" in step.get("run", "")]
        self.assertIn("matrix.transit == true", transit["if"])
        self.assertNotIn("matrix.shard", transit["if"])

    def test_diagnostic_merge_and_canonical_sonar_admission_are_separate(self):
        merge = self.jobs["merge-coverage"]
        self.assertIn("authoritative", merge["outputs"])
        uploads = {step["with"]["name"]: step for step in merge["steps"]
                   if "upload-artifact@" in step.get("uses", "")}
        suffix = "-a${{ github.run_attempt }}"
        self.assertIn("coverage-diagnostic" + suffix, uploads)
        self.assertNotIn("if", uploads["coverage-diagnostic" + suffix])
        self.assertIn("authoritative == 'true'", uploads["lcov" + suffix]["if"])
        self.assertIn("authoritative == 'true'", self.jobs["sonar"]["if"])
        self.assertIn("pr_ready == 'true'", uploads["pr-selected-coverage" + suffix]["if"])
        self.assertIn("github.event_name == 'pull_request' &&", self.jobs["sonar"]["if"])
        self.assertTrue(any("verify-merged" in step.get("run", "")
                            for step in self.jobs["sonar"]["steps"]))
        coverage = yaml.load((ROOT / ".github/workflows/ci-coverage.yml").read_text(),
                             Loader=yaml.BaseLoader)
        self.assertNotIn("continue-on-error", str(coverage))

    def test_pr_quality_does_not_skip_builds_or_change_the_master_scan(self):
        steps = self.jobs["plan"]["steps"]
        self.assertEqual(self.jobs["plan"]["outputs"]["selection"],
                         "${{ steps.docs.outputs.selection || steps.scope.outputs.selection }}")
        planner = next(step for step in steps if step.get("id") == "scope")
        self.assertIn("pr_scope.py plan --event", planner["run"])
        sonar = {step.get("id"): step for step in self.jobs["sonar"]["steps"]}
        self.assertIn("pull_request", sonar["pr-quality"]["if"])
        self.assertIn("head_compatible", sonar["pr-source"]["if"])
        self.assertIn("head.repo.full_name == github.repository", sonar["pr-source"]["if"])
        self.assertIn("github.event_name != 'pull_request'", sonar["scan"]["if"])
        self.assertIn("target/sonar/clippy.json", sonar["scan"]["with"]["args"])
        self.assertIn("target/sonar/clippy-pr.json", sonar["scan"]["with"]["args"])
        self.assertEqual(self.jobs["ci-status"]["name"], "CI scope and result")

    def test_sonar_admits_maintainer_updates_but_not_bot_triggered_runs_or_forks(self):
        steps_by_name = {step.get("name"): step for step in self.jobs["sonar"]["steps"]}
        self.assertEqual(
            steps_by_name["Explain why Dependabot needs a maintainer-triggered scan"]["if"],
            "github.event_name == 'pull_request' && github.secret_source == 'Dependabot'",
        )
        steps = {step.get("id"): step for step in self.jobs["sonar"]["steps"]}
        self.assertEqual(" ".join(steps["pr-source"]["if"].split()),
                         "steps.pr-quality.outputs.head_compatible == 'true' && "
                         "steps.pr-quality.outputs.coverage_compatible == 'true' && "
                         "github.event.pull_request.head.repo.full_name == github.repository && "
                         "github.secret_source == 'Actions'")
        self.assertEqual(steps["scan"]["if"],
                         "github.event_name != 'pull_request' || steps.pr-source.outcome == 'success'")

    def test_iam_probe_fixture_does_not_require_a_pr_secret_or_skip_coverage(self):
        secret = "IAMRUSTY_TEST_RSA8192_PEM_B64"
        self.assertEqual(
            self.jobs["test-iam"]["secrets"][secret],
            "${{ github.event_name != 'pull_request' && secrets." + secret + " || '' }}",
        )
        coverage = yaml.load((ROOT / ".github/workflows/ci-coverage.yml").read_text(),
                             Loader=yaml.BaseLoader)
        self.assertEqual(coverage["on"]["workflow_call"]["secrets"][secret]["required"], "false")
        steps = coverage["jobs"]["coverage"]["steps"]
        step = next(s for s in steps if "ops/ci/pipeline.py coverage" in s.get("run", ""))
        self.assertNotIn("if", step)
        self.assertEqual(step["env"][secret], "${{ secrets." + secret + " }}")
        script = step["run"]
        self.assertIn("""[[ "$CI_SERVICE" == 'iam' && "$CI_LANE" == 'unit' &&""", script)
        self.assertIn("generate-probe-keys.sh", script)
        self.assertLess(script.index("generate-probe-keys.sh"),
                        script.index("ops/ci/pipeline.py coverage"))
        self.assertNotRegex(script, r">>?\s+['\"]?\$GITHUB_ENV")

    def test_docs_fast_path_skips_rust_setup_and_heavy_roots_but_not_final_check(self):
        steps = {step.get("id"): step for step in self.jobs["plan"]["steps"]}
        self.assertEqual(steps["docs"]["if"], "github.event_name == 'pull_request'")
        self.assertEqual(steps["scope"]["if"], "steps.docs.outputs.docs_only != 'true'")
        self.assertEqual(self.jobs["fmt"]["needs"], ["plan"])
        self.assertEqual(self.jobs["fmt"]["if"], "needs.plan.outputs.docs_only != 'true'")
        for name in ("infra-static", "apparatus-p0"):
            self.assertIn("plan", self.jobs[name]["needs"])
            self.assertEqual(self.jobs[name]["if"], "fromJSON(needs.plan.outputs.selection).full")
        self.assertEqual(self.jobs["ci-status"]["if"], "always()")

    def test_clippy_base_checkout_survives_target_cleanup(self):
        steps = self.jobs["clippy"]["steps"]
        checkout, = [step["with"] for step in steps if "actions/checkout@" in step.get("uses", "")
                     and step["with"].get("ref") == "${{ github.event.pull_request.base.sha }}"]
        path = checkout["path"]
        base = (ROOT / path).resolve()
        target = self.workflow["env"]["CARGO_TARGET_DIR"].removeprefix("${{ github.workspace }}/")
        self.assertIn(ROOT, base.parents)
        self.assertFalse(base.is_relative_to((ROOT / target).resolve()))
        commands = "\n".join(step.get("run", "") for step in steps)
        self.assertIn(f'run_clippy "$GITHUB_WORKSPACE/{path}"', commands)
        self.assertIn(f"--base-checkout {path} ", commands)

    def test_cache_is_shared_without_target_archives_and_installer_is_pinned(self):
        action = yaml.load((ROOT / ".github/actions/setup-compiler-cache/action.yml").read_text(),
                           Loader=yaml.BaseLoader)
        steps = action["runs"]["steps"]
        registry = steps[0]["with"]
        self.assertEqual(registry["cache-targets"], "false")
        self.assertEqual(registry["cache-bin"], "false")
        self.assertIn("build-iam", registry["save-if"])
        self.assertFalse(any("mozilla-actions" in x.get("uses", "") for x in steps))
        self.assertTrue(any("compiler_cache.py install" in x.get("run", "") for x in steps))
        self.assertTrue(any("SCCACHE_BASEDIRS=" in x.get("run", "") for x in steps))
        bridge = yaml.load((ROOT / ".github/actions/export-cache-runtime/action.yml").read_text(),
                           Loader=yaml.BaseLoader)
        self.assertNotIn("post", bridge["runs"])
        source = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertNotIn("Swatinem/rust-cache@", source)
        self.assertIn("CI_SELECTIVE_PR_TESTS", source)
        self.assertFalse(any("cargo " in step.get("run", "") for step in self.jobs["sonar"]["steps"]))
        self.assertNotIn("continue-on-error", str(self.jobs["sonar"]))


class ReportTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "Node is required for the credential bridge boundary")
    def test_runtime_bridge_never_exports_token_when_daemon_unavailable(self):
        with tempfile.TemporaryDirectory() as temporary:
            env_file = Path(temporary) / "github-env"
            env_file.write_text("", encoding="utf-8")
            token = "fixture-runtime-token-not-a-secret"
            environment = dict(os.environ, GITHUB_ENV=str(env_file),
                               SCCACHE_BIN=str(Path(temporary) / "missing-sccache"),
                               ACTIONS_RESULTS_URL="https://results.example.invalid/",
                               ACTIONS_RUNTIME_TOKEN=token)
            result = subprocess.run(
                [shutil.which("node"), str(ROOT / ".github/actions/export-cache-runtime/index.js")],
                env=environment, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            exported = env_file.read_text()
            self.assertNotIn("ACTIONS_RUNTIME_TOKEN", exported)
            self.assertNotIn("ACTIONS_RESULTS_URL", exported)
            self.assertIn("SCCACHE_GHA_ENABLED", exported)
            self.assertIn("\nfalse\n", exported)
            self.assertTrue(result.stdout.startswith(f"::add-mask::{token}\n"))

    @unittest.skipIf(os.name == "nt" or not shutil.which("node"), "POSIX executable stub test")
    def test_runtime_bridge_confines_token_to_sccache_daemon_posix(self):
        with tempfile.TemporaryDirectory() as temporary:
            env_file = Path(temporary) / "github-env"
            env_file.write_text("", encoding="utf-8")
            captured = Path(temporary) / "daemon-env.json"
            helper = Path(temporary) / "capture.js"
            helper.write_text(
                "const fs = require('node:fs');\n"
                "fs.writeFileSync(process.env.CAPTURE_FILE, JSON.stringify({"
                "args: process.argv.slice(2), "
                "v2: process.env.ACTIONS_CACHE_SERVICE_V2, "
                "url: process.env.ACTIONS_RESULTS_URL, "
                "tok: process.env.ACTIONS_RUNTIME_TOKEN, "
                "idle: process.env.SCCACHE_IDLE_TIMEOUT"
                "}));\n",
                encoding="utf-8",
            )
            stub = Path(temporary) / "fake-sccache.sh"
            node = shutil.which("node")
            stub.write_text(
                f'#!/bin/sh\nexec "{node}" "{helper}" "$@"\n',
                encoding="utf-8",
            )
            stub.chmod(0o755)
            token = "fixture-runtime-token-not-a-secret"
            environment = dict(os.environ, GITHUB_ENV=str(env_file),
                               SCCACHE_BIN=str(stub),
                               CAPTURE_FILE=str(captured),
                               ACTIONS_RESULTS_URL="https://results.example.invalid/",
                               ACTIONS_RUNTIME_TOKEN=token)
            environment.pop("ACTIONS_CACHE_SERVICE_V2", None)
            result = subprocess.run(
                [node, str(ROOT / ".github/actions/export-cache-runtime/index.js")],
                env=environment, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            exported = env_file.read_text()
            self.assertNotIn("ACTIONS_RUNTIME_TOKEN", exported)
            self.assertNotIn("ACTIONS_RESULTS_URL", exported)
            self.assertNotIn("SCCACHE_GHA_ENABLED", exported)
            self.assertEqual(result.stdout, f"::add-mask::{token}\n")
            seen = json.loads(captured.read_text(encoding="utf-8"))
            self.assertEqual(seen["args"], ["--start-server"])
            self.assertEqual(seen["v2"], "true")
            self.assertEqual(seen["url"], "https://results.example.invalid/")
            self.assertEqual(seen["tok"], token)
            self.assertEqual(seen["idle"], "0")

    @unittest.skipUnless(shutil.which("node"), "Node is required for the credential bridge boundary")
    def test_runtime_bridge_disables_remote_cache_without_credentials(self):
        with tempfile.TemporaryDirectory() as temporary:
            env_file = Path(temporary) / "github-env"
            environment = dict(os.environ, GITHUB_ENV=str(env_file),
                               SCCACHE_GHA_VERSION="aiforall-rust-v1")
            environment.pop("ACTIONS_RESULTS_URL", None)
            environment.pop("ACTIONS_RUNTIME_TOKEN", None)
            result = subprocess.run(
                [shutil.which("node"), str(ROOT / ".github/actions/export-cache-runtime/index.js")],
                env=environment, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("SCCACHE_GHA_ENABLED", env_file.read_text())
            self.assertIn("\nfalse\n", env_file.read_text())
            self.assertRegex(env_file.read_text(), r"SCCACHE_GHA_VERSION<<[^\n]+\n\n")
            self.assertNotIn("ACTIONS_RUNTIME_TOKEN", env_file.read_text())

    def archive(self, binary=b"approved fixture", extra=False):
        buffer = io.BytesIO()
        name = f"sccache-v{cache.POLICY['version']}-{cache.POLICY['platform']}/sccache"
        with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
            info = tarfile.TarInfo(name)
            info.size = len(binary)
            archive.addfile(info, io.BytesIO(binary))
            if extra:
                info = tarfile.TarInfo(str(Path(name).parent / "python3").replace("\\", "/"))
                info.size = 1
                archive.addfile(info, io.BytesIO(b"x"))
        return buffer.getvalue()

    def test_altered_archive_is_rejected_before_any_file_or_execution(self):
        approved = self.archive()
        altered = self.archive(extra=True)
        policy = {**cache.POLICY, "archive_sha256": hashlib.sha256(approved).hexdigest(),
                  "executable_sha256": hashlib.sha256(b"approved fixture").hexdigest()}
        with tempfile.TemporaryDirectory() as temporary, patch.object(
                cache.subprocess, "run") as execute:
            destination = Path(temporary) / "not-created"
            with self.assertRaisesRegex(ValueError, "archive digest"):
                cache.install_archive(altered, destination, policy)
            execute.assert_not_called()
            self.assertFalse(destination.exists())

    def test_expired_sccache_redirect_is_retried_from_the_release_url(self):
        release = "https://github.com/mozilla/sccache/releases/download/v1/archive.tar.gz"
        signed = "https://release-assets.githubusercontent.com/archive.tar.gz"
        payload = self.archive()
        with patch.object(cache.urllib.request, "urlopen", side_effect=[
                HTTPError(signed, 618, "jwt:expired", {}, io.BytesIO()),
                io.BytesIO(payload),
        ]) as open_url:
            self.assertEqual(cache.download_archive(release), payload)
            self.assertEqual(open_url.call_count, 2)
            self.assertEqual(open_url.call_args_list[0].args, (release,))
            self.assertRegex(open_url.call_args.args[0], rf"^{re.escape(release)}\?retry=[a-f0-9]{{32}}$")

    def test_sccache_download_does_not_retry_other_errors_or_retry_twice(self):
        release = "https://github.com/mozilla/sccache/releases/download/v1/archive.tar.gz"
        signed = "https://release-assets.githubusercontent.com/archive.tar.gz"
        for statuses in [(403,), (618, 618)]:
            errors = [HTTPError(signed, status, "download failed", {}, io.BytesIO())
                      for status in statuses]
            with self.subTest(statuses=statuses), patch.object(
                    cache.urllib.request, "urlopen", side_effect=errors) as open_url:
                with self.assertRaises(HTTPError) as failure:
                    cache.download_archive(release)
                self.assertEqual(failure.exception.code, statuses[-1])
                self.assertEqual(open_url.call_count, len(statuses))

    def test_approved_archive_exposes_only_the_verified_executable(self):
        raw = self.archive()
        policy = {**cache.POLICY, "archive_sha256": hashlib.sha256(raw).hexdigest(),
                  "executable_sha256": hashlib.sha256(b"approved fixture").hexdigest()}
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / "installed"
            value, executable = cache.install_archive(
                raw, directory, policy, lambda path, selected: cache.expected_attestation(selected))
            self.assertEqual(list(directory.iterdir()), [executable])
            self.assertEqual(executable.read_bytes(), b"approved fixture")
            self.assertEqual(value, cache.expected_attestation(policy))

    def test_rejected_executable_is_never_run_for_statistics(self):
        with tempfile.TemporaryDirectory() as temporary:
            exe = Path(temporary) / "sccache"
            exe.write_bytes(b"rejected executable")
            with patch.object(cache.shutil, "which", return_value=str(exe)), patch.object(
                    cache.subprocess, "run") as execute:
                with self.assertRaisesRegex(ValueError, "digest"):
                    cache.statistics()
                execute.assert_not_called()

    def full_needs(self):
        workflow = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)
        needs = {name: {"result": "success"} for name in workflow["jobs"]["ci-status"]["needs"]}
        needs["plan"]["outputs"] = {"selection": json.dumps(p.execution_scope("full"))}
        needs["merge-coverage"]["outputs"] = {"authoritative": "true"}
        needs["dependency-review"] = {"result": "skipped"}
        return needs

    def test_summary_does_not_accept_skipped_selected_jobs_or_an_unevaluated_sonar(self):
        needs = self.full_needs()
        self.assertIn("Complete", reports.status(needs, event="push", ref="refs/heads/master"))
        for name in ("web-e2e", "web-coverage", "web-coverage-admission", "web", "test-iam", "clippy", "sonar",
                     "k6-e2e", "e2e-pages-stage", "e2e-pages", "plan"):
            changed = copy.deepcopy(needs)
            changed[name]["result"] = "skipped"
            with self.subTest(name=name), self.assertRaises(ValueError):
                reports.status(changed, event="push", ref="refs/heads/master")

    def test_service_pr_executes_whole_suite_without_native_build(self):
        needs = self.full_needs()
        selection = p.execution_scope("services", integration=["telegraph"])
        needs["plan"]["outputs"]["selection"] = json.dumps(selection)
        omitted = ((set(p.BUILD_JOBS.values()) | set(p.INTEGRATION_JOBS.values())) - {"test-telegraph"}
                   | {"k6-e2e", "e2e-pages-stage", "e2e-pages", "infra-static", "apparatus-p0", "web"})
        for name in omitted:
            needs[name]["result"] = "skipped"
        needs["merge-coverage"]["outputs"] = {"authoritative": "false", "pr_ready": "true"}
        with self.assertRaisesRegex(ValueError, "Sonar PR quality gate was not evaluated"):
            reports.status(needs, event="pull_request", ref="refs/pull/1/merge")
        needs["sonar"]["outputs"] = {"scan_outcome": "success"}
        self.assertIn("Sonar PR quality gate passed",
                      reports.status(needs, event="pull_request", ref="refs/pull/1/merge"))
        with self.assertRaises(ValueError):
            reports.status(needs, event="push", ref="refs/heads/master")
        early_build = copy.deepcopy(needs)
        early_build["build-telegraph"]["result"] = "success"
        with self.assertRaisesRegex(ValueError, "not skipped: build-telegraph"):
            reports.status(early_build, event="pull_request", ref="refs/pull/1/merge")
        missing = copy.deepcopy(needs)
        missing["test-telegraph"]["result"] = "skipped"
        with self.assertRaisesRegex(ValueError, "did not succeed: test-telegraph"):
            reports.status(missing, event="pull_request", ref="refs/pull/1/merge")
        for name in ("web-e2e", "web-coverage", "web-coverage-admission"):
            reduced = copy.deepcopy(needs)
            reduced[name]["result"] = "skipped"
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "did not succeed"):
                reports.status(reduced, event="pull_request", ref="refs/pull/1/merge")
        needs["merge-coverage"]["outputs"]["authoritative"] = "true"
        with self.assertRaisesRegex(ValueError, "wrong CI scope"):
            reports.status(needs, event="pull_request", ref="refs/pull/1/merge")

    def test_scoped_clippy_lints_only_requested_service_packages(self):
        self.assertEqual(reports.clippy_packages(p.execution_scope("full")), ["--workspace"])
        self.assertEqual(reports.clippy_packages(p.execution_scope("services", integration=["telegraph"])),
                         [arg for name in sorted(p.INVENTORY["packages"]["telegraph"])
                          for arg in ("-p", name)])

    def test_full_pr_requires_a_successful_sonar_gate_not_just_a_green_job(self):
        needs = self.full_needs()
        needs["dependency-review"]["result"] = "success"
        for job in ("k6-e2e", "e2e-pages-stage", "e2e-pages"):
            needs[job]["result"] = "skipped"
        for outcome in ("", "skipped", "failure", "cancelled"):
            needs["sonar"]["outputs"] = {"scan_outcome": outcome}
            with self.subTest(outcome=outcome), self.assertRaisesRegex(ValueError, "not evaluated"):
                reports.status(needs, event="pull_request", ref="refs/pull/1/merge")
        needs["sonar"]["outputs"] = {"scan_outcome": "success"}
        self.assertIn("Sonar PR quality gate passed",
                      reports.status(needs, event="pull_request", ref="refs/pull/1/merge"))
        needs["sonar"]["result"] = "failure"
        with self.assertRaisesRegex(ValueError, "did not succeed: sonar"):
            reports.status(needs, event="pull_request", ref="refs/pull/1/merge")

    def test_selected_pr_must_have_a_successful_dependency_review(self):
        needs = self.full_needs()
        for job in ("k6-e2e", "e2e-pages-stage", "e2e-pages"):
            needs[job]["result"] = "skipped"
        needs["sonar"]["outputs"] = {"scan_outcome": "success"}
        for result in ("skipped", "failure", "cancelled"):
            needs["dependency-review"]["result"] = result
            with self.subTest(result=result), self.assertRaisesRegex(ValueError, "dependency-review"):
                reports.status(needs, event="pull_request", ref="refs/pull/1/merge")
        needs["dependency-review"]["result"] = "success"
        self.assertIn("Complete", reports.status(needs, event="pull_request", ref="refs/pull/1/merge"))

    def test_out_of_scope_dependency_review_must_be_skipped(self):
        for event, selection in (
            ("push", p.execution_scope("full")),
            ("pull_request", p.execution_scope("services", integration=["telegraph"])),
        ):
            needs = self.full_needs()
            needs["plan"]["outputs"]["selection"] = json.dumps(selection)
            needs["dependency-review"]["result"] = "success"
            with self.subTest(event=event), self.assertRaisesRegex(ValueError, "Out-of-scope dependency-review"):
                reports.status(needs, event=event, ref="refs/heads/master")

    def test_sonar_runs_after_qualified_coverage_even_when_other_lanes_are_skipped(self):
        workflow = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)
        sonar = workflow["jobs"]["sonar"]
        self.assertEqual(set(sonar["needs"]), {
            "merge-coverage", "clippy", "plan", "web", "web-coverage-admission",
        })
        clause = " ".join(sonar["if"].split())
        self.assertEqual(clause, " ".join((
            "${{ !cancelled() && needs.merge-coverage.result == 'success' &&",
            "needs.clippy.result == 'success' && needs.plan.result == 'success' &&",
            "needs.web-coverage-admission.result == 'success' &&",
            "(needs.web.result == 'success' ||",
            "(needs.web.result == 'skipped' && !fromJSON(needs.plan.outputs.selection).full)) &&",
            "(needs.merge-coverage.outputs.authoritative == 'true' ||",
            "(github.event_name == 'pull_request' && needs.merge-coverage.outputs.pr_ready == 'true')) }}",
        )))

    def test_sonar_scanner_waits_for_the_quality_gate_only_on_pull_requests(self):
        workflow = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)
        sonar = workflow["jobs"]["sonar"]
        scan = next(step for step in sonar["steps"] if step.get("id") == "scan")
        self.assertNotIn("continue-on-error", scan)
        self.assertNotIn("continue-on-error", sonar)
        self.assertEqual(sonar["outputs"]["scan_outcome"], "${{ steps.scan.outcome }}")
        wait_args = re.findall(r"(?<!\S)-Dsonar\.qualitygate\.wait=(?:\$\{\{[^}]*\}\}|\S*)",
                               scan["with"]["args"])
        self.assertEqual(wait_args, [
            "-Dsonar.qualitygate.wait=${{ github.event_name == 'pull_request' && 'true' || 'false' }}",
        ])

    def test_sonar_scope_includes_web_application_tests_and_coverage(self):
        properties = (ROOT / "sonar-project.properties").read_text(encoding="utf-8").splitlines()
        for expected in (
            "sonar.tests=web/src,web/e2e,web/e2e-login,web/e2e-reference,web/tooling",
            "sonar.inclusions=**/*.rs,web/src/**/*.ts,web/src/**/*.tsx",
            "sonar.test.inclusions=web/src/**/*.test.ts,web/src/**/*.test.tsx,web/e2e/**/*.spec.ts,web/e2e-login/**/*.spec.ts,web/e2e-reference/**/*.spec.ts,web/tooling/**/*.test.ts",
            "sonar.typescript.tsconfigPaths=web/tsconfig.json",
            "sonar.javascript.lcov.reportPaths=target/sonar/web-coverage/lcov.info",
        ):
            self.assertIn(expected, properties)
        vitest = (ROOT / "web/vitest.config.ts").read_text(encoding="utf-8")
        self.assertIn("process.env.AIFORALL_SONAR_PROJECT_ROOT", vitest)
        self.assertIn("projectRoot: sonarProjectRoot", vitest)

    def test_sonar_scope_covers_every_web_test_file(self):
        properties = dict(
            line.split("=", 1) for line in
            (ROOT / "sonar-project.properties").read_text(encoding="utf-8").splitlines()
            if line.startswith(("sonar.tests=", "sonar.test.inclusions="))
        )
        roots = properties["sonar.tests"].split(",")
        patterns = properties["sonar.test.inclusions"].split(",")
        candidates = []
        for directory, dirnames, filenames in os.walk(ROOT / "web"):
            dirnames[:] = [name for name in dirnames if name not in {
                "node_modules", "dist", "coverage", ".tmp", "test-results", "playwright-report",
            } and not name.startswith(".")]
            for filename in filenames:
                path = Path(directory) / filename
                relative = path.relative_to(ROOT).as_posix()
                if (filename.endswith((".test.ts", ".test.tsx"))
                        or filename.endswith(".spec.ts") and path.relative_to(ROOT / "web").parts[0].startswith("e2e")):
                    candidates.append(relative)
        self.assertIn("web/src/features/ui-reference/UiReferencePage.test.tsx", candidates)
        self.assertIn("web/tooling/import-boundaries.test.ts", candidates)
        self.assertIn("web/e2e-login/account-protection.spec.ts", candidates)
        self.assertIn("web/e2e-reference/ui-reference.spec.ts", candidates)
        for candidate in candidates:
            with self.subTest(candidate=candidate):
                self.assertTrue(any(candidate.startswith(root + "/") for root in roots))
                self.assertTrue(any(sonar_match(candidate, pattern) for pattern in patterns))

    def test_web_coverage_producer_and_admission_are_unprivileged(self):
        workflow = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)
        jobs = workflow["jobs"]
        browsers = jobs["web-e2e"]
        producer = jobs["web-coverage"]
        admission = jobs["web-coverage-admission"]
        self.assertIn("web-e2e", jobs["ci-status"]["needs"])
        self.assertIn("npm --prefix web run test:e2e", str(jobs["web"]["steps"]))
        self.assertNotIn("test:login", str(jobs["web"]["steps"]))
        self.assertEqual(browsers["needs"], ["plan"])
        self.assertEqual(browsers["if"], "needs.plan.outputs.docs_only != 'true'")
        self.assertEqual(browsers["strategy"]["fail-fast"], "false")
        self.assertEqual(browsers["outputs"]["shard_count"], "${{ strategy.job-total }}")
        self.assertEqual(producer["needs"], ["plan", "web-e2e"])
        self.assertEqual(producer["if"], "needs.plan.outputs.docs_only != 'true'")
        self.assertEqual(producer["outputs"]["report_attempt"], "${{ github.run_attempt }}")
        self.assertEqual(admission["needs"], ["plan", "web-coverage"])
        self.assertEqual(admission["if"],
                         "needs.plan.outputs.docs_only != 'true' && needs.web-coverage.result == 'success'")
        for job in (browsers, producer, admission):
            self.assertNotIn("SONAR_TOKEN", str(job))
            self.assertEqual(job["permissions"], {"contents": "read"} if job is browsers
                             else {"contents": "read", "actions": "read"})
            setup = next(step for step in job["steps"] if "actions/setup-node@" in step.get("uses", ""))
            self.assertEqual(setup["with"]["node-version"], "26.13.1")
        chromium = next(step for step in browsers["steps"] if step.get("name") ==
                        "Install Chromium for Playwright browser coverage")
        self.assertEqual(chromium["working-directory"], "web")
        self.assertIn("playwright install --with-deps chromium", chromium["run"])
        shard = next(step for step in browsers["steps"] if "--shard=" in step.get("run", ""))
        self.assertEqual(shard["env"]["WEB_SHARD"], "${{ matrix.shard }}/${{ strategy.job-total }}")
        self.assertEqual(shard["run"], 'npm --prefix web run test:coverage -- --shard="$WEB_SHARD"')
        upload = next(step for step in browsers["steps"] if "actions/upload-artifact@" in step.get("uses", ""))
        self.assertEqual(upload["with"]["name"],
                         "web-e2e-shard-${{ github.run_id }}-${{ matrix.shard }}-a${{ github.run_attempt }}")
        self.assertEqual(upload["with"]["path"], "web/test-results/shard.json")
        self.assertEqual(upload["with"]["if-no-files-found"], "error")
        download = next(step for step in producer["steps"] if "actions/download-artifact@" in step.get("uses", ""))
        self.assertEqual(download["with"]["pattern"], "web-e2e-shard-${{ github.run_id }}-*")
        self.assertEqual(download["with"]["merge-multiple"], "false")
        self.assertEqual(download["with"]["digest-mismatch"], "error")
        self.assertEqual(download["with"]["path"], "web/test-results/shards")
        self.assertNotIn("playwright install", str(producer["steps"]))
        test = next(step for step in producer["steps"] if step.get("name") ==
                    "Test Web code and produce independent LCOV")
        self.assertEqual(test["env"]["AIFORALL_SONAR_PROJECT_ROOT"], "${{ github.workspace }}")
        self.assertEqual(test["env"]["WEB_SHARDS"], "${{ needs.web-e2e.outputs.shard_count }}")
        self.assertEqual(test["run"], 'npm --prefix web run test:coverage -- --merge-shards="$WEB_SHARDS"')
        create = next(step for step in producer["steps"] if step.get("name") ==
                      "Create Web coverage evidence")
        self.assertIn("ops/ci/web_coverage.py create", create["run"])
        raw_upload = next(step for step in producer["steps"] if step.get("id") ==
                          "web-coverage-raw-upload")
        self.assertEqual(raw_upload["with"]["path"], "target/sonar/web-coverage-raw/")
        raw_download = next(step for step in admission["steps"] if step.get("name") ==
                            "Download raw Web coverage from the same run")
        self.assertEqual(raw_download["with"]["artifact-ids"], "${{ needs.web-coverage.outputs.artifact_id }}")
        self.assertEqual(raw_download["with"]["digest-mismatch"], "error")
        contract_proof_step = next(step for step in admission["steps"] if step.get("name") ==
                                   "Verify formal Web-Backend contract proofs and mutations")
        self.assertIn("ops/ci/contract_proof.py verify --contract contracts/web-backend-contract.json --verify-mutations",
                      contract_proof_step["run"])
        validate = next(step for step in admission["steps"] if step.get("name") ==
                        "Validate and admit Web coverage evidence")
        self.assertIn("ops/ci/web_coverage.py admit", validate["run"])
        self.assertEqual(validate["env"]["PRODUCER_ATTEMPT"],
                         "${{ needs.web-coverage.outputs.report_attempt }}")
        self.assertIn('--producer-attempt "$PRODUCER_ATTEMPT"', validate["run"])
        admitted_upload = next(step for step in admission["steps"] if step.get("id") ==
                               "web-lcov-upload")
        self.assertEqual(admitted_upload["with"]["path"], "target/sonar/web-coverage/")

        sonar = jobs["sonar"]
        download = next(step for step in sonar["steps"] if step.get("name") ==
                        "Download admitted Web coverage from the same run")
        self.assertEqual(download["with"]["artifact-ids"],
                         "${{ needs.web-coverage-admission.outputs.artifact_id }}")
        self.assertEqual(download["with"]["digest-mismatch"], "error")
        self.assertEqual(download["with"]["path"], "target/sonar/web-coverage")
        for step in sonar["steps"]:
            command = step.get("run", "")
            self.assertNotIn("npm", command)
            self.assertNotIn("web_coverage.py", command)
        scan = next(step for step in sonar["steps"] if step.get("id") == "scan")
        self.assertIn("-Dsonar.javascript.lcov.reportPaths=target/sonar/web-coverage/lcov.info",
                      scan["with"]["args"])

    def test_docs_status_requires_every_heavy_job_to_be_explicitly_skipped(self):
        needs = {job: {"result": "skipped"} for job in self.full_needs()}
        selection = p.execution_scope("docs")
        needs["plan"] = {"result": "success", "outputs": {
            "docs_only": "true", "selection": json.dumps(selection),
        }}
        self.assertIn("Documentation-only", reports.status(needs, event="pull_request", ref="refs/pull/7/merge"))
        with patch.dict(needs, {"dependency-review": {"result": "success"}}):
            with self.assertRaisesRegex(ValueError, "Documentation-only jobs not skipped: dependency-review"):
                reports.status(needs, event="pull_request", ref="refs/pull/7/merge")
        with self.assertRaises(ValueError):
            reports.status(needs, event="push", ref="refs/heads/master")
        for result in ("success", "failure", "cancelled"):
            needs["build-telegraph"]["result"] = result
            with self.subTest(result=result), self.assertRaisesRegex(ValueError, "build-telegraph"):
                reports.status(needs, event="pull_request", ref="refs/pull/7/merge")
        del needs["build-telegraph"]
        with self.assertRaisesRegex(ValueError, "build-telegraph"):
            reports.status(needs, event="pull_request", ref="refs/pull/7/merge")

    def test_diagnostic_merge_does_not_become_a_failed_merge_or_a_passed_sonar(self):
        needs = self.full_needs()
        needs["merge-coverage"]["outputs"]["authoritative"] = "false"
        needs["test-telegraph"]["result"] = "failure"
        needs["sonar"]["result"] = "skipped"
        with self.assertRaisesRegex(
                ValueError, "CI jobs did not succeed: test-telegraph.*merged for diagnosis"):
            reports.status(needs, event="push", ref="refs/heads/master")
        needs["test-telegraph"]["result"] = "success"
        with self.assertRaisesRegex(ValueError, "not authoritative despite successful"):
            reports.status(needs, event="push", ref="refs/heads/master")
        needs["sonar"]["result"] = "success"
        with self.assertRaisesRegex(ValueError, "must not qualify Sonar"):
            reports.status(needs, event="push", ref="refs/heads/master")
        needs["sonar"]["result"] = "skipped"
        needs["merge-coverage"]["outputs"] = {}
        with self.assertRaisesRegex(ValueError, "no qualification decision"):
            reports.status(needs, event="push", ref="refs/heads/master")

    def test_clippy_requires_both_successful_terminal_records_and_exact_concatenation(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            terminal = b'{"reason":"build-finished","success":true}\n'
            for lane in ("production", "tests"):
                (root / f"clippy-{lane}.jsonl").write_bytes(terminal)
            (root / "clippy.json").write_bytes(terminal + terminal)
            self.assertEqual(reports.clippy_evidence(root, IDENTITY)["identity"], IDENTITY)
            current = {**IDENTITY, "GITHUB_RUN_ATTEMPT": "2"}
            self.assertEqual(reports.clippy_evidence(root, current, producer_attempt="1")["identity"],
                             IDENTITY)
            with self.assertRaisesRegex(ValueError, "Invalid producer attempt"):
                reports.clippy_evidence(root, current, producer_attempt="3")
            for bad in (b"", b"not json", b'{"reason":"build-finished","success":false}\n'):
                (root / "clippy-tests.jsonl").write_bytes(bad)
                with self.assertRaises((ValueError, json.JSONDecodeError)):
                    reports.clippy_evidence(root, IDENTITY)

    def test_base_clippy_verification_requires_exact_sha_policy_toolchain_and_workspace_scope(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / ".cargo").mkdir()
            (root / ".cargo/config.toml").write_text('[build]\njobs = 24\n', encoding="utf-8")
            (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n', encoding="utf-8")
            sonar = root / "sonar"
            sonar.mkdir()
            terminal = b'{"reason":"build-finished","success":true}\n'
            for lane in ("production", "tests"):
                (sonar / f"clippy-{lane}.jsonl").write_bytes(terminal)
            combined = terminal + terminal
            (sonar / "clippy.json").write_bytes(combined)
            base_sha = "b" * 40
            receipt = {
                "schema": "aiforall.ci-clippy/v1",
                "identity": {"GITHUB_SHA": base_sha, "GITHUB_RUN_ID": "99", "GITHUB_RUN_ATTEMPT": "1"},
                "report_sha256": hashlib.sha256(combined).hexdigest(),
                "policy_sha256": hashlib.sha256((root / ".cargo/config.toml").read_bytes()).hexdigest(),
                "toolchain_sha256": hashlib.sha256((root / "rust-toolchain.toml").read_bytes()).hexdigest(),
                "package_args": ["--workspace"],
            }
            (sonar / "clippy-receipt.json").write_text(json.dumps(receipt), encoding="utf-8")
            self.assertEqual(reports.verify_base_clippy_directory(sonar, base_sha, root=root), receipt)
            with self.assertRaisesRegex(ValueError, "Base Clippy report"):
                reports.verify_base_clippy_directory(sonar, "c" * 40, root=root)
            (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.2"\n', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Base Clippy report"):
                reports.verify_base_clippy_directory(sonar, base_sha, root=root)

    def test_master_push_rejects_pruned_pr_build_scope(self):
        needs = self.full_needs()
        needs["plan"]["outputs"]["selection"] = json.dumps(
            p.execution_scope("full", builds=p.K6_PRODUCER_BUILDS)
        )
        for non_producer in set(p.BUILD_JOBS) - set(p.K6_PRODUCER_BUILDS):
            needs[p.BUILD_JOBS[non_producer]]["result"] = "skipped"
        with self.assertRaisesRegex(ValueError, "Only PRs may use a reduced CI scope"):
            reports.status(needs, event="push", ref="refs/heads/master")
        needs["dependency-review"]["result"] = "success"
        needs["sonar"]["outputs"] = {"scan_outcome": "success"}
        for job in ("k6-e2e", "e2e-pages-stage", "e2e-pages"):
            needs[job]["result"] = "skipped"
        self.assertIn("Complete declared CI checks passed",
                      reports.status(needs, event="pull_request", ref="refs/pull/9/merge"))

    def test_cache_executable_digest_and_version_are_both_checked(self):
        with tempfile.TemporaryDirectory() as temporary:
            exe = Path(temporary) / "sccache"
            exe.write_bytes(b"fixture")
            with patch.object(cache.shutil, "which", return_value=str(exe)):
                with self.assertRaisesRegex(ValueError, "digest"):
                    cache.attest()
                with patch.dict(cache.POLICY, executable_sha256=hashlib.sha256(b"fixture").hexdigest()):
                    with patch.object(cache.subprocess, "run", return_value=type(
                            "Result", (), {"stdout": "sccache wrong"})()):
                        with self.assertRaisesRegex(ValueError, "version"):
                            cache.attest()
                    with patch.object(cache.subprocess, "run", return_value=type(
                            "Result", (), {"stdout": "sccache " + cache.POLICY["version"]})()):
                        self.assertEqual(cache.attest(), cache.expected_attestation())


if __name__ == "__main__":
    unittest.main()
