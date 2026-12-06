//! Fingerprints this crate's sources into `SOURCE_HASH`, so a program that
//! saves what the engine read (Norrlog's startup checkpoint) can tell when
//! the code that read it has changed, however the crate was fetched: a
//! path, a git checkout or crates.io.
//!
//! The same file is every crate's build.rs; CI checks they stay identical.
//! A file that cannot be read stops the build, naming it: a fingerprint
//! with a file silently left out would look valid and be wrong.

use std::path::{Path, PathBuf};

fn main() {
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "assets"] {
        let d = root.join(dir);
        if d.is_dir() {
            println!("cargo:rerun-if-changed={dir}");
            walk(&d, &mut files);
        }
    }
    println!("cargo:rerun-if-changed=Cargo.toml");
    files.push(root.join("Cargo.toml"));
    files.sort();
    // FNV-1a over each file's path (from the crate) and contents.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap_or(f)
            .to_string_lossy()
            .replace('\\', "/");
        eat(rel.as_bytes());
        eat(&[0]);
        eat(&read(f));
        eat(&[0]);
    }
    // In a checkout, the members take their dependency versions from the
    // workspace manifest (`workspace = true`), so it counts too. A packaged
    // crate has them written into its own Cargo.toml, already counted.
    let workspace = root.join("../../Cargo.toml");
    if workspace.is_file() {
        println!("cargo:rerun-if-changed=../../Cargo.toml");
        let manifest = read(&workspace);
        if String::from_utf8_lossy(&manifest).contains("[workspace") {
            eat(b"workspace\0");
            eat(&manifest);
        }
    }
    println!("cargo:rustc-env=NORRLOG_SOURCE_HASH={h:016x}");
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("fingerprinting {}: {e}", path.display()))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let rd =
        std::fs::read_dir(dir).unwrap_or_else(|e| panic!("fingerprinting {}: {e}", dir.display()));
    for e in rd {
        let p = e
            .unwrap_or_else(|e| panic!("fingerprinting {}: {e}", dir.display()))
            .path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}
