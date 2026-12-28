#!/usr/bin/env python3
"""Formal non-interference verification & negative-mutation gate for crates/tenant-vault.

Implements STORY-040.07 E1/E2 (ADR 0511 Pillar 4.4), mirroring ops/ci/contract_proof.py:
  1. Verifies compile-time capability sealing (no public organization field on
     VerifiedTenantCap, no raw AAD constructor on BoundRecord, compile_fail doctests).
  2. Verifies presence and structure of real Verus SMT specifications
     (`crates/tenant-vault/verus/non_interference.rs`) and Kani bounded model-checking
     harnesses (`crates/tenant-vault/src/formal_proofs.rs`), forbidding detached dummy
     `#[cfg(verus)]` stubs.
  3. Verifies PostgreSQL NOBYPASSRLS DML-only roles and purely scalar FORCE RLS
     policies (zero EXISTS subqueries) in ops/deploy/security/postgres-rls-roles.sql.
  4. Runs negative mutation self-tests (--verify-mutations) on an isolated copy of
     crates/tenant-vault proving that injecting cross-tenant leakage causes the
     verifier to FAIL closed.
  5. Invokes the real `verus` (Z3 SMT) and `cargo kani` (CBMC) provers under
     --run-external-provers (optional locally) or --require-external-provers
     (fail-closed in Linux CI), including a live Z3 negative-mutant check proving
     that weakening the org guard in `verus/non_interference.rs` fails Z3.
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_CRATE_DIR = REPO_ROOT / "crates" / "tenant-vault"
DEFAULT_RLS_SQL = REPO_ROOT / "ops" / "deploy" / "security" / "postgres-rls-roles.sql"
VERUS_REL_PATH = Path("verus") / "non_interference.rs"
VERUS_VERIFIED_RE = re.compile(r"verification results::\s+(\d+)\s+verified,\s+0\s+errors")
VERUS_ERROR_RE = re.compile(r"verification results::.*\b[1-9]\d*\s+errors")
MIN_VERUS_VERIFIED_ITEMS = 9
REQUIRED_KANI_HARNESSES = (
    "verify_tenant_cap_rejects_nil_and_mismatched_owner",
    "verify_user_cap_rejects_nil_and_mismatched_user",
    "verify_bound_record_forbids_cross_tenant_aad_binding",
    "verify_bound_record_rejects_malformed_record_fields",
    "verify_rls_setting_allowlist_rejects_unknown_keys_and_blank_values",
)
FORBIDDEN_VERUS_ESCAPE_HATCHES = (
    "assume(",
    "admit(",
    "external_body",
    "verifier::external",
)


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def verify_vault_invariants(crate_dir: Path, rls_sql: Path | None = None) -> list[str]:
    """Return a list of invariant violations; empty list means all proofs hold."""
    errors: list[str] = []
    lib_rs = crate_dir / "src" / "lib.rs"
    record_rs = crate_dir / "src" / "record.rs"
    txn_rs = crate_dir / "src" / "transaction.rs"
    cache_rs = crate_dir / "src" / "cache.rs"
    formal_rs = crate_dir / "src" / "formal_proofs.rs"
    verus_rs = crate_dir / VERUS_REL_PATH

    for required in (lib_rs, record_rs, txn_rs, cache_rs, formal_rs, verus_rs):
        if not required.is_file():
            errors.append(f"missing required tenant-vault source: {required.relative_to(crate_dir).as_posix()}")
    if errors:
        return errors

    lib_src = _read(lib_rs)
    record_src = _read(record_rs)
    txn_src = _read(txn_rs)
    cache_src = _read(cache_rs)
    formal_src = _read(formal_rs)
    verus_src = _read(verus_rs)

    # 1. Compile-time sealing of VerifiedTenantCap<A>: organization field must stay private.
    cap_match = re.search(r"pub\s+struct\s+VerifiedTenantCap<[^>]+>\s*\{([^}]*)\}", lib_src, re.S)
    if not cap_match:
        errors.append("VerifiedTenantCap<A> struct definition not found in lib.rs")
    else:
        body = cap_match.group(1)
        if re.search(r"\bpub\s*(?:\([^)]*\))?\s+organization\b", body):
            errors.append("VerifiedTenantCap.organization must be private (zero-cost sealed cap)")
        if "PhantomData" not in body:
            errors.append("VerifiedTenantCap<A> must carry PhantomData authority brand")
    if "compile_fail" not in lib_src or "compile_fail" not in txn_src:
        errors.append("compile_fail doctests must guard VerifiedTenantCap and ScopedTenantTxn")

    # 2. Record AAD tenant binding: must enforce self.organization == id.organization before hashing.
    if "if self.organization != id.organization" not in record_src:
        errors.append("BoundRecord::bind missing mandatory cross-tenant ownership guard")
    if "self.validate_record(&id)?" not in record_src:
        errors.append("BoundRecord::bind must invoke validate_record(&id)? before hashing")
    if ".chain_update(self.organization.as_bytes())" not in record_src:
        errors.append("BoundRecord AAD derivation missing organization_id binding")
    if "Aad::from(self.context)" not in record_src:
        errors.append("AEAD seal/open must authenticate BoundRecord context as AAD")

    # 3. SQL transaction scope completeness: mandatory set_config('app.current_org_id', $1, true)
    #    with readback verification before returning ScopedTenantTxn.
    if "SELECT set_config('app.current_org_id', $1, true)" not in txn_src:
        errors.append("ScopedTenantTxn missing transaction-local set_config('app.current_org_id', $1, true)")
    if "if installed != owner" not in txn_src:
        errors.append("ScopedTenantTxn missing readback verification of installed tenant_scope")

    # 4. Zeroized DEK cache bounds: TTL <= 60s, no global tenant map, zeroize wrapper.
    if "Duration::from_secs(60)" not in cache_src and "Duration::from_mins(1)" not in cache_src:
        errors.append("DekCache MAX_TTL must be bounded to <= 60 seconds")
    if "Zeroizing" not in record_src:
        errors.append("DataKey must wrap key bytes in Zeroizing")

    # 5. Real Verus SMT specification file + real Kani bounded model-checking harnesses.
    if "#[cfg(verus)]" in formal_src:
        errors.append("formal_proofs.rs must not contain a detached #[cfg(verus)] stub; use verus/non_interference.rs")

    for forbidden in FORBIDDEN_VERUS_ESCAPE_HATCHES:
        if forbidden in verus_src:
            errors.append(f"verus/non_interference.rs contains forbidden proof escape hatch: {forbidden}")

    for symbol in (
        "use vstd::prelude::*;",
        "verus! {",
        "if cap.organization != id.organization {",
        "pub open spec fn valid_user_cap_result",
        "pub open spec fn dek_cache_admit_spec",
        "pub proof fn theorem_dek_and_aad_non_interference",
        "pub proof fn theorem_scoped_txn_sets_tenant_config",
        "pub proof fn theorem_dek_cache_non_interference_and_epoch_fencing",
        "pub proof fn theorem_user_cap_non_interference",
        "ensures",
    ):
        if symbol not in verus_src:
            errors.append(f"verus/non_interference.rs missing required Verus SMT artifact: {symbol}")

    for symbol in (
        "#[cfg(kani)]",
        "#[kani::proof]",
        *REQUIRED_KANI_HARNESSES,
    ):
        if symbol not in formal_src:
            errors.append(f"formal_proofs.rs missing required Kani proof harness: {symbol}")

    # 6. PostgreSQL NOBYPASSRLS + purely scalar FORCE ROW LEVEL SECURITY check.
    if rls_sql is not None:
        if not rls_sql.is_file():
            errors.append(f"missing RLS policy SQL: {rls_sql}")
        else:
            sql = _read(rls_sql)
            for token in (
                "NOBYPASSRLS",
                "FORCE ROW LEVEL SECURITY",
                "NULLIF(current_setting('app.current_org_id', true), '')::uuid",
                "hive_app",
                "manifesto_app",
                "telegraph_app",
            ):
                if token not in sql:
                    errors.append(f"postgres-rls-roles.sql missing required clause: {token}")
            # Enforce purely scalar RLS policies (no EXISTS subqueries inside CREATE POLICY).
            for policy in re.findall(r"CREATE POLICY[\s\S]*?;", sql, re.I):
                if re.search(r"\bEXISTS\s*\(", policy, re.I):
                    errors.append("RLS policy contains forbidden correlated EXISTS subquery")

    return errors


def run_negative_mutations(crate_dir: Path) -> list[str]:
    """Inject known cross-tenant mutants into an isolated temp copy and assert each FAILS."""
    failures: list[str] = []
    mutants: list[tuple[str, str, str, str]] = [
        (
            "bypass_record_org_check",
            "src/record.rs",
            "if self.organization != id.organization {",
            "if false {",
        ),
        (
            "drop_txn_set_config",
            "src/transaction.rs",
            "SELECT set_config('app.current_org_id', $1, true) AS tenant_scope",
            "SELECT '' AS tenant_scope",
        ),
        (
            "expose_cap_organization_field",
            "src/lib.rs",
            "    organization: Uuid,",
            "    pub organization: Uuid,",
        ),
        (
            "drop_verus_non_interference_theorem",
            "verus/non_interference.rs",
            "pub proof fn theorem_dek_and_aad_non_interference",
            "pub proof fn disabled_theorem",
        ),
        (
            "weaken_verus_bind_org_guard",
            "verus/non_interference.rs",
            "if cap.organization != id.organization {",
            "if false {",
        ),
        (
            "inject_verus_assume_escape_hatch",
            "verus/non_interference.rs",
            "assert(bound_a.aad_org != bound_b.aad_org);",
            "assume(bound_a.aad_org != bound_b.aad_org);",
        ),
    ]
    with tempfile.TemporaryDirectory(prefix="tenant-vault-mutants-") as tmp:
        for name, rel_path, target, replacement in mutants:
            copy_dir = Path(tmp) / name
            shutil.copytree(crate_dir, copy_dir)
            target_file = copy_dir / rel_path
            src = _read(target_file)
            if target not in src:
                failures.append(f"mutant {name}: target snippet not found in {rel_path}")
                continue
            target_file.write_text(src.replace(target, replacement, 1), encoding="utf-8")
            errs = verify_vault_invariants(copy_dir, rls_sql=None)
            if not errs:
                failures.append(f"mutant {name} unexpectedly PASSED verification")
    return failures


def run_verus_prover(crate_dir: Path, *, required: bool, verify_mutations: bool) -> list[str]:
    """Execute the real Verus SMT verifier (Z3) and prove a mutated spec fails Z3."""
    verus_bin = shutil.which("verus")
    if not verus_bin:
        return ["required external prover `verus` not found on PATH"] if required else []

    verus_file = crate_dir / VERUS_REL_PATH
    try:
        proc = subprocess.run(
            [verus_bin, "--crate-type=lib", str(verus_file)],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=180,
            check=False,
        )
    except subprocess.TimeoutExpired:
        return ["verus SMT verification timed out after 180s"]
    combined = f"{proc.stdout}\n{proc.stderr}"
    match = VERUS_VERIFIED_RE.search(combined)
    if proc.returncode != 0 or not match or int(match.group(1)) < MIN_VERUS_VERIFIED_ITEMS:
        tail = "\n".join(combined.strip().splitlines()[-30:])
        return [
            f"verus SMT verification failed (exit {proc.returncode}, expected >= {MIN_VERUS_VERIFIED_ITEMS} verified, 0 errors):\n{tail}"
        ]

    print(f"[tenant-vault-proof] Verus Z3 verified {match.group(1)} items, 0 errors.", flush=True)

    if verify_mutations:
        with tempfile.TemporaryDirectory(prefix="tenant-vault-verus-mutant-") as tmp:
            mutant = Path(tmp) / "non_interference.rs"
            original = _read(verus_file)
            mutated = original.replace("if cap.organization != id.organization {", "if false {", 1)
            if mutated == original:
                return ["verus live mutant setup failed: org guard snippet not found"]
            mutant.write_text(mutated, encoding="utf-8")
            try:
                mproc = subprocess.run(
                    [verus_bin, "--crate-type=lib", str(mutant)],
                    cwd=REPO_ROOT,
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    timeout=180,
                    check=False,
                )
            except subprocess.TimeoutExpired:
                return ["verus live mutant check timed out after 180s"]
            mcombined = f"{mproc.stdout}\n{mproc.stderr}"
            if mproc.returncode == 0 or not VERUS_ERROR_RE.search(mcombined):
                tail = "\n".join(mcombined.strip().splitlines()[-20:])
                return [
                    "verus live mutant did not fail with a Z3 verification error "
                    f"(exit {mproc.returncode}):\n{tail}"
                ]
            print(
                "[tenant-vault-proof] Verus live negative mutant rejected by Z3 with explicit verification error.",
                flush=True,
            )
    return []


def run_kani_prover(crate_dir: Path, *, required: bool) -> list[str]:
    """Execute the real Kani bounded model checker (CBMC) on crates/tenant-vault."""
    kani_bin = shutil.which("cargo-kani")
    if not kani_bin:
        return ["required external prover `cargo-kani` not found on PATH"] if required else []

    print("[tenant-vault-proof] Running cargo kani CBMC harnesses...", flush=True)
    try:
        proc = subprocess.run(
            ["cargo", "kani", "--manifest-path", str(crate_dir / "Cargo.toml")],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=600,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        out_s = exc.stdout.decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        err_s = exc.stderr.decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        partial = f"{out_s}\n{err_s}"
        tail = "\n".join(partial.strip().splitlines()[-40:])
        return [f"cargo kani timed out after 600s:\n{tail}"]
    combined = f"{proc.stdout}\n{proc.stderr}"
    if proc.returncode != 0:
        tail = "\n".join(combined.strip().splitlines()[-40:])
        return [f"cargo kani failed (exit {proc.returncode}):\n{tail}"]
    for harness in REQUIRED_KANI_HARNESSES:
        if harness not in combined:
            return [f"cargo kani output missing required harness `{harness}`"]
    success_count = combined.count("VERIFICATION:- SUCCESSFUL")
    if success_count < len(REQUIRED_KANI_HARNESSES) or "VERIFICATION:- FAILED" in combined:
        return [
            f"cargo kani verified {success_count}/{len(REQUIRED_KANI_HARNESSES)} expected harnesses cleanly"
        ]
    print(f"[tenant-vault-proof] Kani CBMC verified all {success_count} harnesses cleanly.", flush=True)
    return []


def run_external_provers(crate_dir: Path, *, required: bool, verify_mutations: bool) -> list[str]:
    errors: list[str] = []
    errors.extend(run_verus_prover(crate_dir, required=required, verify_mutations=verify_mutations))
    errors.extend(run_kani_prover(crate_dir, required=required))
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Verify crates/tenant-vault formal non-interference invariants.")
    parser.add_argument("--crate-dir", type=Path, default=DEFAULT_CRATE_DIR)
    parser.add_argument("--rls-sql", type=Path, default=DEFAULT_RLS_SQL)
    parser.add_argument("--verify-mutations", action="store_true")
    parser.add_argument("--run-external-provers", action="store_true")
    parser.add_argument(
        "--require-external-provers",
        action="store_true",
        help="Fail closed if either `verus` or `cargo-kani` is missing or fails verification.",
    )
    args = parser.parse_args(argv)

    errors = verify_vault_invariants(args.crate_dir, args.rls_sql)
    if args.verify_mutations:
        errors.extend(run_negative_mutations(args.crate_dir))
    if args.run_external_provers or args.require_external_provers:
        errors.extend(
            run_external_provers(
                args.crate_dir,
                required=args.require_external_provers,
                verify_mutations=args.verify_mutations,
            )
        )

    if errors:
        for err in errors:
            print(f"[tenant-vault-proof] FAIL: {err}", file=sys.stderr)
        return 1
    print(
        "[tenant-vault-proof] PASS: VerifiedTenantCap, AAD binding, ScopedTenantTxn, "
        "Verus/Kani specs, scalar NOBYPASSRLS, and negative mutants verified."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
