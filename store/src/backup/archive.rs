//! Local-only K10 archives. A directory rename commits the pair, never a plain dump.
//! RustCrypto STREAM supplies counters and an authenticated end-of-stream marker.
mod files;
pub use files::init_dir;

use chacha20poly1305::{
    XChaCha20Poly1305,
    aead::stream::{DecryptorBE32, EncryptorBE32},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const IO: &str = "Lỗi đọc/ghi bản sao lưu. Kiểm tra quyền và dung lượng đĩa.";
const KEY: &str = "Cần V2_BACKUP_KEY riêng gồm 64 ký tự hex ngẫu nhiên.";
const AUTH: &str = "Không xác thực được bản sao lưu. Kiểm tra khóa và tính toàn vẹn.";
const FORMAT: &str = "Bản sao lưu không đúng định dạng hoặc phiên bản migration không tương thích.";
const SHA: &str = "SHA-256 không khớp với tệp đã mã hóa.";
const DATA: &str = "data.enc";
const META: &str = "manifest.json";
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const KEEP: usize = 14;
const VERSION: u8 = 1;

pub(super) struct Key(Zeroizing<[u8; 32]>);

impl Key {
    pub(super) fn from_env() -> Result<Self> {
        let value = Zeroizing::new(std::env::var("V2_BACKUP_KEY").map_err(|_| KEY)?);
        Self::parse(&value)
    }

    fn parse(s: &str) -> Result<Self> {
        let mut raw = Zeroizing::new([0; 32]);
        hex::decode_to_slice(s, &mut *raw).map_err(|_| KEY)?;
        if *raw == [0; 32] {
            return Err(KEY);
        }
        Ok(Self(raw))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u8,
    created_unix_ns: u64,
    migration: i32,
    nonce: String,
    sha256: String,
}

impl Manifest {
    fn name(&self) -> String {
        format!("mdv2-{:020}-{}", self.created_unix_ns, self.nonce)
    }

    // The filename covers creation time and the entire random nonce. The hash
    // itself is independently recomputed over the authenticated ciphertext.
    fn aad(&self) -> String {
        format!(
            "minhduc-backup:{}:{}:{}",
            self.format,
            self.migration,
            self.name()
        )
    }
}

pub(super) struct Pending {
    file: File,
    stage: files::Stage,
    _lock: File,
    manifest: Manifest,
    stream: EncryptorBE32<XChaCha20Poly1305>,
    block: Zeroizing<Vec<u8>>,
    digest: Sha256,
    failed: bool,
}

impl Pending {
    pub(super) fn new(root: &Path, key: &Key) -> Result<Self> {
        let lock = files::lock(root)?;
        // XChaCha20 has a 24-byte nonce; BE32 owns the last 5 bytes.
        let mut nonce = [0; 19];
        getrandom::fill(&mut nonce).map_err(|_| "Không sinh được nonce an toàn.")?;
        let manifest = Manifest {
            format: VERSION,
            created_unix_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| FORMAT)?
                .as_nanos()
                .try_into()
                .map_err(|_| FORMAT)?,
            migration: crate::LATEST,
            nonce: hex::encode(nonce),
            sha256: String::new(),
        };
        let stage = files::Stage::new(root, &manifest.name())?;
        Ok(Self {
            file: files::create(&stage.path.join(DATA))?,
            stage,
            _lock: lock,
            stream: EncryptorBE32::new((&*key.0).into(), (&nonce).into()),
            manifest,
            block: Zeroizing::new(Vec::with_capacity(CHUNK + TAG)),
            digest: Sha256::new(),
            failed: false,
        })
    }

    pub(super) fn finish(self, key: &Key, preserve_source: bool) -> Result<PathBuf> {
        self.publish(key, preserve_source, |checked| {
            super::data::validate(&mut io::BufReader::new(checked.reader()?)).map_err(|_| FORMAT)
        })
    }

    fn publish(
        mut self,
        key: &Key,
        preserve_source: bool,
        validate: impl FnOnce(&mut Verified) -> Result<()>,
    ) -> Result<PathBuf> {
        if self.failed {
            return Err(IO);
        }
        // Even exact multiples of CHUNK end with a short authenticated record.
        self.stream
            .encrypt_last_in_place(self.manifest.aad().as_bytes(), &mut *self.block)
            .map_err(|_| AUTH)?;
        self.file.write_all(&self.block).map_err(|_| IO)?;
        self.digest.update(&self.block);
        self.file.sync_all().map_err(|_| IO)?;
        drop(self.file);

        self.manifest.sha256 = hex::encode(self.digest.finalize());
        let mut meta = files::create(&self.stage.path.join(META))?;
        meta.write_all(&serde_json::to_vec(&self.manifest).map_err(|_| FORMAT)?)
            .map_err(|_| IO)?;
        meta.sync_all().map_err(|_| IO)?;
        drop(meta);

        let name = self.manifest.name();
        // Read back exactly what was persisted, including the terminal tag.
        validate(&mut check(&self.stage.path, &name, key)?)?;
        let path = self.stage.publish(&name)?;
        // A safety snapshot must not evict itself or the input still being restored.
        if !preserve_source && prune(&path, key).is_err() {
            eprintln!(
                "Đã công bố bản sao lưu nhưng không dọn hết bản cũ. Kiểm tra thư mục sao lưu."
            );
        }
        Ok(path)
    }
}

impl Write for Pending {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other(IO));
        }
        let n = input.len().min(CHUNK - self.block.len());
        self.block.extend_from_slice(&input[..n]);
        if self.block.len() == CHUNK {
            // A failed partial write must poison the whole archive.
            self.failed = true;
            self.stream
                .encrypt_next_in_place(self.manifest.aad().as_bytes(), &mut *self.block)
                .map_err(|_| io::Error::other(AUTH))?;
            self.file.write_all(&self.block)?;
            self.digest.update(&self.block);
            self.block.clear();
            self.failed = false;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.failed {
            Err(io::Error::other(IO))
        } else {
            Ok(())
        }
    }
}

pub(super) struct Verified {
    file: File,
    key: Key,
    nonce: [u8; 19],
    aad: String,
}

impl Verified {
    // Always rewind the same file handle. Never reopen the requested pathname
    // between preflight and transactional restore, and recheck each tag.
    pub(super) fn reader(&mut self) -> Result<impl Read + '_> {
        self.file.rewind().map_err(|_| IO)?;
        Ok(Reader {
            file: &mut self.file,
            stream: Some(DecryptorBE32::new(
                (&*self.key.0).into(),
                (&self.nonce).into(),
            )),
            aad: self.aad.as_bytes(),
            block: Zeroizing::new(Vec::with_capacity(CHUNK + TAG)),
            offset: 0,
            failed: false,
        })
    }
}

struct Reader<'a> {
    file: &'a mut File,
    stream: Option<DecryptorBE32<XChaCha20Poly1305>>,
    aad: &'a [u8],
    block: Zeroizing<Vec<u8>>,
    offset: usize,
    failed: bool,
}

impl Read for Reader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other(AUTH));
        }
        if output.is_empty() {
            return Ok(0);
        }
        if self.offset == self.block.len() {
            let Some(mut cipher) = self.stream.take() else {
                return Ok(0);
            };
            self.failed = true;
            self.offset = 0;
            self.block.clear();
            Read::by_ref(self.file)
                .take((CHUNK + TAG) as u64)
                .read_to_end(&mut self.block)?;
            if self.block.len() == CHUNK + TAG {
                cipher
                    .decrypt_next_in_place(self.aad, &mut *self.block)
                    .map_err(|_| io::Error::other(AUTH))?;
                self.stream = Some(cipher);
            } else {
                cipher
                    .decrypt_last_in_place(self.aad, &mut *self.block)
                    .map_err(|_| io::Error::other(AUTH))?;
            }
            self.failed = false;
        }
        let n = output.len().min(self.block.len() - self.offset);
        output[..n].copy_from_slice(&self.block[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}

pub(super) fn verify(path: &Path, key: &Key) -> Result<Verified> {
    files::vault(path.parent().ok_or(FORMAT)?)?;
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(FORMAT)?;
    check(path, name, key)
}

fn check(path: &Path, expected_name: &str, key: &Key) -> Result<Verified> {
    files::private(path, true)?;
    let mut bytes = Vec::new();
    files::open(&path.join(META))?
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() > 4096 {
        return Err(FORMAT);
    }
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| FORMAT)?;
    if m.format != VERSION || m.migration != crate::LATEST || m.name() != expected_name {
        return Err(FORMAT);
    }
    let mut nonce = [0; 19];
    hex::decode_to_slice(&m.nonce, &mut nonce).map_err(|_| FORMAT)?;
    let mut file = files::open(&path.join(DATA))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf).map_err(|_| IO)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    if hex::encode(hasher.finalize()) != m.sha256 {
        return Err(SHA);
    }
    let mut verified = Verified {
        file,
        nonce,
        aad: m.aad(),
        key: Key(key.0.clone()),
    };
    io::copy(&mut verified.reader()?, &mut io::sink()).map_err(|_| AUTH)?;
    Ok(verified)
}

pub(super) fn prune_after_safety(archive: &Path, key: &Key) {
    let run = || {
        let _lock = files::lock(archive.parent().ok_or(IO)?)?;
        verify(archive, key)?;
        prune(archive, key)
    };
    if run().is_err() {
        eprintln!("Đã công bố bản sao an toàn nhưng chưa dọn hết bản cũ. Kiểm tra kho.");
    }
}

fn prune(newest: &Path, key: &Key) -> Result<()> {
    let root = newest.parent().ok_or(IO)?;
    let mut older = Vec::new();
    for entry in root.read_dir().map_err(|_| IO)? {
        let entry = entry.map_err(|_| IO)?;
        if entry.path() != newest
            && entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("mdv2-"))
        {
            older.push(entry.path());
        }
    }
    if older.len() < KEEP {
        return Ok(());
    }
    older.sort_unstable();
    // Invalid, foreign or untrusted entries do not count towards the limit.
    // Never recursively remove a directory, even with a valid signed name.
    let mut count = 1;
    for path in older.into_iter().rev() {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if check(&path, name, key).is_err() || !files::only_pair(&path)? {
            continue;
        }
        count += 1;
        if count > KEEP {
            files::remove_pair(&path)?;
        }
    }
    files::sync(root)
}

#[cfg(test)]
mod tests;
