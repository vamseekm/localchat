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

    def test_uninitialized_worktree_submodule_is_initialized_before_command(self):
        """Check automatic submodule initialization in fresh worktrees, including seed-skip mode."""
        root = Path(__file__).resolve().parents[1]
        local_names = subprocess.check_output(
            ["git", "rev-parse", "--local-env-vars"], cwd=root, text=True,
        ).splitlines()
        repo_env = {key: value for key, value in os.environ.items() if key not in local_names}
        repo_env.update(
            GIT_AUTHOR_NAME="Test",
            GIT_AUTHOR_EMAIL="test@example.com",
            GIT_COMMITTER_NAME="Test",
            GIT_COMMITTER_EMAIL="test@example.com",
        )
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            gitconfig = base / "gitconfig"
            gitconfig.write_text('[protocol "file"]\n\tallow = always\n')
            repo_env["GIT_CONFIG_GLOBAL"] = str(gitconfig)
            upstream, main_tree, worktree = base / "upstream", base / "main", base / "wt"
            subprocess.run(["git", "init", "-q", upstream], check=True, env=repo_env)
            (upstream / "header.h").write_text("#define SUB_OK 1\n")
            subprocess.run(["git", "-C", upstream, "add", "header.h"], check=True, env=repo_env)
            subprocess.run(
                ["git", "-C", upstream, "commit", "-qm", "init"], check=True, env=repo_env,
            )

            subprocess.run(["git", "init", "-q", main_tree], check=True, env=repo_env)
            (main_tree / "scripts").mkdir()
            shutil.copy2(root / "scripts/build-cache.py", main_tree / "scripts/build-cache.py")
            subprocess.run(
                ["git", "-C", main_tree, "submodule", "add", "-q", str(upstream), "deps/sub"],
                check=True, env=repo_env,
            )
            subprocess.run(["git", "-C", main_tree, "add", "."], check=True, env=repo_env)
            subprocess.run(
                ["git", "-C", main_tree, "commit", "-qm", "add submodule"], check=True, env=repo_env,
            )
            subprocess.run(
                ["git", "-C", main_tree, "worktree", "add", "-q", "-b", "wt", str(worktree)],
                check=True, env=repo_env,
            )

            header = worktree / "deps/sub/header.h"
            self.assertFalse(header.is_file())
            env = dict(
                repo_env,
                CARGO_TARGET_DIR=str(worktree / "target"),
                KODSWARM_SKIP_CARGO_TARGET_SEED="1",
                KODSWARM_USE_SCCACHE="0",
            )
            check_cmd = [
                "python3", str(worktree / "scripts/build-cache.py"),
                "python3", "-c", "from pathlib import Path; assert Path('deps/sub/header.h').is_file()",
            ]
            run = subprocess.run(check_cmd, cwd=worktree, env=env, capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertTrue(header.is_file())

            # Re-running with local edits in an initialized submodule must preserve those edits.
            header.write_text("#define SUB_OK 2\n")
            run_again = subprocess.run(
                check_cmd, cwd=worktree, env=env, capture_output=True, text=True,
            )
            self.assertEqual(run_again.returncode, 0, run_again.stderr)
            self.assertEqual(header.read_text(), "#define SUB_OK 2\n")


if __name__ == "__main__":
    unittest.main()
