"""Build the Rust fixture for the native sync tests with the pinned toolchain."""
from pathlib import Path
import shutil
import subprocess
import sys

library, depfile = map(Path, sys.argv[1:])
sync = Path(__file__).resolve().parents[3] / "sync"
# Copy only the native test fixture's Rust sources. Neither the application nor
# the other native targets compile these copies.
import tempfile

original = sync
mutation = tempfile.TemporaryDirectory()
sync = Path(mutation.name).resolve() / "sync"
for crate in ("chromium", "client"):
    shutil.copytree(original / crate / "src", sync / crate / "src")
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copyfile(original / crate / name, sync / crate / name)
for name in ("chromium/examples/sync_test_support.rs", "client/tests/common/memory.rs"):
    (sync / name).parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(original / name, sync / name)
shutil.copyfile(original.parent / "TANGENT_VERSION", sync.parent / "TANGENT_VERSION")


def change(path, before, after):
    file = sync / "chromium/src" / path
    text = file.read_text()
    assert text.count(before) == 1, before
    file.write_text(text.replace(before, after))


def fault(name):
    return f'std::env::var_os("TEST_SERVICE_{name}").is_some()'


gate = 'Event::WorkFinished if !matches!(self.kind, Type::Payments'
change("connection.rs", gate, gate.replace('if !',
    'if (' + fault('WAKE') + ' && self.kind == Type::Preferences) || '
    '(std::env::var_os("BREAK_WAKE").is_some() && self.kind == Type::Payments) || !'))
attach = 'self.set_other(engine, profile, t, &record, named)?;'
change("bridge.rs", attach, 'if std::env::var_os("BREAK_LINK").is_none() { ' + attach + ' }')
commit = 'pub fn commit(&mut self, engine: &mut Engine, profile: &str, t: Type, entities: Vec<Entity>, now: i64) -> Result<Committed, Error> {'
change("bridge.rs", commit, commit + '''
        let entities = entities.into_iter().filter(|e|
            !((''' + fault('DELETE') + ''' && e.deleted)
            || (''' + fault('EDIT') + ''' && e.version > 0)
            || (''' + fault('CREATE') + ''' && e.version == 0)
            || (''' + fault('WORD') + ''' && t == Type::Words))
        ).collect::<Vec<_>>();''')
encode = 'let encode = |entities: Vec<Entity>| entities.into_iter().map(|e| e.write(kind).write()).collect();'
change("connection.rs",encode,encode.replace('.map(|e|', '.filter(|e| !' + fault('GIVE') + ' && (!' + fault('REMOVE') + ' || !e.deleted)).map(|e|'))
change("types.rs", 'm.set(12, on_click.1);','if !' + fault('WITHHOLD') + ' { m.set(12, on_click.1); }')
change("types.rs", 'm.set(3, value["data"].to_string().as_str());','if ' + fault('DATA') + ' { m.set(3, "false"); } else { m.set(3, value["data"].to_string().as_str()); }')
change("own.rs", '"extension-sites" => sites(rest, value)?,','"extension-sites" => if ' + fault('SITES') + ' { json!([]) } else { sites(rest, value)? },')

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
inputs = inputs.replace(str(sync), str(original))
depfile.parent.mkdir(parents=True, exist_ok=True)
depfile.write_text(f"{library}: {inputs}")
