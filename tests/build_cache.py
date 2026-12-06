"""Check the build cache through the public just recipes in two temporary Git worktrees."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib
import unittest


class BuildCacheTest(unittest.TestCase):
    def test_second_worktree_reuses_dependency_and_runs_its_own_backend(self):
        """Check first-build seeding, source isolation, target overrides, and warm-up."""
        root = Path(__file__).resolve().parents[1]
        packages = tomllib.loads((root / "Cargo.lock").read_text())["package"]
        version = next(p["version"] for p in packages if p["name"] == "itoa")
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            first, second = base / "first", base / "second"
            # Keep hook-local Git paths out of the temporary repositories.
            local_names = subprocess.check_output(
                ["git", "rev-parse", "--local-env-vars"], cwd=root, text=True,
            ).splitlines()
            repo_env = {key: value for key, value in os.environ.items() if key not in local_names}
            subprocess.run(["git", "init", "-q", first], check=True, env=repo_env)
            subprocess.run(
                ["git", "-C", first, "worktree", "add", "--orphan", "-b", "second", second],
                check=True, capture_output=True, env=repo_env,
            )
            seed = base / "shared seed"
            env = dict(
                repo_env, KODSWARM_CARGO_SEED_TARGET_DIR=str(seed),
                CARGO_TARGET_DIR=str(base / "inherited"), KODSWARM_USE_SCCACHE="0",
                KODSWARM_SKIP_CARGO_TARGET_SEED="0", CARGO_NET_OFFLINE="true",
                CARGO_TERM_VERBOSE="true",
            )
            for tree in (first, second):
                # A different local binary in each tree exposes stale application output.
                (tree / "scripts").mkdir()
                (tree / "src").mkdir()
                for name in ("justfile", "scripts/build-cache.py", "rust-toolchain.toml"):
                    shutil.copy2(root / name, tree / name)
                (tree / "Cargo.toml").write_text(
                    '[package]\nname="backend"\nversion="0.1.0"\nedition="2024"\n'
                    f'[dependencies]\nitoa="={version}"\n'
                )
                (tree / "src/main.rs").write_text(
                    f'fn main() {{ println!("{tree.name} {{}}", itoa::Buffer::new().format(7)); }}'
                )
                env["KODSWARM_CARGO_TARGET_DIR"] = str(tree / "build output")
                run = subprocess.run(
                    ["just", "backend"], cwd=tree, env=env, capture_output=True, text=True,
                )
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual(run.stdout.strip(), f"{tree.name} 7")
                self.assertTrue((seed / "debug/build/itoa").is_dir())
                self.assertFalse((seed / "debug/build/backend").exists())
                if tree == second:
                    self.assertIn("Fresh itoa", run.stderr)
            # Warming a changed worktree must rebuild its app and preserve the first binary.
            (second / "src/main.rs").write_text(
                'fn main() { println!("updated {}", itoa::Buffer::new().format(8)); }'
            )
            warm = subprocess.run(
                ["just", "warm-rust-cache"], cwd=second, env=env, capture_output=True, text=True,
            )
            self.assertEqual(warm.returncode, 0, warm.stderr)
            for tree, expected in ((first, "first 7"), (second, "updated 8")):
                binary = tree / "build output/debug/backend"
                self.assertEqual(subprocess.check_output([binary], text=True).strip(), expected)
            self.assertFalse((base / "inherited").exists())


if __name__ == "__main__":
    unittest.main()
