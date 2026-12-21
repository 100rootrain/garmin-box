//! 평문 자격증명 파일과 토큰 폴더의 접근 제한. 암호화가 아니다.
//! Mac은 파일 600·폴더 700, Windows는 현재 사용자·SYSTEM·Administrators만 허용하는 ACL(SecretAcl.cs 규칙).
use std::fs::{self, File};
use std::io;
use std::path::Path;

#[cfg(unix)]
pub fn protect(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if fs::metadata(path)?.is_dir() {
        0o700
    } else {
        0o600
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// 폴더와 그 안의 파일(기존 설정·토큰·백업 포함)을 모두 제한한다.
pub fn protect_tree(dir: &Path) -> io::Result<()> {
    protect(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            protect(&entry.path())?;
        }
    }
    Ok(())
}

/// 내용을 쓰기 전에 접근이 제한된 새 파일을 만든다 (평문이 넓은 권한으로 놓이는 순간이 없게).
#[cfg(unix)]
pub fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}
