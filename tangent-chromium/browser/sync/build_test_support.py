"""Build the Rust fixture for the native sync tests with the pinned toolchain."""
from pathlib import Path
import shutil
import subprocess
import sys

archive, depfile = map(Path, sys.argv[1:])
sync = Path(__file__).resolve().parents[3] / "sync"
target = archive.resolve().parent / "sync-test-rust"
subprocess.run(
    ["cargo", "build", "--locked", "--release", "--jobs", "2",
     "--target-dir", target, "--example", "sync_test_support"],
    cwd=sync / "chromium", check=True,
)
built = target / "release/examples" / archive.name
shutil.copyfile(built, archive)
# Cargo lists all path dependencies, including the client and the memory server.
inputs = built.with_suffix(".d").read_text().split(": ", 1)[1]
depfile.write_text(f"{archive}: {inputs}")
