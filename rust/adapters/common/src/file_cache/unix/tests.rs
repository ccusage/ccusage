use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

use ccusage_test_support::Fixture;

use super::{DIRECTORY, FileCache, MAX_PAYLOAD, open_source};

fn fixture() -> (Fixture, PathBuf, PathBuf) {
    let fixture = Fixture::new();
    let path = fixture
        .write_file("source", "private transcript")
        .canonicalize()
        .unwrap();
    let root = path.parent().unwrap().to_owned();
    fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
    (fixture, root, path)
}

#[test]
fn appended_sources_and_incompatible_schemas_invalidate_stored_state() {
    let (_fixture, root, path) = fixture();
    let cache = FileCache::open(&root).unwrap();
    let entry = cache.entry(&path, b"parser-v1").unwrap();
    let mut file = open_source(&path).unwrap();
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();
    entry.store(&file, b"counts");
    let bytes = fs::read(root.join(DIRECTORY).join(entry.name)).unwrap();
    assert!(!bytes.windows(7).any(|w| w == b"private"));
    File::options()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"suffix")
        .unwrap();
    let entry = cache.entry(&path, b"parser-v1").unwrap();
    file.rewind().unwrap();
    assert!(entry.load(&mut file).is_none());
    assert_eq!(file.digest.as_ref().unwrap().len, 0);
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();
    entry.store(&file, b"updated");
    assert_eq!(entry.load(&mut file).unwrap(), b"updated");
    assert!(
        cache
            .entry(&path, b"parser-v2")
            .unwrap()
            .load(&mut file)
            .is_none()
    );
}

#[test]
fn same_length_rewrites_and_concurrent_changes_miss() {
    let (_fixture, root, path) = fixture();
    let cache = FileCache::open(&root).unwrap();
    let entry = cache.entry(&path, b"v1").unwrap();
    let mut file = open_source(&path).unwrap();
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();
    let len = entry.snapshot.len();
    entry.store(&file, b"counts");
    fs::write(&path, "changed transcript").unwrap();
    let current = cache.entry(&path, b"v1").unwrap();
    assert_eq!(current.snapshot.len(), len);
    assert!(current.load(&mut file).is_none());
    fs::write(&path, "short").unwrap();
    current.store(&file, b"stale");
    assert!(cache.entry(&path, b"v1").unwrap().load(&mut file).is_none());
}

#[test]
fn corruption_and_oversize_entries_miss() {
    let (_fixture, root, path) = fixture();
    let cache = FileCache::open(&root).unwrap();
    let entry = cache.entry(&path, b"v1").unwrap();
    let mut file = open_source(&path).unwrap();
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();
    entry.store(&file, b"counts");
    let saved = root.join(DIRECTORY).join(&entry.name);
    let mut bytes = fs::read(&saved).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&saved, bytes).unwrap();
    assert!(entry.load(&mut file).is_none());
    File::options()
        .write(true)
        .open(&saved)
        .unwrap()
        .set_len(MAX_PAYLOAD as u64 + 1024)
        .unwrap();
    assert!(entry.load(&mut file).is_none());
}

#[test]
fn rejects_public_directories_and_links() {
    let (_fixture, root, path) = fixture();
    fs::set_permissions(&root, Permissions::from_mode(0o777)).unwrap();
    assert!(FileCache::open(&root).is_none());
    fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();
    let dir = root.join(DIRECTORY);
    symlink(&root, &dir).unwrap();
    assert!(FileCache::open(&root).is_none());
    fs::remove_file(&dir).unwrap();
    let cache = FileCache::open(&root).unwrap();
    let link = root.join("linked-source");
    symlink(&path, &link).unwrap();
    assert!(super::open_source(&link).is_none());
    assert!(super::open_source(&root).is_none());
    assert!(super::open_source(&path).is_some());
    assert!(cache.entry(&link, b"v1").is_none());
    assert!(cache.entry(&root, b"v1").is_none());
    let entry = cache.entry(&path, b"v1").unwrap();
    let mut file = open_source(&path).unwrap();
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();
    symlink(&path, dir.join(&entry.name)).unwrap();
    assert!(entry.load(&mut file).is_none());
    entry.store(&file, b"counts");
    assert_eq!(fs::read(&path).unwrap(), b"private transcript");
    fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
    assert!(FileCache::open(&root).is_none());
}

#[test]
fn publication_requires_the_entire_source_and_uses_the_bytes_read() {
    let (_fixture, root, path) = fixture();
    let cache = FileCache::open(&root).unwrap();
    let entry = cache.entry(&path, b"v1").unwrap();
    let mut file = open_source(&path).unwrap();
    file.read_exact(&mut [0; 7]).unwrap();
    entry.store(&file, b"partial");
    assert!(!root.join(DIRECTORY).join(&entry.name).exists());
    std::io::copy(&mut file, &mut std::io::sink()).unwrap();

    fs::write(&path, "changed transcript").unwrap();
    let current = cache.entry(&path, b"v1").unwrap();
    current.store(&file, b"old");
    assert!(current.load(&mut file).is_none());
}

#[test]
fn compressed_input_hashes_the_original_frame() {
    use crate::jsonl::{ReadPolicy, ReadSource, read_opened};
    use std::ops::ControlFlow;

    let (_fixture, root, _) = fixture();
    let path = root.join("session.jsonl.zst");
    let compressed = zstd::stream::encode_all(b"1\n".as_slice(), 0).unwrap();
    fs::write(&path, &compressed).unwrap();
    let cache = FileCache::open(&root).unwrap();
    let entry = cache.entry(&path, b"v1").unwrap();
    let mut file = open_source(&path).unwrap();
    let policy = ReadPolicy {
        source: ReadSource::MigratingJsonl,
        ..ReadPolicy::PLAIN
    };
    let result = read_opened(&mut file, &path, None, policy, |line, _, _| {
        assert_eq!(line.raw, b"1\n");
        ControlFlow::<()>::Continue(())
    })
    .unwrap();
    assert_eq!(result, (None, true));
    entry.store(&file, b"one");
    let hit = entry.load(&mut file).unwrap();
    assert_eq!(hit, b"one");
}
