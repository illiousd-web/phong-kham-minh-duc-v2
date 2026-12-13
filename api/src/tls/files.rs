use super::Result;
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const PATH_ERROR: &str = "Không xác minh được đường dẫn TLS. Dùng đường dẫn tuyệt đối cục bộ, không qua liên kết hoặc reparse point";
const WRITE_ERROR: &str =
    "Không ghi được tệp TLS mới. Kiểm tra quyền và dung lượng, không ghi đè tệp cũ";
const MODE_ERROR: &str = "Chủ sở hữu hoặc quyền TLS không an toàn. Chỉ cho tài khoản vận hành truy cập thư mục và khóa riêng";
pub(super) const CA_ERROR: &str = "Có thể có khóa CA trên máy chủ. Cách ly, gỡ khóa CA an toàn và thay CA ngoại tuyến. Thư mục TLS chỉ được chứa ca.cer, server.cer và server.key";

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

fn outside(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(PATH_ERROR);
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            return Err(PATH_ERROR);
        }
        current.push(component);
        if matches!(component, Component::Normal(_)) {
            let meta = current.symlink_metadata().map_err(|_| PATH_ERROR)?;
            if !regular(&meta) || !meta.is_dir() {
                return Err(PATH_ERROR);
            }
        }
    }
    let real = path.canonicalize().map_err(|_| PATH_ERROR)?;
    for dir in real.ancestors() {
        let git = dir.join(".git");
        // Empty .git mount points in the sandbox aren't checkouts.
        if git.try_exists().map_err(|_| PATH_ERROR)?
            && (!git.is_dir() || git.read_dir().map_err(|_| PATH_ERROR)?.next().is_some())
        {
            return Err("Không được lưu khóa TLS trong repo. Chọn thư mục riêng ngoài repo");
        }
    }
    Ok(real)
}

#[cfg(unix)]
fn owner_mode(uid: u32, mode: u32, dir: bool) -> Result<()> {
    if uid != rustix::process::geteuid().as_raw()
        || mode & 0o7777 != if dir { 0o700 } else { 0o600 }
    {
        return Err(MODE_ERROR);
    }
    Ok(())
}

#[cfg(unix)]
fn directory(path: &Path) -> Result<fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::os::unix::fs::MetadataExt;
    let flags = OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY;
    let mut fd = open("/", flags, Mode::empty()).map_err(|_| PATH_ERROR)?;
    for part in path.components() {
        if let Component::Normal(name) = part {
            fd = openat(fd, name, flags, Mode::empty()).map_err(|_| PATH_ERROR)?;
        }
    }
    let dir = fs::File::from(fd);
    let meta = dir.metadata().map_err(|_| MODE_ERROR)?;
    owner_mode(meta.uid(), meta.mode(), true)?;
    Ok(dir)
}

#[cfg(windows)]
fn acl(path: &Path, create: bool) -> Result<()> {
    let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or(MODE_ERROR)?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let ok = std::process::Command::new(exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("acl.ps1"),
        ])
        .env("V2_CHECK_PATH", path)
        .env("V2_CHECK_MODE", if create { "create" } else { "check" })
        .env_remove("V2_DATABASE_URL")
        .env_remove("V2_BACKUP_KEY")
        .env_remove("PGPASSWORD")
        .output()
        .is_ok_and(|out| out.status.success());
    if !ok {
        return Err(MODE_ERROR);
    }
    Ok(())
}

pub(super) fn create(dir: &Path) -> Result<PathBuf> {
    let parent = outside(dir.parent().ok_or(PATH_ERROR)?)?;
    let path = parent.join(dir.file_name().ok_or(PATH_ERROR)?);
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&path)
        .map_err(|_| "Không tạo được thư mục TLS mới. Chọn tên chưa tồn tại để tránh ghi đè")?;
    #[cfg(windows)]
    acl(&path, true)?;
    #[cfg(unix)]
    directory(&path)?;
    Ok(path)
}

#[derive(Clone, Copy)]
pub(super) enum Profile {
    Operator,
    // Only tls::service can supply this profile, after checking the full
    // service-specific ACL policy and the virtual service account.
    #[cfg(windows)]
    Service,
}

pub(super) fn server_dir(path: &Path, _profile: Profile) -> Result<()> {
    let dir = outside(path)?;
    #[cfg(unix)]
    directory(&dir)?;
    #[cfg(windows)]
    if matches!(_profile, Profile::Operator) {
        acl(&dir, false)?;
    }
    for parent in dir.ancestors() {
        match parent.join("ca.key").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(CA_ERROR),
        }
    }
    for entry in dir.read_dir().map_err(|_| CA_ERROR)? {
        let entry = entry.map_err(|_| CA_ERROR)?;
        if !matches!(
            entry.file_name().to_str(),
            Some("ca.cer" | "server.cer" | "server.key")
        ) {
            return Err(CA_ERROR);
        }
    }
    Ok(())
}

pub(super) fn write(dir: &Path, file: &str, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    let mut f = {
        use rustix::fs::{Mode, OFlags, openat};
        let parent = directory(dir)?;
        fs::File::from(
            openat(
                parent,
                file,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|_| WRITE_ERROR)?,
        )
    };
    #[cfg(windows)]
    let mut f = {
        let target = dir.join(file);
        fs::File::create_new(&target).map_err(|_| WRITE_ERROR)?;
        if file.ends_with(".key") {
            acl(&target, true)?;
        }
        fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .map_err(|_| WRITE_ERROR)?
    };
    f.write_all(bytes).map_err(|_| WRITE_ERROR)
}

pub(super) fn read(dir: &Path, name: &str) -> Result<Vec<u8>> {
    read_profile(dir, name, Profile::Operator)
}

pub(super) fn read_profile(dir: &Path, name: &str, _profile: Profile) -> Result<Vec<u8>> {
    let dir = outside(dir)?;
    let path = dir.join(name);
    let error = match name {
        "ca.cer" => "Thiếu hoặc không đọc được ca.cer. Kiểm tra chứng chỉ CA",
        "ca.key" => {
            "Thiếu hoặc không đọc được ca.key. Kiểm tra nơi lưu ngoại tuyến và quyền người vận hành"
        }
        "server.key" => "Thiếu hoặc không đọc được server.key. Kiểm tra quyền tài khoản dịch vụ",
        _ => "Thiếu hoặc không đọc được server.cer. Kiểm tra chứng chỉ máy chủ",
    };
    let meta = path.symlink_metadata().map_err(|_| error)?;
    if !regular(&meta) || !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(error);
    }
    #[cfg(unix)]
    let mut f = {
        use rustix::fs::{Mode, OFlags, openat};
        use std::os::unix::fs::MetadataExt;
        let handle = directory(&dir)?;
        let f = fs::File::from(
            openat(
                handle,
                name,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| error)?,
        );
        let m = f.metadata().map_err(|_| error)?;
        if !m.is_file() || m.nlink() != 1 {
            return Err(error);
        }
        if name.ends_with(".key") {
            owner_mode(m.uid(), m.mode(), false)?;
        }
        f
    };
    #[cfg(windows)]
    let mut f = {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x00200000)
            .open(&path)
            .map_err(|_| error)?;
        if !regular(&f.metadata().map_err(|_| error)?) {
            return Err(error);
        }
        if name.ends_with(".key") && matches!(_profile, Profile::Operator) {
            if name == "ca.key" {
                acl(&dir, false)?;
            }
            acl(&path, false)?;
        }
        f
    };
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|_| error)?;
    Ok(bytes)
}

#[cfg(unix)]
#[test]
fn owner_must_be_effective_user() {
    let wrong = rustix::process::geteuid().as_raw() ^ 1;
    assert!(owner_mode(wrong, 0o700, true).is_err());
    assert!(owner_mode(wrong, 0o600, false).is_err());
}
