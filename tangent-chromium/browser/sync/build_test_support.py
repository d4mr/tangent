"""Build the Rust fixture for the native sync tests with the pinned toolchain."""
from pathlib import Path
import shutil
import subprocess
import sys

library, depfile = map(Path, sys.argv[1:])
sync = Path(__file__).resolve().parents[3] / "sync"
target = library.resolve().parent / "sync-test-rust"
subprocess.run(
    ["cargo", "rustc", "--locked", "--release", "--jobs", "2",
     "--target-dir", target, "--example", "sync_test_support", "--",
     "-C", f"link-arg=-Wl,-install_name,@loader_path/{library.name}"],
    cwd=sync / "chromium", check=True,
)
built = target / "release/examples" / library.name
shutil.copyfile(built, library)
# Cargo lists all path dependencies, including the client and the memory server.
inputs = built.with_suffix(".d").read_text().split(": ", 1)[1]
depfile.parent.mkdir(parents=True, exist_ok=True)
depfile.write_text(f"{library}: {inputs}")
