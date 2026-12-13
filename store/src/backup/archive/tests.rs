use super::*;
use std::fs;
use tempfile::TempDir;

fn key() -> Key {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).unwrap();
    Key::parse(&hex::encode(bytes)).unwrap()
}

fn vault() -> (TempDir, PathBuf, Key) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("vault");
    init_dir(&root).unwrap();
    (temp, root, key())
}

// Opaque byte fixtures test the envelope independently from the PostgreSQL
// row validator. The CLI roundtrip test exercises both together.
fn write(root: &Path, key: &Key, data: &[u8], safety: bool) -> PathBuf {
    let mut pending = Pending::new(root, key).unwrap();
    for part in data.chunks(1777) {
        pending.write_all(part).unwrap();
    }
    pending.publish(key, safety, |_| Ok(())).unwrap()
}

fn list(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = root
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    paths
}

#[test]
fn strict_key_and_authenticated_stream_boundaries() {
    for invalid in ["", "123", &"z".repeat(64), &"0".repeat(64)] {
        assert!(Key::parse(invalid).is_err());
    }
    let (_temp, root, k) = vault();
    for size in [0, CHUNK, 2 * CHUNK + 367] {
        let bytes = vec![77; size];
        let path = write(&root, &k, &bytes, false);
        let mut verified = verify(&path, &k).unwrap();
        for _ in 0..2 {
            let mut recovered = Vec::new();
            verified
                .reader()
                .unwrap()
                .read_to_end(&mut recovered)
                .unwrap();
            assert_eq!(recovered, bytes);
        }
    }
}

#[test]
fn recomputed_checksum_cannot_mask_tampering_or_truncation() {
    let (_temp, root, k) = vault();
    let path = write(&root, &k, &vec![7; CHUNK], false);
    let data = path.join(DATA);
    let metadata = path.join(META);
    let original = fs::read(&data).unwrap();
    let mut m: Manifest = serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
    assert_eq!(m.sha256, hex::encode(Sha256::digest(&original)));
    assert_eq!(verify(&path, &key()).err(), Some(AUTH));
    let mut modified = original.clone();
    modified[CHUNK / 2] ^= 1;
    fs::write(&data, &modified).unwrap();
    assert_eq!(verify(&path, &k).err(), Some(SHA));

    for bytes in [
        modified,
        original[..CHUNK + TAG].to_vec(),     // missing terminal tag
        [original.as_slice(), &[0]].concat(), // trailing garbage
    ] {
        fs::write(&data, &bytes).unwrap();
        m.sha256 = hex::encode(Sha256::digest(&bytes));
        fs::write(&metadata, serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(verify(&path, &k).err(), Some(AUTH));
    }
    fs::write(&data, &original).unwrap();
    m.sha256 = hex::encode(Sha256::digest(&original));
    m.migration += 1;
    fs::write(&metadata, serde_json::to_vec(&m).unwrap()).unwrap();
    assert_eq!(verify(&path, &k).err(), Some(FORMAT));
    m.migration = crate::LATEST;
    m.created_unix_ns -= 1;
    fs::write(&metadata, serde_json::to_vec(&m).unwrap()).unwrap();
    let moved = root.join(m.name());
    fs::rename(path, &moved).unwrap();
    assert_eq!(verify(&moved, &k).err(), Some(AUTH));
}

#[test]
fn partial_invalid_or_competing_writes_never_publish() {
    let (_temp, root, k) = vault();
    let mut pending = Pending::new(&root, &k).unwrap();
    pending.write_all(&vec![88; CHUNK + 1]).unwrap();
    assert!(Pending::new(&root, &k).is_err());
    drop(pending);
    assert!(list(&root).is_empty());

    let mut pending = Pending::new(&root, &k).unwrap();
    pending.write_all(b"not a PostgreSQL image").unwrap();
    assert_eq!(pending.finish(&k, false).err(), Some(FORMAT));
    assert!(list(&root).is_empty());
}

#[test]
fn retention_protects_only_verified_backups_and_never_deletes_foreign_files() {
    let (_temp, root, k) = vault();
    let foreign = root.join("mdv2-foreign");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("keep"), b"other").unwrap();
    let mut paths: Vec<_> = (0..KEEP)
        .map(|i| write(&root, &k, &[i as u8], false))
        .collect();
    let before = list(&root);
    let mut failed = Pending::new(&root, &k).unwrap();
    failed.write_all(b"incomplete").unwrap();
    assert!(failed.finish(&k, false).is_err());
    assert_eq!(list(&root), before);

    paths.push(write(&root, &k, b"next", false));
    paths.sort();
    assert!(!paths.remove(0).exists());
    let safety = write(&root, &k, b"safety", true);
    assert!(paths.iter().all(|p| p.exists()));
    prune_after_safety(&safety, &k);
    assert!(!paths.remove(0).exists());
    assert!(paths.iter().all(|p| p.exists()));
    assert!(verify(&safety, &k).is_ok());
    assert_eq!(list(&root).len(), KEEP + 1);
    assert_eq!(fs::read(foreign.join("keep")).unwrap(), b"other");
}

#[cfg(unix)]
#[test]
fn unix_permissions_links_and_untrusted_paths_fail_closed() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (tmp, root, k) = vault();
    let alias = tmp.path().join("alias");
    symlink(&root, &alias).unwrap();
    assert!(Pending::new(&alias, &k).is_err());
    assert!(init_dir(Path::new("relative")).is_err());
    assert!(init_dir(&root.join("../elsewhere")).is_err());
    let path = write(&root, &k, b"fixture", false);
    for (item, expected) in [
        (&root, 0o700),
        (&path, 0o700),
        (&path.join(DATA), 0o600),
        (&path.join(META), 0o600),
    ] {
        assert_eq!(
            item.metadata().unwrap().permissions().mode() & 0o777,
            expected
        );
    }
    fs::hard_link(path.join(DATA), root.join("copy")).unwrap();
    assert!(verify(&path, &k).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Pending::new(&root, &k).is_err());
}

#[cfg(windows)]
#[test]
fn windows_refuses_unc_before_io() {
    assert!(init_dir(Path::new(r"\\server.invalid\share\vault")).is_err());
}
