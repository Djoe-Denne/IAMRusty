"""Run the CI package check against the Git index, including partial commits."""

from pathlib import Path
import subprocess
import sys
import tempfile


def check_index(root: Path) -> int:
    # Cargo discovers implicit lib, bin and test targets from the filesystem.
    # Export their staged paths too, but never copy the vault, .env or build output.
    paths = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--", ":(glob)**/Cargo.toml",
         "Cargo.lock", "rust-toolchain.toml", ":(glob)**/*.rs",
         "ops/ci/pipeline.py", ".github/ci/inventory.json"],
        cwd=root, stdout=subprocess.PIPE, check=True,
    ).stdout
    with tempfile.TemporaryDirectory(prefix="ci-index-") as directory:
        snapshot = Path(directory)
        subprocess.run(
            ["git", "checkout-index", "-z", "--stdin", f"--prefix={snapshot.as_posix()}/"],
            cwd=root, input=paths, check=True,
        )
        return subprocess.run(
            [sys.executable, "-B", "ops/ci/pipeline.py", "inventory"],
            cwd=snapshot, check=False,
        ).returncode


if __name__ == "__main__":
    sys.exit(check_index(Path(__file__).resolve().parents[2]))
