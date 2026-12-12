# Cargo inventory and formatting pre-commit hook

The repository hook in `.githooks/pre-commit` checks Rust package registration
before formatting. When a manifest, lockfile, CI inventory, validator or hook is
staged, it uses Python 3 and Git to export the staged workspace manifests,
Rust targets and inventory to a temporary directory. It runs the same
`validate_inventory` check as CI, using `cargo metadata --locked --no-deps`.
An unstaged fix does not make an invalid commit pass. The existing formatting
check still applies to the working tree.

Run `python -B ops/ci/staged_inventory.py` to check the index directly, or
`python -B ops/ci/pipeline.py inventory` to check the working tree.
See [CI service lanes](guides/ci-cache-and-service-lanes.md) for registration.

## One-Time Setup

From the repository root, point Git at the versioned hooks directory:

```bash
git config core.hooksPath .githooks
```

This setting is local to your clone.

On macOS or Linux, make the hook executable if Git reports that it was ignored:

```bash
chmod +x .githooks/pre-commit
```

## What The Hook Checks

After any required inventory validation, Git runs:

```bash
cargo fmt --all -- --check
```

If formatting is wrong, the commit stops. Fix it with:

```bash
cargo fmt
```

Then stage the formatted files and commit again.

## Manual Verification

Run the same check any time:

```bash
cargo fmt --all -- --check
```
