"""Verify that the pre-commit gate sees the index, not a local unstaged repair."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ops/ci"))
import pipeline


class StagedInventoryTest(unittest.TestCase):
    def test_partial_commit_cannot_hide_a_missing_registration(self):
        with tempfile.TemporaryDirectory(prefix="inventory test ") as directory:
            root = Path(directory)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}

            def git(*args):
                subprocess.run(["git", *args], cwd=root, env=env, check=True, capture_output=True)

            def check():
                return subprocess.run(
                    [sys.executable, "-B", "ops/ci/staged_inventory.py"],
                    cwd=root, env=env, text=True, capture_output=True, check=False,
                )

            git("init", "-q")
            for name in ("ops/ci/staged_inventory.py", "ops/ci/pipeline.py", ".github/ci/inventory.json"):
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / name, root / name)
            members = []
            for group, packages in pipeline.INVENTORY["packages"].items():
                for name in packages:
                    path = Path(pipeline.GROUPS[group][0]) / name
                    members.append(path.as_posix())
                    (root / path / "src").mkdir(parents=True)
                    (root / path / "src/lib.rs").touch()
                    (root / path / "Cargo.toml").write_text(
                        f'[package]\nname = "{name}"\nversion = "1.0.0"\nedition = "2021"\n',
                        encoding="utf-8",
                    )
            (root / "Cargo.toml").write_text(
                f'[workspace]\nresolver = "2"\nmembers = {json.dumps(members)}\n', encoding="utf-8"
            )
            inventory = root / ".github/ci/inventory.json"
            original = inventory.read_bytes()
            invalid = json.loads(original)
            invalid["packages"]["work-connect"].remove("work-connect-service")
            inventory.write_text(json.dumps(invalid), encoding="utf-8")
            git("add", ".")
            inventory.write_bytes(original)
            rejected = check()
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("Unregistered CI package: work-connect-service", rejected.stderr)
            git("add", ".github/ci/inventory.json")
            inventory.write_text("invalid unstaged edit", encoding="utf-8")
            accepted = check()
            self.assertEqual(accepted.returncode, 0, accepted.stderr)
            self.assertEqual(inventory.read_text(encoding="utf-8"), "invalid unstaged edit")


if __name__ == "__main__":
    unittest.main()
