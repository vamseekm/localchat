"""Run a build with a worktree target and a shared seed for compiled dependencies."""

from contextlib import contextmanager
import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib


@contextmanager
def locked(path):
    """Hold a file lock until the operation finishes or the process exits."""
    with path.open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def copy_tree(source, destination):
    """Clone files on macOS when possible, or copy them with their timestamps."""
    if sys.platform == "darwin":
        result = subprocess.run(["cp", "-cRp", source, destination], stderr=subprocess.DEVNULL)
        if result.returncode == 0:
            return
        shutil.rmtree(destination, ignore_errors=True)
    shutil.copytree(source, destination, symlinks=True)


def publish(target, seed, root):
    """Publish complete Cargo library units. Local builds can contain absolute source paths."""
    packages = tomllib.loads((root / "Cargo.lock").read_text())["package"]
    external = {p["name"] for p in packages if "source" in p}
    external.difference_update(p["name"] for p in packages if "source" not in p)

    # Cargo 1.100 groups fingerprints and compiled files by package and build hash.
    with tempfile.TemporaryDirectory(dir=seed.parent) as staging:
        staged = Path(staging) / "unit"
        for pattern in ("*/build/*", "*/*/build/*"):
            for package in target.glob(pattern):
                if package.name not in external or any(package.glob("*/run")):
                    continue
                for fingerprint in package.glob("*/fingerprint/lib-*.json"):
                    unit = fingerprint.parent.parent
                    destination = seed / unit.relative_to(target)
                    if destination.exists():
                        continue
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    copy_tree(unit, staged)
                    staged.rename(destination)


def clean_git_env(root, env):
    """Drop hook-local Git variables so submodule commands always target this worktree."""
    local_vars = subprocess.check_output(
        ["git", "rev-parse", "--local-env-vars"], cwd=root, text=True
    ).splitlines()
    return {key: value for key, value in env.items() if key not in local_vars}


def configured_submodules(root, env):
    """Return submodule paths declared in .gitmodules, preserving spaces in paths."""
    result = subprocess.run(
        ["git", "config", "--file", ".gitmodules", "--get-regexp", r"^submodule\..*\.path$"],
        cwd=root,
        env=env,
        capture_output=True,
        text=True,
    )
    if result.returncode == 1:
        return []
    result.check_returncode()
    return [line.split(" ", 1)[1] for line in result.stdout.splitlines()]


def has_checkout_files(path):
    """Return True when a submodule directory exists and contains files other than .git."""
    return path.is_dir() and any(entry.name != ".git" for entry in path.iterdir())


def ensure_submodules(root, target, env):
    """Initialize uninitialized or incomplete Git submodules before running Cargo."""
    if not (root / ".gitmodules").is_file():
        return
    target.mkdir(parents=True, exist_ok=True)
    git_env = clean_git_env(root, env)
    with locked(target / ".localchat-submodule-lock"):
        # Collect uninitialized submodules ('-') and configured submodules with no checked-out files.
        status = subprocess.check_output(
            ["git", "submodule", "status", "--"], cwd=root, env=git_env, text=True
        )
        uninitialized = [
            line[1:].split(" ", 1)[1]
            for line in status.splitlines()
            if line.startswith("-")
        ]
        incomplete = [
            path
            for path in configured_submodules(root, git_env)
            if not has_checkout_files(root / path)
        ]
        missing = list(dict.fromkeys([*uninitialized, *incomplete]))
        if not missing:
            return
        # Prefer a fast shallow fetch, falling back to full fetch if the remote rejects shallow SHAs.
        # Pass --force so an incomplete clone already on the pinned commit still checks out its files.
        shallow = subprocess.run(
            ["git", "submodule", "update", "--init", "--force", "--depth", "1", "--", *missing],
            cwd=root,
            env=git_env,
        )
        if shallow.returncode != 0:
            subprocess.run(
                ["git", "submodule", "update", "--init", "--force", "--", *missing],
                cwd=root,
                env=git_env,
                check=True,
            )


def main():
    """Restore a cold target, run the command, and publish after a successful build."""
    root = Path(__file__).resolve().parents[1]
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    env = os.environ.copy()
    env["CARGO_BUILD_BUILD_DIR"] = str(target)
    wrapper = shutil.which("sccache")
    if wrapper and env.get("KODSWARM_USE_SCCACHE") != "0":
        env.update(RUSTC_WRAPPER=wrapper, CARGO_INCREMENTAL="0", SCCACHE_BASEDIRS=str(root))
    elif env.get("KODSWARM_USE_SCCACHE") == "0":
        env.pop("RUSTC_WRAPPER", None)

    ensure_submodules(root, target, env)

    if env.get("KODSWARM_SKIP_CARGO_TARGET_SEED") == "1":
        os.execvpe(sys.argv[1], sys.argv[1:], env)

    common = subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=root
    ).strip()
    repo_id = hashlib.sha256(common).hexdigest()[:12]
    version = subprocess.check_output(["rustc", "-V"], text=True).split()[1]
    data = Path(env.get("KODSWARM_DATA_DIR", Path.home() / ".kodswarm"))
    default_seed = data / "cargo-seeds" / f"localchat-{repo_id}-rustc-{version}-libs"
    seed = (root / env.get("KODSWARM_CARGO_SEED_TARGET_DIR", default_seed)).resolve()
    if seed == target or seed in target.parents or target in seed.parents:
        sys.exit("The seed and Cargo target need separate directories.")

    # The seed lock covers copies only. Separate worktrees can compile at the same time.
    seed.parent.mkdir(parents=True, exist_ok=True)
    target.parent.mkdir(parents=True, exist_ok=True)
    seed_lock = seed.with_name(seed.name + ".lock")
    with locked(seed_lock):
        if seed.is_dir() and (not target.exists() or not any(target.iterdir())):
            with tempfile.TemporaryDirectory(dir=target.parent) as staging:
                staged = Path(staging) / "target"
                copy_tree(seed, staged)
                staged.rename(target)
        target.mkdir(exist_ok=True)

    # Keep a second managed build from changing this target during publication.
    with locked(target / ".localchat-cache-lock"):
        result = subprocess.run(sys.argv[1:], env=env)
        if result.returncode:
            return result.returncode if result.returncode > 0 else 128 - result.returncode
        with locked(seed_lock):
            publish(target, seed, root)
    return 0


if __name__ == "__main__":
    sys.exit(main())
