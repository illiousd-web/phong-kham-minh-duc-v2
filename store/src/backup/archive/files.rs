//! An archive lives on the server's own disk, outside Git. Never follow a
//! symlink, junction, or path supplied in a manifest. No recursive deletions.
use super::{DATA, IO, META, Result};
use std::{
    fs::{self, File, OpenOptions},
    path::{Component, Path, PathBuf},
};

const PATH: &str = "Cần đường dẫn tuyệt đối ngoài Git trên ổ cố định cục bộ, không qua liên kết.";
const MODE: &str = "Quyền kho sao lưu không an toàn. Dùng tài khoản sở hữu và thư mục riêng.";
const BUSY: &str = "Kho sao lưu đang bận hoặc không thể khóa độc quyền.";

#[cfg(windows)]
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem as win;

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
fn fixed(path: &Path) -> Result<()> {
    use std::path::Prefix;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(PATH);
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(PATH); // including UNC
    };
    // Standard OS paths only; no alternate streams or ambiguous Win32 names.
    for part in path.components() {
        if let Component::Normal(name) = part {
            let name = name.to_str().ok_or(PATH)?;
            if name.contains(':') || name.ends_with(['.', ' ']) {
                return Err(PATH);
            }
        }
    }
    let disk = [u16::from(letter), 58, 92, 0];
    // SAFETY: a live NUL-terminated drive root "X:\". DRIVE_FIXED = 3.
    if unsafe { win::GetDriveTypeW(disk.as_ptr()) } != 3 {
        return Err(PATH);
    }
    Ok(())
}

#[cfg(windows)]
fn acl(path: &Path, create: bool) -> Result<()> {
    // Same protected owner-only ACL and verification as the local TLS CLI.
    let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or(MODE)?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let ok = std::process::Command::new(exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../../../../api/src/tls/acl.ps1"),
        ])
        .env("V2_CHECK_PATH", path)
        .env("V2_CHECK_MODE", if create { "create" } else { "check" })
        .env_remove("V2_BACKUP_KEY")
        .env_remove("V2_DATABASE_URL")
        .env_remove("PGPASSWORD")
        .output()
        .is_ok_and(|out| out.status.success());
    if !ok {
        return Err(MODE);
    }
    Ok(())
}

fn regular(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let m = path.symlink_metadata().map_err(|_| PATH)?;
    if (dir && !m.is_dir()) || (!dir && !m.is_file()) {
        return Err(PATH);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & win::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(PATH);
        }
    }
    Ok(m)
}

fn outside(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(PATH);
    }
    #[cfg(windows)]
    fixed(path)?;
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        if part == Component::ParentDir {
            return Err(PATH);
        }
        if let Component::Normal(_) = part {
            regular(&current, true)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let ancestor = current.metadata().map_err(|_| PATH)?;
                let mode = ancestor.mode();
                if (ancestor.uid() != 0 && ancestor.uid() != rustix::process::geteuid().as_raw())
                    || (mode & 0o022 != 0 && mode & 0o1000 == 0)
                {
                    return Err(PATH);
                }
            }
            let git = current.join(".git");
            // As in the TLS helper, empty synthetic .git mounts are not checkouts.
            match git.symlink_metadata() {
                Ok(_) => {
                    regular(&git, true)?;
                    if git.read_dir().map_err(|_| PATH)?.next().is_some() {
                        return Err(PATH);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(PATH),
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // On Unix accept only the system volume. Linux test runners may use
        // a separate local tmpfs; never accept NFS, CIFS or removable mounts.
        let system = fs::metadata("/").map_err(|_| PATH)?.dev();
        let local = path.metadata().map_err(|_| PATH)?.dev() == system;
        #[cfg(target_os = "linux")]
        let local = local || rustix::fs::statfs(path).map_err(|_| PATH)?.f_type == 0x01021994;
        if !local {
            return Err(PATH);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn owner(m: &fs::Metadata, dir: bool) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    if m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o7777 != if dir { 0o700 } else { 0o600 }
        || (!dir && m.nlink() != 1)
    {
        return Err(MODE);
    }
    Ok(())
}

pub(super) fn private(path: &Path, dir: bool) -> Result<()> {
    let _meta = regular(path, dir)?;
    #[cfg(unix)]
    owner(&_meta, dir)?;
    #[cfg(windows)]
    {
        acl(path, false)?;
    }
    Ok(())
}

pub(super) fn vault(path: &Path) -> Result<()> {
    outside(path)?;
    private(path, true)
}

fn create_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(false)
        .create(path)
        .map_err(|_| "Không tạo được thư mục sao lưu mới. Kiểm tra tên và quyền.")?;
    #[cfg(windows)]
    let protected = acl(path, true);
    #[cfg(unix)]
    let protected = private(path, true);
    if protected.is_err() {
        // No staging guard exists yet. Only remove our own empty directory.
        let _ = fs::remove_dir(path);
    }
    protected
}

pub fn init_dir(path: &Path) -> Result<()> {
    path.file_name().ok_or(PATH)?;
    #[cfg(windows)]
    fixed(path)?;
    let parent = path.parent().ok_or(PATH)?;
    outside(parent)?;
    create_dir(path)?;
    sync(parent)
}

pub(super) fn lock(root: &Path) -> Result<File> {
    vault(root)?;
    #[cfg(unix)]
    {
        use rustix::fs::{FlockOperation, flock};
        let dir = File::open(root).map_err(|_| BUSY)?;
        flock(&dir, FlockOperation::NonBlockingLockExclusive).map_err(|_| BUSY)?;
        Ok(dir)
    }
    #[cfg(windows)]
    {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(win::FILE_FLAG_DELETE_ON_CLOSE)
            .open(root.join(".mdv2-lock"))
            .map_err(|_| BUSY)
    }
}

pub(super) fn create(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path).map_err(|_| IO)?;
    #[cfg(windows)]
    acl(path, true)?;
    #[cfg(unix)]
    owner(&file.metadata().map_err(|_| IO)?, false)?;
    Ok(file)
}

pub(super) fn open(path: &Path) -> Result<File> {
    private(path, false)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    opts.share_mode(win::FILE_SHARE_READ)
        .custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT);
    let file = opts.open(path).map_err(|_| IO)?;
    #[cfg(unix)]
    owner(&file.metadata().map_err(|_| IO)?, false)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        let mut info = win::BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: borrowed, live file handle and writable output struct.
        if unsafe { win::GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(MODE);
        }
    }
    Ok(file)
}

pub(super) fn sync(_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(_dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| IO)?;
    // Windows uses write-through on the committing MoveFileExW instead.
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both strings are NUL-terminated, live and OS-validated. No replace/copy flags.
        if unsafe { win::MoveFileExW(from.as_ptr(), to.as_ptr(), win::MOVEFILE_WRITE_THROUGH) } == 0
        {
            return Err(IO);
        }
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(|_| IO)?;
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        if to.try_exists().map_err(|_| IO)? {
            return Err(IO);
        }
        fs::rename(from, to).map_err(|_| IO)?;
    }
    Ok(())
}

pub(super) struct Stage {
    pub path: PathBuf,
    published: bool,
}

impl Stage {
    pub fn new(root: &Path, name: &str) -> Result<Self> {
        let path = root.join(format!(".partial-{name}"));
        create_dir(&path)?;
        Ok(Self {
            path,
            published: false,
        })
    }

    pub fn publish(mut self, name: &str) -> Result<PathBuf> {
        let root = self.path.parent().ok_or(PATH)?;
        let output = root.join(name);
        sync(&self.path)?;
        rename(&self.path, &output)?;
        self.published = true;
        sync(root).map_err(
            |_| "Đã đổi tên nhưng chưa xác nhận được đồng bộ thư mục. Dừng, không dọn bản cũ.",
        )?;
        Ok(output)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(self.path.join(DATA));
            let _ = fs::remove_file(self.path.join(META));
            let _ = fs::remove_dir(&self.path);
        }
    }
}

pub(super) fn only_pair(path: &Path) -> Result<bool> {
    for entry in path.read_dir().map_err(|_| IO)? {
        if !matches!(
            entry.map_err(|_| IO)?.file_name().to_str(),
            Some(DATA | META)
        ) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn remove_pair(path: &Path) -> Result<()> {
    let name = path.file_name().and_then(|s| s.to_str()).ok_or(PATH)?;
    let retired = path.with_file_name(format!(".retired-{name}"));
    rename(path, &retired)?;
    fs::remove_file(retired.join(DATA)).map_err(|_| IO)?;
    fs::remove_file(retired.join(META)).map_err(|_| IO)?;
    fs::remove_dir(retired).map_err(|_| IO)
}
