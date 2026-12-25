//! Gives the library a number that stands for its own source. A device compares it after an update, see `Engine::updated`.

use std::hash::{DefaultHasher, Hasher};
use std::path::{Path, PathBuf};

/// Another one after any change, even of a comment. Nobody can judge for each change whether records are still taken from the account in the same way.
pub fn number(folder: &Path) -> String {
    let (mut files, mut open) = (Vec::new(), vec![folder.to_path_buf()]);
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).expect("the source is readable") {
            let path = entry.expect("the source is readable").path();
            if path.is_dir() { open.push(path) } else { files.push(path) }
        }
    }
    files.sort();
    let mut hash = DefaultHasher::new();
    let mut add = |bytes: &[u8]| {
        hash.write_usize(bytes.len());
        hash.write(bytes);
    };
    for file in &files {
        add(file.strip_prefix(folder).expect("it's in there").to_string_lossy().as_bytes());
        add(&std::fs::read(file).expect("the source is readable"));
    }
    format!("{:016x}", hash.finish())
}

#[allow(dead_code)] // a test only needs the number
fn main() {
    let source = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it")).join("src");
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rustc-env=TANGENT_SYNC_SOURCE={}", number(&source));
}
