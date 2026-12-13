use super::Result;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn outside(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("Hãy dùng đường dẫn tuyệt đối ngoài repo cho thư mục TLS");
    }
    let real = path.canonicalize().map_err(
        |_| "Không tìm thấy hoặc không đọc được thư mục TLS. Kiểm tra đường dẫn và quyền truy cập",
    )?;
    for dir in real.ancestors() {
        let git = dir.join(".git");
        // Worktrees use a .git file. An empty .git directory can also be a
        // sandbox mount point without a checkout.
        let err = "Không kiểm tra được vị trí thư mục TLS";
        if git.try_exists().map_err(|_| err)?
            && (!git.is_dir() || git.read_dir().map_err(|_| err)?.next().is_some())
        {
            return Err("Không được lưu khóa TLS trong repo. Chọn thư mục riêng ngoài repo");
        }
    }
    Ok(real)
}

pub(super) fn create(dir: &Path) -> Result<PathBuf> {
    let parent = outside(dir.parent().ok_or("Cần thư mục TLS mới ngoài repo")?)?;
    let path = parent.join(dir.file_name().ok_or("Tên thư mục TLS không hợp lệ")?);
    let mut builder = fs::DirBuilder::new();
    // Require an existing, checked parent on both Windows and Unix.
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&path).map_err(|_| {
        "Không tạo được thư mục TLS mới. Kiểm tra quyền và chọn tên chưa tồn tại để tránh ghi đè"
    })?;
    #[cfg(windows)]
    protect(&path)?;
    Ok(path)
}

// Set a protected DACL on the empty directory before creating any files.
// Pass paths as data, never interpolate them into PowerShell source.
#[cfg(windows)]
fn protect(dir: &Path) -> Result<()> {
    use std::process::Command;
    let script = r#"
$ErrorActionPreference = 'Stop'
$p = $env:V2_NEW_DIR
if ($p.StartsWith('\\?\')) { $p = $p.Substring(4) }
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetAccessRuleProtection($true,$false)
$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
    $sid,'FullControl','ContainerInherit, ObjectInherit','None','Allow'))
[IO.Directory]::SetAccessControl($p,$acl)
$actual = [IO.Directory]::GetAccessControl($p)
$rules = $actual.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
if (!$actual.AreAccessRulesProtected -or $rules.Count -ne 1 -or $rules[0].IdentityReference.Value -ne $sid.Value) {exit 1}
"#;
    let ok = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("V2_NEW_DIR", dir)
        .output()
        .is_ok_and(|out| out.status.success());
    if !ok {
        return Err(
            "Không đặt được ACL riêng. Hãy dùng thư mục NTFS cục bộ của tài khoản vận hành",
        );
    }
    Ok(())
}

pub(super) fn write(dir: &Path, file: &str, bytes: &[u8]) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(dir.join(file))
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|_| "Không ghi được tệp TLS mới. Kiểm tra quyền, dung lượng và dùng thư mục mới")
}

pub(super) fn read(dir: &Path, name: &str) -> Result<Vec<u8>> {
    let dir = outside(dir)?;
    let path = dir.join(name);
    let error = match name {
        "ca.cer" => "Thiếu hoặc không đọc được ca.cer. Kiểm tra thư mục và quyền đọc chứng chỉ CA",
        "ca.key" => {
            "Thiếu hoặc không đọc được ca.key. Kiểm tra nơi lưu khóa CA và quyền người vận hành"
        }
        "server.key" => {
            "Thiếu hoặc không đọc được server.key. Kiểm tra cặp khóa và quyền tài khoản dịch vụ"
        }
        _ => {
            "Thiếu hoặc không đọc được server.cer. Kiểm tra thư mục và quyền đọc chứng chỉ máy chủ"
        }
    };
    let meta = path.symlink_metadata().map_err(|_| error)?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(error);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if name.ends_with(".key") && meta.permissions().mode() & 0o077 != 0 {
            return Err("Quyền khóa riêng quá rộng. Giới hạn quyền tệp khóa về 0600");
        }
    }
    fs::read(path).map_err(|_| error)
}
