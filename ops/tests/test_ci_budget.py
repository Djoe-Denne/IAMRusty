"""Offline contract tests for the mechanical CI latency and shard-budget gate."""

from pathlib import Path
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))
sys.path.insert(0, str(ROOT / "ops/tests/k6/ci"))

import budget_check  # noqa: E402
import campaign  # noqa: E402
import evidence  # noqa: E402


class CiBudgetCheckTests(unittest.TestCase):
    def test_current_repository_passes_all_mechanical_ci_budgets(self):
        self.assertEqual(budget_check.run_all(ROOT), [])

    def test_playwright_shards_are_complete_disjoint_and_parallel(self):
        import yaml

        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        jobs = yaml.load(workflow, Loader=yaml.BaseLoader)["jobs"]
        for matrix in (["1"], ["1", "3"], ["1", "2", "2"]):
            with self.subTest(matrix=matrix), patch.dict(jobs["web-e2e"]["strategy"]["matrix"], shard=matrix):
                self.assertTrue(budget_check.check_web_shards(jobs))
        with patch.dict(jobs["web-e2e"]["strategy"], {"max-parallel": "1"}):
            self.assertTrue(budget_check.check_web_shards(jobs))
        with patch.dict(jobs["web-e2e"], needs=["plan", "web"]):
            self.assertTrue(budget_check.check_web_shards(jobs))
        with patch.dict(jobs["web"], steps=[{"run": "npm --prefix web run test:login"}]):
            self.assertTrue(budget_check.check_web_shards(jobs))

    def test_unassigned_new_k6_case_fails_mechanical_gate(self):
        augmented = {
            **evidence.CATALOG,
            "auth-future-bloat": {"timeout_seconds": 120, "checks": {"c1": "functional"}},
        }
        with patch.object(evidence, "CATALOG", augmented):
            violations = budget_check.check_k6_budgets(ROOT)
        self.assertTrue(any("Unassigned k6 catalog case(s)" in v for v in violations), violations)

    def test_k6_shard_exceeding_timeout_or_check_ceiling_fails_mechanical_gate(self):
        bloated = {
            **evidence.CATALOG,
            "auth-organization-custody": {
                **evidence.CATALOG["auth-organization-custody"],
                "timeout_seconds": 400,
                "checks": {f"chk-{i}": "functional" for i in range(200)},
            },
        }
        with patch.object(evidence, "CATALOG", bloated):
            violations = budget_check.check_k6_budgets(ROOT)
        self.assertTrue(any("timeout budget" in v for v in violations), violations)
        self.assertTrue(any("check count" in v for v in violations), violations)

    def test_rust_shard_exceeding_weight_ceiling_fails_mechanical_gate(self):
        with patch.object(budget_check, "RUST_MAX_SHARD_WEIGHT", 100):
            violations = budget_check.check_rust_coverage_budgets(ROOT)
        self.assertTrue(any("[rust-shard]" in v and "LPT weight" in v for v in violations), violations)

    def test_k6_workflow_matrix_mismatch_fails_mechanical_gate(self):
        with patch.object(campaign, "SHARDS", campaign.SHARDS[:-1]):
            violations = budget_check.check_k6_budgets(ROOT)
        self.assertTrue(any("[k6-workflow]" in v for v in violations), violations)


if __name__ == "__main__":
    unittest.main()
