"""Build the Rust fixture for the native sync tests with the pinned toolchain."""
from pathlib import Path
import shutil
import subprocess
import sys

library, depfile = map(Path, sys.argv[1:])
sync = Path(__file__).resolve().parents[3] / "sync"
target = library.resolve().parent / "sync-test-rust"
# Build the native test library from disposable sources. The application
# and the source tree use the normal crates throughout.
import tempfile

original = sync
tmp = tempfile.TemporaryDirectory()
sync = Path(tmp.name).resolve() / "sync"
for crate in ("chromium", "client"):
    shutil.copytree(original / crate / "src", sync / crate / "src")
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copyfile(original / crate / name, sync / crate / name)
for name in ("chromium/examples/sync_test_support.rs", "client/tests/common/memory.rs"):
    (sync / name).parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(original / name, sync / name)
shutil.copyfile(original.parent / "TANGENT_VERSION", sync.parent / "TANGENT_VERSION")


def change(path, before, after):
    file = sync / path
    text = file.read_text()
    assert text.count(before) == 1, before
    file.write_text(text.replace(before, after))


worker = "chromium/src/connection.rs"
gate = next(line.strip() for line in (sync / worker).read_text().splitlines()
            if "Event::WorkFinished if" in line and "Type::Payments" in line)
change(worker, gate, gate.replace(" => ", ' || (self.kind == Type::Payments && std::env::var_os("BREAK_WAKE").is_some()) => '))
bridge = "chromium/src/bridge.rs"
attach = next(line.strip() for line in (sync / bridge).read_text().splitlines()
              if "self.set_" in line and "&record," in line and line.endswith(")?;"))
change(bridge, attach, 'if std::env::var_os("BREAK_LINK").is_none() { ' + attach + ' }')
change("client/src/join.rs",
       "for altogether in [true, false] {",
       'for altogether in [true, false] { if altogether && std::env::var_os("BREAK_PAIRS").is_some() { continue; }')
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
inputs = inputs.replace(str(sync.parent), str(original.parent))
tmp.cleanup()
depfile.parent.mkdir(parents=True, exist_ok=True)
depfile.write_text(f"{library}: {inputs}")
