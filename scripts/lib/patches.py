"""Chromium patch series. Only the tree switch publishes a replay to src/."""

import json
from pathlib import Path
import subprocess


def owning_repo(chromium_src: Path, path: str) -> tuple[str, str]:
    """The repository that tracks `path`: its directory under chromium/src
    ("" for chromium/src itself) and `path` inside it.

    A nested repository is the deepest ancestor directory with its own
    `.git`: a stat per ancestor, never a git process.
    """
    parts = Path(path).parts
    for depth in range(len(parts) - 1, 0, -1):
        prefix = Path(*parts[:depth])
        if (chromium_src / prefix / ".git").exists():
            return prefix.as_posix(), Path(*parts[depth:]).as_posix()
    return "", path


def unique_entries(pairs):
    if len(pairs) != len(dict(pairs)):
        raise ValueError("duplicate patch name")
    return dict(pairs)


def series(root: Path) -> list[Path]:
    directory = root / "tangent-chromium/patches"
    manifest = json.loads((directory / "manifest.json").read_text(),
                          object_pairs_hook=unique_entries)
    if not isinstance(manifest, dict) or any(
        Path(name).name != name or not isinstance(reason, str) or not reason.strip()
        for name, reason in manifest.items()
    ):
        raise ValueError("expected patch basenames with a purpose")
    patches = [directory / name for name in manifest]
    if not patches or any(p.is_symlink() for p in patches) or set(patches) != set(directory.glob("*.patch")):
        raise RuntimeError(f"{directory}: manifest and patch files disagree")
    return patches


def targets(root: Path) -> set[str]:
    # Let Git parse the patch format, including non-C++ and nested DEPS paths.
    result = subprocess.run(
        ["git", "apply", "--numstat", "-z", *series(root)], cwd="/",
        check=True, stdout=subprocess.PIPE)
    paths = set()
    for record in result.stdout.rstrip(b"\0").split(b"\0"):
        path = record.split(b"\t", 2)[2].decode()
        if (not path or Path(path).is_absolute() or ".." in Path(path).parts
                or path.startswith("tangent/") or path in paths):
            raise RuntimeError(f"unsafe or multiply owned Chromium path: {path}")
        paths.add(path)
    return paths


def apply(root: Path, tree: Path, *, pristine: bool = False) -> None:
    """Check every independent subsystem before applying anything to staging."""
    targets(root)  # Check ownership even when replay is called directly.
    pending = []
    failures = []
    for patch in series(root):
        command = ["git", "apply", "--no-index", "--whitespace=nowarn"]
        check = subprocess.run([*command, "--check", patch], cwd=tree,
                               capture_output=True, text=True)
        if not check.returncode:
            pending.append(patch)
        elif pristine or subprocess.run(
            [*command, "--reverse", "--check", patch], cwd=tree,
            capture_output=True,
        ).returncode:
            failures.append(f"{patch.name}: {check.stderr.strip()}")
    if failures:
        raise RuntimeError("\n".join(failures))
    if pending:
        subprocess.run([*command, *pending], cwd=tree, check=True)
