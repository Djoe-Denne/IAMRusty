"""Tests for ops/ci/tenant_vault_proof.py (STORY-040.07 formal non-interference & mutant checks)."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT_PATH = REPO_ROOT / "ops" / "ci" / "tenant_vault_proof.py"


def _load_module():
    spec = importlib.util.spec_from_file_location("tenant_vault_proof", SCRIPT_PATH)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TenantVaultProofTests(unittest.TestCase):
    def test_invariants_and_negative_mutations_pass(self) -> None:
        mod = _load_module()
        rc = mod.main(["--verify-mutations"])
        self.assertEqual(rc, 0)


if __name__ == "__main__":
    unittest.main()
