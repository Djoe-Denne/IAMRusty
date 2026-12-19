import json
from pathlib import Path
import subprocess
import sys
import unittest


ROOT = Path(__file__).resolve().parents[2]
CONTRACT_PATH = ROOT / "contracts/web-backend-contract.json"
SCRIPT = ROOT / "ops/ci/contract_proof.py"
sys.path.insert(0, str(ROOT / "ops/ci"))
import contract_proof


class ContractProofTests(unittest.TestCase):
    def test_canonical_contract_and_mutation_suite_pass(self):
        result = subprocess.run(
            [
                sys.executable,
                "-B",
                str(SCRIPT),
                "verify",
                "--contract",
                str(CONTRACT_PATH),
                "--verify-mutations",
            ],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertGreaterEqual(summary["schema_inclusions_proven"], 18)
        self.assertEqual(summary["refinements_proven"], 5)
        self.assertGreaterEqual(summary["transcript_steps_verified"], 7)
        self.assertEqual(summary["mutants_killed"], 8)

    def test_distributive_dnf_union_subtyping_proves_correlated_booleans_and_catches_product_leak(self):
        consumer = {
            "oneOf": [
                {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["enabled", "enrollment_available"],
                    "properties": {
                        "enabled": {"const": True},
                        "enrollment_available": {"const": False},
                    },
                },
                {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["enabled", "enrollment_available"],
                    "properties": {
                        "enabled": {"const": False},
                        "enrollment_available": {"type": "boolean"},
                    },
                },
            ]
        }
        safe_producer = {
            "type": "object",
            "additionalProperties": False,
            "required": ["enabled", "enrollment_available"],
            "properties": {
                "enabled": {"type": "boolean"},
                "enrollment_available": {"const": False},
            },
        }
        ok, reason, witness = contract_proof.check_schema_inclusion(safe_producer, consumer)
        self.assertTrue(ok, reason)
        self.assertIsNone(witness)

        leaky_producer = {
            "type": "object",
            "additionalProperties": False,
            "required": ["enabled", "enrollment_available"],
            "properties": {
                "enabled": {"type": "boolean"},
                "enrollment_available": {"type": "boolean"},
            },
        }
        ok, reason, witness = contract_proof.check_schema_inclusion(leaky_producer, consumer)
        self.assertFalse(ok)
        self.assertIsNotNone(reason)
        self.assertEqual(witness, {"enabled": True, "enrollment_available": True})

    def test_qf_idl_bellman_ford_extracts_exact_integer_counterexample(self):
        obligation = {
            "id": "synthetic.off_by_one",
            "variables": {
                "expected_version": {"kind": "int"},
                "committed_version": {"kind": "int"},
            },
            "backend_premise": {
                "op": "and",
                "args": [
                    {"op": "le", "lhs": 1, "rhs": "expected_version"},
                    {"op": "le", "lhs": "expected_version", "rhs": contract_proof.MAX_SAFE_JS_INTEGER},
                    {"op": "diff_eq", "lhs": "committed_version", "rhs": "expected_version", "offset": 1},
                ],
            },
            "frontend_conclusion": {
                "op": "le",
                "lhs": "committed_version",
                "rhs": contract_proof.MAX_SAFE_JS_INTEGER,
            },
        }
        ok, model = contract_proof.prove_refinement_implication(obligation)
        self.assertFalse(ok)
        self.assertIsNotNone(model)
        assert model is not None
        self.assertEqual(model["expected_version"], contract_proof.MAX_SAFE_JS_INTEGER)
        self.assertEqual(model["committed_version"], contract_proof.MAX_SAFE_JS_INTEGER + 1)

    def test_string_format_and_utf8_byte_subtyping(self):
        non_nil = {"type": "string", "format": "non_nil_uuid"}
        any_uuid = {"type": "string", "format": "uuid"}
        ok, _, _ = contract_proof.check_schema_inclusion(non_nil, any_uuid)
        self.assertTrue(ok)
        ok_rev, _, witness = contract_proof.check_schema_inclusion(any_uuid, non_nil)
        self.assertFalse(ok_rev)
        self.assertEqual(witness, contract_proof.NIL_UUID)

        bounded_utf8 = {"type": "string", "minLength": 1, "maxUtf8Bytes": 128}
        unbounded_utf8 = {"type": "string", "minLength": 1, "maxLength": 128}
        ok_bytes, _, _ = contract_proof.check_schema_inclusion(bounded_utf8, unbounded_utf8)
        self.assertTrue(ok_bytes)
        ok_bytes_rev, _, _ = contract_proof.check_schema_inclusion(unbounded_utf8, bounded_utf8)
        self.assertFalse(ok_bytes_rev)


if __name__ == "__main__":
    unittest.main()
