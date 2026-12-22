//! 실행 파일에 넣어 둔 Python 런타임 묶음을 상태 폴더에 풀고, 예약이 실행할 고정 위치에 자신을 복사한다.
//! 작업 잠금을 잡은 상태에서 부른다 (동기화 중인 코드를 덮어쓰지 않게).
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::paths::Paths;

/// build/build-runtime.ps1이 만든 묶음과 SHA-256. 묶음 없이 빌드했으면 None.
pub fn payload() -> Option<(&'static [u8], &'static str)> {
    #[cfg(payload)]
    return Some((
        include_bytes!(env!("GARMIN_BOX_PAYLOAD")),
        include_str!(env!("GARMIN_BOX_PAYLOAD_SHA")).trim_ascii(),
    ));
    #[cfg(not(payload))]
    None
}

const MARKER: &str = "payload.sha256";

/// 런타임 표식이 이 묶음의 해시와 같으면 풀지 않는다.
pub fn is_current(runtime: &Path, sha256: &str) -> bool {
    fs::read_to_string(runtime.join(MARKER)).is_ok_and(|marker| marker.trim() == sha256)
}

/// 해시를 확인한 뒤 runtime.new에 풀고 runtime과 맞바꾼다. 표식은 마지막에 쓴다: 중간에 끊기면 다음 실행에서 다시 푼다.
pub fn extract_runtime(
    archive: &[u8],
    expected_sha256: &str,
    runtime: &Path,
) -> Result<(), String> {
    use sha2::Digest;
    let actual: String = sha2::Sha256::digest(archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != expected_sha256 {
        return Err("Python 번들 무결성 확인에 실패했습니다. 프로그램을 다시 내려받으세요.".into());
    }
    let next = sibling(runtime, "new");
    let old = sibling(runtime, "old");
    let result = (|| {
        remove_dir(&next)?;
        let mut unpacked = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        unpacked.set_preserve_permissions(true);
        unpacked.unpack(&next)?;
        remove_dir(&old)?;
        if runtime.exists() {
            fs::rename(runtime, &old)?;
        }
        fs::rename(&next, runtime)?;
        fs::write(runtime.join(MARKER), expected_sha256)?;
        remove_dir(&old)
    })();
    let _ = remove_dir(&next); // 실패했으면 반쯤 푼 폴더를 남기지 않는다. 성공했으면 이미 없다
    result.map_err(|error: io::Error| format!("Python 번들을 풀지 못했습니다: {error}"))
}

/// 런타임이 이 묶음과 다를 때만 다시 푼다.
pub fn ensure_runtime(paths: &Paths, (archive, sha256): (&[u8], &str)) -> Result<(), String> {
    if is_current(&paths.runtime(), sha256) {
        return Ok(());
    }
    extract_runtime(archive, sha256, &paths.runtime())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{suffix}"));
    path.with_file_name(name)
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// 지금 도는 프로그램이 예약이 실행하는 고정 위치의 실행 파일인지
pub fn is_installed(paths: &Paths) -> bool {
    let running = std::env::current_exe().and_then(fs::canonicalize);
    running.is_ok_and(|running| {
        fs::canonicalize(paths.exe()).is_ok_and(|installed| installed == running)
    })
}

/// 내려받은 곳(다운로드 폴더, dmg)에서 열어도 예약이 깨지지 않게 실행 파일을 고정 위치에 복사한다.
pub fn copy_self(paths: &Paths) -> Result<(), String> {
    if is_installed(paths) {
        return Ok(());
    }
    let target = paths.exe();
    let running = std::env::current_exe().map_err(|error| error.to_string())?;
    let next = sibling(&target, "new");
    fs::create_dir_all(paths.state())
        .and_then(|()| fs::copy(&running, &next))
        .and_then(|_| fs::rename(&next, &target))
        .map_err(|error| {
            let _ = fs::remove_file(&next);
            format!("설치된 garmin-box가 열려 있어 바꾸지 못했습니다. 열린 창을 닫고 다시 실행하세요. ({error})")
        })?;
    // 남기지 못해도 설치는 됐다. 늦게 차례가 온 예전 설치를 막지 못할 뿐이다
    let _ = fs::write(paths.installed_version(), env!("CARGO_PKG_VERSION"));
    let _ = fs::remove_file(paths.pending_exe()); // 남기면 다음 동기화가 방금 설치한 것을 덮는다
    Ok(())
}

/// 업데이트가 앱 번들만 바꾸고 끊겼으면, 그때 놓아 둔 새 실행 파일을 제자리로 옮긴다. 옮겼으면 true.
#[cfg(target_os = "macos")]
pub fn place_pending(paths: &Paths) -> bool {
    let placed = fs::rename(paths.pending_exe(), paths.exe()).is_ok();
    if placed {
        let _ = fs::remove_file(paths.update_error()); // 끊긴 설치가 남긴 까닭은 옛것이다
    }
    placed
}

pub fn deploy(paths: &Paths) -> Result<(), String> {
    deploy_with(paths, payload())?;
    // 테스트가 실제 시작 메뉴에 바로가기를 만들지 않게 deploy_with 밖에 둔다
    #[cfg(windows)]
    create_shortcut(paths)?;
    Ok(())
}

/// 시작 메뉴의 `garmin-box.lnk`: 상태 폴더의 실행 파일을 가리킨다(받은 파일을 지워도 다시 열 수 있다).
#[cfg(windows)]
fn create_shortcut(paths: &Paths) -> Result<(), String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, IPersistFile,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Programs, IShellLinkW, KF_FLAG_CREATE, SHGetKnownFolderPath, ShellLink,
    };
    use windows::core::{HSTRING, Interface};
    let failed =
        |error: windows::core::Error| format!("시작 메뉴 바로가기를 만들지 못했습니다: {error}");
    unsafe {
        // 화면 스레드는 이미 COM을 초기화했다. 어느 쪽이든 그대로 쓴다
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // 폴더가 없으면 만든다: 없을 때 빈 경로를 받으면 바로가기가 현재 폴더에 생긴다
        let folder =
            SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_CREATE, None).map_err(failed)?;
        let programs = folder.to_string();
        CoTaskMemFree(Some(folder.0 as *const _));
        let programs = PathBuf::from(
            programs.map_err(|error| format!("시작 메뉴 바로가기를 만들지 못했습니다: {error}"))?,
        );
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(failed)?;
        link.SetPath(&HSTRING::from(paths.exe().as_os_str()))
            .map_err(failed)?;
        link.SetWorkingDirectory(&HSTRING::from(paths.state().as_os_str()))
            .map_err(failed)?;
        link.SetDescription(&HSTRING::from("garmin-box 설정"))
            .map_err(failed)?;
        let file: IPersistFile = link.cast().map_err(failed)?;
        file.Save(
            &HSTRING::from(programs.join("garmin-box.lnk").as_os_str()),
            true,
        )
        .map_err(failed)?;
    }
    Ok(())
}

pub fn deploy_with(paths: &Paths, payload: Option<(&[u8], &str)>) -> Result<(), String> {
    let payload = payload.ok_or(
        "이 빌드에는 Python 번들이 없습니다. build/release.ps1로 만든 실행 파일을 쓰세요.",
    )?;
    // 실행 파일을 먼저 바꾼다: 열려 있어 못 바꾸면 런타임도 그대로 두어 예전 버전끼리 맞는다. 반대로 런타임에서
    // 멈추면 새 실행 파일이 다음 동기화나 다음에 열릴 때 이어서 푼다
    copy_self(paths)?;
    ensure_runtime(paths, payload)?;
    #[cfg(target_os = "macos")]
    crate::schedule::mac::migrate_legacy(paths)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    /// python/bin/python3.13(실행 권한), python/bin/python3 → python3.13 링크(unix만), app/run_batch.py
    pub(crate) fn archive() -> (Vec<u8>, String) {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut add = |path: &str, mode: u32, body: &[u8]| {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, path, body).unwrap();
        };
        add("python/bin/python3.13", 0o755, b"#!/bin/sh\n");
        add("app/run_batch.py", 0o644, b"print('new')\n");
        // Windows 묶음에는 링크가 없고, Windows에서 링크를 만들려면 개발자 모드나 관리자 권한이 필요하다
        #[cfg(unix)]
        {
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            builder
                .append_link(&mut link, "python/bin/python3", "python3.13")
                .unwrap();
        }
        let bytes = builder.into_inner().unwrap().finish().unwrap();
        let sha = sha256_hex(&bytes);
        (bytes, sha)
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn old_runtime(root: &Path) -> std::path::PathBuf {
        let runtime = root.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("old.txt"), "old").unwrap();
        fs::write(runtime.join("payload.sha256"), "old-sha").unwrap();
        runtime
    }

    fn leftovers(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn wrong_hash_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let runtime = old_runtime(root.path());
        let (bytes, _) = archive();
        let error = extract_runtime(&bytes, &"0".repeat(64), &runtime).unwrap_err();
        assert_eq!(
            error,
            "Python 번들 무결성 확인에 실패했습니다. 프로그램을 다시 내려받으세요."
        );
        assert_eq!(fs::read_to_string(runtime.join("old.txt")).unwrap(), "old");
        assert_eq!(leftovers(root.path()), ["runtime"]);
    }

    #[test]
    fn extracts_then_marks_current() {
        let root = tempfile::tempdir().unwrap();
        let runtime = old_runtime(root.path());
        let (bytes, sha) = archive();
        assert!(!is_current(&runtime, &sha));
        extract_runtime(&bytes, &sha, &runtime).unwrap();
        assert!(is_current(&runtime, &sha));
        assert!(!runtime.join("old.txt").exists());
        assert_eq!(
            fs::read_to_string(runtime.join("app/run_batch.py")).unwrap(),
            "print('new')\n"
        );
        assert_eq!(leftovers(root.path()), ["runtime"]); // runtime.new·runtime.old가 남지 않는다
    }

    #[test]
    fn runtime_without_marker_is_not_current() {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        assert!(!is_current(&runtime, "abc"));
        assert!(!is_current(&root.path().join("missing"), "abc"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_exec_bit_survive() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("runtime");
        let (bytes, sha) = archive();
        extract_runtime(&bytes, &sha, &runtime).unwrap();
        let link = runtime.join("python/bin/python3");
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("python3.13"));
        assert_eq!(
            fs::metadata(&link).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn copy_self_installs_running_binary() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path(), &root.path().join("state"));
        copy_self(&paths).unwrap();
        let running = fs::read(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(fs::read(paths.exe()).unwrap(), running);
        assert!(
            !paths
                .state()
                .join(format!(
                    "{}.new",
                    paths.exe().file_name().unwrap().to_string_lossy()
                ))
                .exists()
        );
    }

    #[test]
    fn deploy_without_payload_says_so() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path(), &root.path().join("state"));
        assert_eq!(
            deploy_with(&paths, None).unwrap_err(),
            "이 빌드에는 Python 번들이 없습니다. build/release.ps1로 만든 실행 파일을 쓰세요."
        );
    }

    /// 열려 있는 실행 파일을 못 바꿨는데 런타임만 새것이면 예약이 섞인 버전으로 돈다
    #[test]
    fn blocked_executable_leaves_runtime_untouched() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path(), &root.path().join("state"));
        let runtime = old_runtime(&paths.state());
        fs::create_dir_all(paths.exe().join("blocked")).unwrap(); // 바꿀 수 없는 자리
        let (bytes, sha) = archive();
        assert!(deploy_with(&paths, Some((&bytes, &sha))).is_err());
        assert_eq!(fs::read_to_string(runtime.join("old.txt")).unwrap(), "old");
    }

    #[test]
    fn deploy_extracts_and_installs() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path(), &root.path().join("state"));
        let (bytes, sha) = archive();
        fs::create_dir_all(paths.state()).unwrap();
        fs::write(paths.pending_exe(), "먼저 끊긴 업데이트").unwrap();
        deploy_with(&paths, Some((&bytes, &sha))).unwrap();
        assert!(is_current(&paths.runtime(), &sha));
        assert!(paths.exe().is_file());
        assert!(!paths.pending_exe().exists()); // 남기면 다음 동기화가 방금 설치한 것을 덮는다
        assert_eq!(
            fs::read_to_string(paths.installed_version()).unwrap(),
            env!("CARGO_PKG_VERSION")
        );
    }
}
