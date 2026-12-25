use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::Path,
};

fn hash_sources(path: &Path, revision: &mut DefaultHasher) -> io::Result<()> {
    #[expect(
        clippy::disallowed_methods,
        reason = "The build script fingerprints crate sources before adapter discovery is available"
    )]
    let mut entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_unstable_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            hash_sources(&path, revision)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            path.hash(revision);
            fs::read(path)?.hash(revision);
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    // NOTE(2026-12-25): Adapter versions stay fixed in development. A change anywhere in the reader or its dependencies can alter a stored record.
    let mut revision = DefaultHasher::new();
    for input in ["../../Cargo.lock", "../../Cargo.toml"] {
        println!("cargo:rerun-if-changed={input}");
        fs::read(input)?.hash(&mut revision);
    }
    for root in [
        ".",
        "../common",
        "../../crates/ccusage-core",
        "../../crates/ccusage-zstd",
    ] {
        let root = Path::new(root);
        let manifest = root.join("Cargo.toml");
        let src = root.join("src");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rerun-if-changed={}", src.display());
        fs::read(manifest)?.hash(&mut revision);
        hash_sources(&src, &mut revision)?;
    }
    println!(
        "cargo:rustc-env=CCUSAGE_ROLLOUT_REVISION={:016x}",
        revision.finish()
    );
    Ok(())
}
