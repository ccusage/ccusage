use std::{
    collections::BTreeSet,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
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

fn manifest(path: &Path, revision: &mut DefaultHasher) -> io::Result<toml::Table> {
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(path)?;
    text.hash(revision);
    text.parse::<toml::Table>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn main() -> io::Result<()> {
    // NOTE(2026-12-25): Adapter versions stay fixed in development. Changes in any transitive reader dependency can change a stored timestamp or usage record.
    let mut revision = DefaultHasher::new();
    let workspace = Path::new("../..");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    fs::read(workspace.join("Cargo.lock"))?.hash(&mut revision);
    let manifest_root = manifest(&workspace.join("Cargo.toml"), &mut revision)?;
    let packages = &manifest_root["workspace"]["dependencies"];
    let mut pending = BTreeSet::from([PathBuf::from("adapters/codex")]);
    let mut seen = BTreeSet::new();
    while let Some(package) = pending.pop_first() {
        if !seen.insert(package.clone()) {
            continue;
        }
        let root = workspace.join(package);
        let package_manifest = manifest(&root.join("Cargo.toml"), &mut revision)?;
        let src = root.join("src");
        println!("cargo:rerun-if-changed={}", src.display());
        hash_sources(&src, &mut revision)?;

        let targets = package_manifest
            .get("target")
            .and_then(toml::Value::as_table)
            .into_iter()
            .flat_map(|targets| targets.values())
            .filter_map(toml::Value::as_table);
        for section in std::iter::once(&package_manifest).chain(targets) {
            let Some(deps) = section.get("dependencies").and_then(toml::Value::as_table) else {
                continue;
            };
            for (name, spec) in deps {
                if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true)
                    && let Some(path) = packages
                        .get(name)
                        .and_then(|pkg| pkg.get("path"))
                        .and_then(toml::Value::as_str)
                {
                    pending.insert(PathBuf::from(path));
                }
            }
        }
    }
    println!(
        "cargo:rustc-env=CCUSAGE_ROLLOUT_REVISION={:016x}",
        revision.finish()
    );
    Ok(())
}
