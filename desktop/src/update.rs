//! 자동 업데이트 (#8). 창을 열면 최신 릴리스의 `latest.json`으로 새 버전을 알고, 받아서 서명을 확인해 둔다.
//! 창을 닫으면 새 프로그램이 `--install`로 떠서, 동기화가 끝나기를 기다렸다가 실행 파일과 Python을 함께 바꾼다.
//! 릴리스 파일과 서명은 build/release.ps1 -Publish가 만든다. 설계: docs/superpowers/specs/2026-12-22-auto-update-design.md
use std::collections::HashMap;
use std::fmt;
use std::fs;
#[cfg(target_os = "macos")]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::Deserialize;

use crate::app_lock::{AppLock, LockName};
use crate::paths::Paths;

/// GitHub가 최신으로 표시된 릴리스의 파일로 돌려보낸다
const LATEST_URL: &str =
    "https://github.com/100rootrain/garmin-box/releases/latest/download/latest.json";

/// 배포 키의 공개 키 (`updater.key.pub` 내용). 비밀 키는 릴리스하는 PC에만 있다 (README 릴리스 절)
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEJBM0Q0MTJEMDQwRjg1NzUKUldSMWhROEVMVUU5dWlBMld0Nnh3Um5henRWTHJqVWxUaUc3S20xZXdlTWxPQnB6QjZZRWtnaE4K";

/// 앱 번들 속 실행 파일의 자리
#[cfg(target_os = "macos")]
const PROGRAM: &str = "Contents/MacOS/GarminBox";

/// 새 버전 파일의 크기 한도. ureq 기본값(10MB)으로는 받지 못한다
const SIZE_LIMIT: u64 = 300 * 1024 * 1024;

/// 플랫폼마다 다른 값
#[derive(Debug)]
pub struct Target {
    /// `latest.json`의 `platforms`에서 보는 칸
    platform: &'static str,
    /// 그 칸의 `format`
    format: &'static str,
    /// 서명에 든 파일 이름의 버전 뒤 (`signed_name`)
    suffix: &'static str,
    /// 받은 파일의 이름. 서버가 준 이름으로 이 PC의 경로를 만들지 않는다
    file: &'static str,
}

pub const WINDOWS: Target = Target {
    platform: "windows-x86_64",
    format: "exe",
    suffix: "_x64.exe",
    file: "GarminBox.exe",
};

pub const MAC: Target = Target {
    platform: "macos-aarch64",
    format: "app",
    suffix: "_aarch64.app.tar.gz",
    file: "garmin-box.app.tar.gz",
};

/// `major.minor.patch`. 숫자로 견준다 (0.1.10 > 0.1.9)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.').map(|part| part.parse().ok());
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    platforms: HashMap<String, Platform>,
}

#[derive(Deserialize)]
struct Platform {
    url: String,
    /// `.sig` 파일 내용 (base64)
    signature: String,
    format: String,
}

fn parse_latest(json: &str, target: &Target) -> Result<(Version, Platform), String> {
    let mut latest: Latest = serde_json::from_str(json)
        .map_err(|error| format!("latest.json을 읽지 못했습니다: {error}"))?;
    let version = Version::parse(&latest.version)
        .ok_or_else(|| format!("latest.json의 버전이 잘못됐습니다: {}", latest.version))?;
    latest
        .platforms
        .remove(target.platform)
        .filter(|platform| platform.format == target.format)
        .map(|platform| (version, platform))
        .ok_or_else(|| format!("{version} 릴리스에 {} 파일이 없습니다", target.platform))
}

fn signed_name(version: Version, target: &Target) -> String {
    format!("garmin-box_{version}{}", target.suffix)
}

/// 배포 키로 서명한 이 버전·플랫폼의 파일인지 본다. 키와 서명은 base64로 감싼 minisign 글이다.
/// 버전은 서명이 함께 덮는 파일 이름으로 본다: `latest.json`만 믿으면 예전에 서명한 파일을 새 버전이라고 올릴 수 있다.
fn verify(
    bytes: &[u8],
    signature: &str,
    public_key: &str,
    version: Version,
    target: &Target,
) -> Result<(), String> {
    let unwrap = |text: &str| {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .ok()?;
        String::from_utf8(decoded).ok()
    };
    let key = unwrap(public_key)
        .and_then(|key| minisign_verify::PublicKey::decode(&key).ok())
        .ok_or("공개 키를 읽지 못했습니다")?;
    let signature = unwrap(signature)
        .and_then(|signature| minisign_verify::Signature::decode(&signature).ok())
        .ok_or("서명을 읽지 못했습니다")?;
    key.verify(bytes, &signature, false)
        .map_err(|error| format!("서명이 맞지 않습니다: {error}"))?;
    let name = format!("file:{}", signed_name(version, target));
    if signature
        .trusted_comment()
        .split('\t')
        .any(|field| field == name)
    {
        Ok(())
    } else {
        Err(format!(
            "{version} 파일의 서명이 아닙니다: {}",
            signature.trusted_comment()
        ))
    }
}

/// 받아서 서명까지 확인한 새 버전
#[derive(Clone, Debug, PartialEq)]
pub struct Downloaded {
    pub version: Version,
    pub file: PathBuf,
}

/// 어디에 묻고, 무엇으로 확인하고, 지금이 몇 버전이고, 어디에 받는지
pub struct Source {
    pub latest_url: String,
    pub public_key: String,
    pub current: Version,
    pub dir: PathBuf,
    pub target: &'static Target,
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
        .build()
        .into()
}

/// 새 버전이 있으면 받아서 서명을 확인하고 `dir/<버전>/`에 둔다. 없으면 `Ok(None)`. 막히는 함수다.
/// `can_replace`는 새 버전이 있을 때만 부른다: 바꿀 수 없는 위치의 앱이면 받지 않고 그 까닭을 돌려준다.
pub fn fetch(
    source: &Source,
    can_replace: &dyn Fn() -> Result<(), String>,
) -> Result<Option<Downloaded>, String> {
    let agent = agent();
    let json = agent
        .get(&source.latest_url)
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|error| format!("latest.json을 받지 못했습니다: {error}"))?;
    let (version, platform) = parse_latest(&json, source.target)?;
    let newer = version > source.current;
    // 이미 설치했거나 더 새 버전이 나온 파일을 지운다. 아직 도는 설치 프로그램(Windows)은 지워지지 않고 다음에 지운다
    let keep = newer.then(|| version.to_string());
    for entry in fs::read_dir(&source.dir).into_iter().flatten().flatten() {
        if entry.file_name().to_str() != keep.as_deref() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    if !newer {
        return Ok(None);
    }
    can_replace().map_err(|error| format!("새 버전({version})이 있지만 {error}"))?;
    let check = |bytes: &[u8]| {
        verify(
            bytes,
            &platform.signature,
            &source.public_key,
            version,
            source.target,
        )
    };
    let dir = source.dir.join(version.to_string());
    let file = dir.join(source.target.file);
    if !fs::read(&file).is_ok_and(|bytes| check(&bytes).is_ok()) {
        let bytes = agent
            .get(&platform.url)
            .call()
            .and_then(|mut response| {
                let body = response.body_mut().with_config();
                body.limit(SIZE_LIMIT).read_to_vec()
            })
            .map_err(|error| format!("새 버전({version})을 받지 못했습니다: {error}"))?;
        check(&bytes)?;
        write_whole(&dir, &file, &bytes)
            .map_err(|error| format!("새 버전({version})을 저장하지 못했습니다: {error}"))?;
    }
    Ok(Some(Downloaded { version, file }))
}

/// 다 쓴 뒤 이름을 바꾼다: 쓰다 끊긴 파일이 받은 파일로 보이지 않게
fn write_whole(dir: &Path, file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let partial = file.with_extension("part");
    fs::create_dir_all(dir)?;
    fs::write(&partial, bytes)?;
    fs::rename(&partial, file)
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml의 버전")
}

/// 이 앱의 새 버전을 받아 둔다. 개발(debug) 빌드는 묻지 않는다.
pub fn check(paths: &Paths) -> Result<Option<Downloaded>, String> {
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let source = Source {
        latest_url: LATEST_URL.into(),
        public_key: PUBLIC_KEY.into(),
        current: current(),
        dir: paths.update_dir(),
        target: if cfg!(windows) { &WINDOWS } else { &MAC },
    };
    fetch(&source, &|| {
        #[cfg(target_os = "macos")]
        replaceable_bundle()?;
        Ok(())
    })
}

/// 창이 닫히는 순간 부른다. 받은 프로그램을 띄우고 기다리지 않는다. 실패는 다음에 창을 열 때 알린다.
pub fn start_install(paths: &Paths, update: &Downloaded) {
    if let Err(error) = launch(paths, update) {
        record_error(paths, &error);
    }
}

#[cfg_attr(windows, allow(unused_variables))] // paths는 Mac만 쓴다
fn launch(paths: &Paths, update: &Downloaded) -> Result<(), String> {
    #[cfg(windows)]
    let program = update.file.clone();
    // 번들을 먼저 바꾼다. 설치 폴더만 새 버전이면 다음에 연 예전 앱이 되돌린다
    #[cfg(target_os = "macos")]
    let program = {
        let bundle = replaceable_bundle()?;
        replace_bundle(paths, &bundle, update)?;
        bundle.join(PROGRAM)
    };
    let mut command = Command::new(program);
    command
        .arg("--install")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // 이 앱과 같은 프로세스 그룹이면 앱이 끝날 때 launchd가 함께 끝낸다
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("새 버전({})을 실행하지 못했습니다: {error}", update.version))
}

/// 설치된 실행 파일의 버전
fn installed_version(paths: &Paths) -> Option<Version> {
    Version::parse(&fs::read_to_string(paths.installed_version()).ok()?)
}

/// 앱을 바꾸기 직전에 `next/<버전>-<새 실행 파일의 inode>` 링크로 앱의 실행 파일 자리를 남긴다. 그 뒤 설치가 끊겨도 다음 동기화가
/// 이어서 한다. 작업 잠금 없이 남기므로 앱을 바꾸는 중에도 보인다: `pending`은 그 자리에 정말 새 파일이 왔는지 본다
#[cfg(target_os = "macos")]
fn leave_link(paths: &Paths, version: Version, new: &Path, place: &Path) -> std::io::Result<()> {
    let name = format!("{version}-{}", fs::metadata(new)?.ino());
    fs::create_dir_all(paths.pending_dir())?;
    std::os::unix::fs::symlink(place, paths.pending_dir().join(name))
}

/// 앱은 설치된 것보다 새 버전으로 바뀌었는데 설치하지 못했으면, 그 버전과 앱의 실행 파일(`leave_link`)
#[cfg(target_os = "macos")]
fn pending(paths: &Paths) -> Option<(Version, PathBuf)> {
    let installed = installed_version(paths);
    let links = fs::read_dir(paths.pending_dir());
    links
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|link| {
            let name = link.file_name();
            let (version, inode) = name.to_str()?.split_once('-')?;
            let version = Version::parse(version).filter(|version| Some(*version) > installed)?;
            // 바꾸는 중이거나 바꾸지 못했으면 링크를 따라간 자리에 예전 파일이 있다
            let program = fs::metadata(link.path()).ok()?;
            (program.ino().to_string() == inode).then(|| (version, link.path()))
        })
        .max()
}

/// 끊긴 설치를 이어서, 앱의 새 실행 파일을 제자리에 놓는다. 놓았으면 true. 작업 잠금을 쥐고 부른다
#[cfg(target_os = "macos")]
pub fn place_pending(paths: &Paths) -> bool {
    let placed = pending(paths).is_some_and(|(version, program)| {
        crate::install::place(paths, &program).is_ok()
            // 적지 못했는데 다시 뜨면 끝없이 이어받는다
            && fs::write(paths.installed_version(), version.to_string()).is_ok()
    });
    if placed {
        let _ = fs::remove_file(paths.update_error()); // 끊긴 설치가 남긴 까닭은 옛것이다
    }
    placed
}

/// `--install`: 받은 새 프로그램이 자신을 설치한다.
pub fn install_command(paths: &Paths) -> Result<(), String> {
    install_when_idle(
        paths,
        &mut || crate::install::deploy(paths),
        Duration::from_secs(60 * 60), // 동기화 제한 시간(55분)보다 길게
        Duration::from_secs(1),
    )
    .inspect_err(|error| record_error(paths, error))
}

/// 설정 창이 닫히고 작업 잠금이 풀리면 `deploy`를 부른다. 막 닫힌 실행 파일이 잠겨 있을 수 있어 실패하면 `pause`를 두고 다시 한다.
/// 기다리는 동안 더 새 버전이 설치됐으면 되돌리지 않는다. `max_wait`가 지나도 바쁘면 그만둔다: 다음에 창을 열면 다시 설치된다.
fn install_when_idle(
    paths: &Paths,
    deploy: &mut dyn FnMut() -> Result<(), String>,
    max_wait: Duration,
    pause: Duration,
) -> Result<(), String> {
    let until = Instant::now() + max_wait;
    let acquire = |name| AppLock::try_acquire(paths, name).map_err(|error| error.to_string());
    let mut failures = 0;
    while Instant::now() < until {
        // 창 잠금은 닫혔는지만 보고 바로 놓는다: 쥐고 있으면 설치하는 동안 연 새 창이 뜨지 않는다
        if acquire(LockName::Window)?.is_some()
            && let Some(_work) = acquire(LockName::Work)?
        {
            // 앱은 벌써 더 새 버전이다. 그 설치나 다음 동기화가 마친다
            #[cfg(target_os = "macos")]
            if pending(paths).is_some_and(|(version, _)| version > current()) {
                return Ok(());
            }
            // 같은 버전이면 다시 한다: 앞선 설치가 런타임에서 끊겼을 수 있다
            let newer = installed_version(paths) > Some(current());
            match if newer { Ok(()) } else { deploy() } {
                Err(error) if failures == 10 => return Err(error),
                Err(_) => failures += 1,
                Ok(()) => {
                    let _ = fs::remove_file(paths.update_error()); // 먼저 그만둔 설치가 남긴 까닭은 옛것이다
                    return Ok(());
                }
            }
        }
        std::thread::sleep(pause);
    }
    if installed_version(paths) >= Some(current()) {
        return Ok(()); // 같이 기다리던 다른 설치가 끝냈다
    }
    Err("설정 창이 열려 있거나 동기화가 끝나지 않아 기다리다 그만두었습니다".into())
}

fn record_error(paths: &Paths, error: &str) {
    let _ = fs::write(paths.update_error(), error); // 기록도 못 하면 알릴 곳이 없다
}

/// 지난번 설치가 실패한 까닭. 한 번만 돌려준다.
pub fn take_error(paths: &Paths) -> Option<String> {
    let error = fs::read_to_string(paths.update_error()).ok()?;
    let _ = fs::remove_file(paths.update_error());
    Some(error)
}

/// 지금 실행 중인 `garmin-box.app`. dmg에서 바로 열었거나 쓸 수 없는 폴더에 있으면 오류.
#[cfg(target_os = "macos")]
fn replaceable_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    // …/garmin-box.app/Contents/MacOS/GarminBox
    exe.ancestors()
        .nth(3)
        .filter(|bundle| bundle.extension().is_some_and(|extension| extension == "app"))
        .filter(|bundle| staging(bundle).is_ok())
        .map(Path::to_path_buf)
        .ok_or("이 위치의 앱은 바꿀 수 없습니다. garmin-box를 응용 프로그램 폴더로 옮긴 뒤 다시 여세요.".into())
}

/// 번들 옆에 실행마다 다른 이름으로 만드는 숨은 폴더. 값을 버리면 지워진다. 맞바꾸기는 같은 볼륨 안에서만 된다
#[cfg(target_os = "macos")]
fn staging(bundle: &Path) -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(".garmin-box-update-")
        .tempdir_in(bundle.parent().unwrap_or(bundle))
}

/// 압축 속의 새 번들과 지금 번들을 한 번에 맞바꾼다. 실패하면 지금 번들이 그대로 남는다.
/// 두 번에 나눠 옮기면 그 사이에 끝났을 때 앱이 없어진다. 실행 중인 앱은 옮겨져도 끝까지 돈다.
#[cfg(target_os = "macos")]
fn replace_bundle(paths: &Paths, bundle: &Path, update: &Downloaded) -> Result<(), String> {
    let result = staging(bundle)
        .map_err(|error| error.to_string())
        .and_then(|staging| {
            // -p: 이 앱의 umask(077)가 번들 권한에 묻으면 같은 Mac의 다른 사용자가 앱을 열지 못한다
            let unpacked = Command::new("/usr/bin/tar")
                .arg("-xzpf")
                .arg(&update.file)
                .arg("-C")
                .arg(staging.path())
                .output()
                .map_err(|error| error.to_string())?;
            let new = staging.path().join("garmin-box.app");
            let exe = new.join(PROGRAM);
            if !unpacked.status.success() || !exe.is_file() {
                return Err(String::from_utf8_lossy(&unpacked.stderr).trim().to_string());
            }
            leave_link(paths, update.version, &exe, &bundle.join(PROGRAM))
                .and_then(|()| swap(&new, bundle))
                .map_err(|error| error.to_string())
        }); // 여기서 임시 폴더를 지운다. 바꿨으면 예전 번들, 아니면 새 번들이 들어 있다
    result.map_err(|error| format!("앱을 새 버전으로 바꾸지 못했습니다: {error}"))
}

#[cfg(target_os = "macos")]
fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PAYLOAD: &[u8] = include_bytes!("../tests/fixtures/update/payload.bin");
    const TEST_KEY: &str = include_str!("../tests/fixtures/update/test.key.pub");
    const SIGNED: Version = Version(9, 9, 9);

    fn signature(target: &Target) -> &'static str {
        if target.platform == WINDOWS.platform {
            include_str!("../tests/fixtures/update/windows.sig")
        } else {
            include_str!("../tests/fixtures/update/mac.sig")
        }
    }

    fn latest(version: &str, base: &str) -> String {
        let entry = |target: &Target| {
            serde_json::json!({
                "url": format!("{base}/{}", target.file),
                "signature": signature(target).trim(),
                "format": target.format,
            })
        };
        serde_json::json!({
            "version": version,
            "platforms": { WINDOWS.platform: entry(&WINDOWS), MAC.platform: entry(&MAC) },
        })
        .to_string()
    }

    /// `/latest.json`과 새 버전 파일을 주는 서버. 파일을 준 횟수를 센다
    fn serve(version: &'static str, body: &'static [u8]) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let downloads = Arc::new(AtomicUsize::new(0));
        let (json, count) = (latest(version, &base), downloads.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let body = if request.contains("/latest.json") {
                    json.as_bytes()
                } else {
                    count.fetch_add(1, Ordering::SeqCst);
                    body
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
        });
        (base, downloads)
    }

    fn source(base: &str, dir: &Path, current: Version) -> Source {
        Source {
            latest_url: format!("{base}/latest.json"),
            public_key: TEST_KEY.into(),
            current,
            dir: dir.join("update"),
            target: &MAC,
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(Version::parse("1.12.3"), Some(Version(1, 12, 3)));
        assert!(Version::parse("0.1.10") > Version::parse("0.1.9"));
        for broken in ["0.1", "0.1.0-beta", "0.1.0.1", "x", ""] {
            assert_eq!(Version::parse(broken), None, "{broken}");
        }
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn each_platform_reads_its_own_entry() {
        let json = latest("9.9.9", "http://x");
        for target in [&WINDOWS, &MAC] {
            let (version, platform) = parse_latest(&json, target).unwrap();
            assert_eq!(version, SIGNED);
            assert_eq!(platform.url, format!("http://x/{}", target.file));
        }
        assert!(parse_latest(&json.replace(r#""exe""#, r#""nsis""#), &WINDOWS).is_err());
        assert!(parse_latest(r#"{"version":"9.9.9","platforms":{}}"#, &MAC).is_err());
        assert!(parse_latest(&json.replace("9.9.9", "9.9"), &MAC).is_err());
        assert!(parse_latest("<html>", &MAC).is_err());
    }

    /// 서명은 내용과 함께 버전·플랫폼이 든 파일 이름까지 덮는다
    #[test]
    fn signature_covers_content_version_and_platform() {
        let check = |bytes: &[u8], version, target: &Target| {
            verify(bytes, signature(&MAC), TEST_KEY, version, target)
        };
        assert_eq!(check(PAYLOAD, SIGNED, &MAC), Ok(()));
        let mut tampered = PAYLOAD.to_vec();
        tampered[0] ^= 1;
        assert!(check(&tampered, SIGNED, &MAC).is_err());
        assert!(check(PAYLOAD, Version(9, 9, 10), &MAC).is_err());
        assert!(check(PAYLOAD, SIGNED, &WINDOWS).is_err());
        assert_eq!(
            verify(PAYLOAD, signature(&WINDOWS), TEST_KEY, SIGNED, &WINDOWS),
            Ok(())
        );
        let other_key = verify(PAYLOAD, signature(&MAC), PUBLIC_KEY, SIGNED, &MAC);
        assert!(other_key.unwrap_err().starts_with("서명이 맞지 않습니다"));
    }

    /// 스크립트가 서명하는 이름과 다르면 깔린 앱이 모든 업데이트를 거절한다
    #[test]
    fn release_script_signs_the_names_this_app_expects() {
        let script = include_str!("../../build/release.ps1");
        for target in [&WINDOWS, &MAC] {
            let entry = format!(
                "format = '{}'; signed = \"garmin-box_${{version}}{}\"",
                target.format, target.suffix
            );
            assert!(script.contains(&entry), "{entry}");
            assert!(script.contains(&format!("'{}'", target.platform)));
        }
    }

    #[test]
    fn fetch_downloads_verified_file_once() {
        let root = tempfile::tempdir().unwrap();
        let (base, downloads) = serve("9.9.9", PAYLOAD);
        let source = source(&base, root.path(), Version(0, 2, 0));
        for _ in 0..2 {
            let update = fetch(&source, &|| Ok(())).unwrap().unwrap();
            assert_eq!(update.version, SIGNED);
            assert_eq!(update.file, source.dir.join("9.9.9").join(MAC.file));
            assert_eq!(fs::read(&update.file).unwrap(), PAYLOAD);
        }
        assert_eq!(downloads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn fetch_replaces_broken_leftover_and_older_download() {
        let root = tempfile::tempdir().unwrap();
        let (base, downloads) = serve("9.9.9", PAYLOAD);
        let source = source(&base, root.path(), Version(0, 2, 0));
        fs::create_dir_all(source.dir.join("9.9.9")).unwrap();
        fs::create_dir_all(source.dir.join("9.9.8")).unwrap();
        fs::write(source.dir.join("9.9.9").join(MAC.file), "끊긴 파일").unwrap();
        let update = fetch(&source, &|| Ok(())).unwrap().unwrap();
        assert_eq!(fs::read(&update.file).unwrap(), PAYLOAD);
        assert_eq!(downloads.load(Ordering::SeqCst), 1);
        assert!(!source.dir.join("9.9.8").exists());
    }

    #[test]
    fn fetch_keeps_nothing_when_signature_is_wrong() {
        let root = tempfile::tempdir().unwrap();
        let (base, _) = serve("9.9.9", b"tampered");
        let source = source(&base, root.path(), Version(0, 2, 0));
        let error = fetch(&source, &|| Ok(())).unwrap_err();
        assert!(error.starts_with("서명이 맞지 않습니다"), "{error}");
        assert!(!source.dir.join("9.9.9").exists());
    }

    #[test]
    fn same_or_older_release_is_ignored_and_cleans_up() {
        for current in [SIGNED, Version(10, 0, 0)] {
            let root = tempfile::tempdir().unwrap();
            let (base, downloads) = serve("9.9.9", PAYLOAD);
            let source = source(&base, root.path(), current);
            fs::create_dir_all(source.dir.join("9.9.9")).unwrap(); // 이 버전으로 바꿀 때 쓴 파일
            let none = fetch(&source, &|| panic!("새 버전이 없으면 묻지 않는다"));
            assert_eq!(none, Ok(None));
            assert_eq!(downloads.load(Ordering::SeqCst), 0);
            assert!(!source.dir.join("9.9.9").exists());
        }
    }

    #[test]
    fn unreplaceable_app_is_not_downloaded() {
        let root = tempfile::tempdir().unwrap();
        let (base, downloads) = serve("9.9.9", PAYLOAD);
        let source = source(&base, root.path(), Version(0, 2, 0));
        let error = fetch(&source, &|| Err("옮기세요".into())).unwrap_err();
        assert_eq!(error, "새 버전(9.9.9)이 있지만 옮기세요");
        assert_eq!(downloads.load(Ordering::SeqCst), 0);
    }

    /// 틀리면 모든 업데이트의 서명 확인이 실패한다
    #[test]
    fn release_public_key_is_readable() {
        let error = verify(PAYLOAD, "서명 아님", PUBLIC_KEY, SIGNED, &MAC).unwrap_err();
        assert_eq!(error, "서명을 읽지 못했습니다"); // 공개 키는 읽고 서명에서 멈췄다
    }

    fn profile() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path(), &root.path().join("state"));
        fs::create_dir_all(paths.state()).unwrap();
        (root, paths)
    }

    const TICK: Duration = Duration::from_millis(1);

    #[test]
    fn install_waits_for_window_and_sync() {
        let _serial = crate::test_support::serial();
        let (_root, paths) = profile();
        let hold = |name| AppLock::try_acquire(&paths, name).unwrap().unwrap();
        let (window, sync) = (hold(LockName::Window), hold(LockName::Work));
        let deployed = Arc::new(AtomicUsize::new(0));
        let (count, installing) = (deployed.clone(), paths.clone());
        let install = std::thread::spawn(move || {
            let mut deploy = || {
                // 바꾸는 동안에는 동기화가 시작되지 않는다
                let work = AppLock::try_acquire(&installing, LockName::Work).unwrap();
                assert!(work.is_none());
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            };
            install_when_idle(&installing, &mut deploy, Duration::from_secs(20), TICK)
        });
        let still_waiting = || {
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(deployed.load(Ordering::SeqCst), 0);
        };
        still_waiting();
        drop(window);
        still_waiting(); // 창은 닫혔지만 동기화가 진행 중이다
        drop(sync);
        assert_eq!(install.join().unwrap(), Ok(()));
        assert_eq!(deployed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn install_retries_then_reports() {
        let _serial = crate::test_support::serial();
        let (_root, paths) = profile();
        for (failing, result) in [(2, Ok(())), (99, Err("잠겨 있음 11".to_string()))] {
            let mut tries = 0;
            let mut deploy = || {
                tries += 1;
                if tries > failing {
                    Ok(())
                } else {
                    Err(format!("잠겨 있음 {tries}"))
                }
            };
            assert_eq!(
                install_when_idle(&paths, &mut deploy, Duration::from_secs(20), TICK),
                result
            );
        }
    }

    #[test]
    fn install_that_gives_up_waiting_says_why() {
        let _serial = crate::test_support::serial();
        let (_root, paths) = profile();
        let _sync = AppLock::try_acquire(&paths, LockName::Work).unwrap();
        let mut deploy = || panic!("동기화 중에는 바꾸지 않는다");
        let wait = Duration::from_millis(50);
        let error = install_when_idle(&paths, &mut deploy, wait, TICK).unwrap_err();
        assert!(error.contains("동기화가 끝나지 않아"), "{error}");
        // 같이 기다리던 다른 설치가 끝냈으면 실패가 아니다
        fs::write(paths.installed_version(), env!("CARGO_PKG_VERSION")).unwrap();
        assert_eq!(install_when_idle(&paths, &mut deploy, wait, TICK), Ok(()));
    }

    /// 먼저 기다리던 설치가 그만두며 남긴 까닭은, 나중 설치가 끝나면 옛것이다. 그 까닭은 나중 설치가 기다리는 동안에도 생긴다
    #[test]
    fn finished_install_clears_reason_left_by_earlier_one() {
        let _serial = crate::test_support::serial();
        let (_root, paths) = profile();
        let mut deploy = || {
            record_error(&paths, "기다리다 그만두었습니다");
            Ok(())
        };
        let wait = Duration::from_secs(20);
        assert_eq!(install_when_idle(&paths, &mut deploy, wait, TICK), Ok(()));
        assert_eq!(take_error(&paths), None);
    }

    /// 동기화를 기다리는 동안 다음 버전의 설치도 줄을 서면, 어느 쪽이 먼저 잠금을 잡든 새 버전이 남아야 한다
    #[test]
    fn late_install_does_not_replace_newer_version() {
        let _serial = crate::test_support::serial();
        let (_root, paths) = profile();
        let wait = Duration::from_secs(20);
        for (installed, deploys) in [("99.0.0", 0), (env!("CARGO_PKG_VERSION"), 1), ("0.0.1", 1)] {
            fs::write(paths.installed_version(), installed).unwrap();
            let mut count = 0;
            let mut deploy = || {
                count += 1;
                Ok(())
            };
            assert_eq!(install_when_idle(&paths, &mut deploy, wait, TICK), Ok(()));
            assert_eq!(count, deploys, "{installed}");
        }
    }

    /// `version`으로 바뀌었는데 설치가 끊긴 앱
    #[cfg(target_os = "macos")]
    fn interrupted(root: &Path, paths: &Paths, version: &str) {
        let program = app(&root.join(version), version).join(PROGRAM);
        leave_link(paths, Version::parse(version).unwrap(), &program, &program).unwrap()
    }

    /// 앱은 더 새 버전으로 바뀌었는데 그 설치가 끊겼으면, 기다리던 예전 설치는 아무것도 바꾸지 않는다
    #[cfg(target_os = "macos")]
    #[test]
    fn late_install_leaves_interrupted_newer_version_alone() {
        let _serial = crate::test_support::serial();
        let (root, paths) = profile();
        interrupted(root.path(), &paths, "99.0.0");
        fs::write(paths.installed_version(), "0.0.1").unwrap();
        let mut deploy = || panic!("예전 버전으로 되돌린다");
        let wait = Duration::from_secs(20);
        assert_eq!(install_when_idle(&paths, &mut deploy, wait, TICK), Ok(()));
        assert!(place_pending(&paths)); // 다음 동기화가 이어서 설치한다
    }

    /// 이어받으면서 버전도 적어야 기다리던 예전 설치가 되돌리지 않는다
    #[cfg(target_os = "macos")]
    #[test]
    fn newest_pending_program_is_placed_with_its_version() {
        let (root, paths) = profile();
        for version in ["0.9.0", "0.10.0"] {
            interrupted(root.path(), &paths, version);
        }
        fs::create_dir(paths.installed_version()).unwrap(); // 버전을 적을 수 없는 자리
        assert!(!place_pending(&paths)); // 다시 띄우면 끝없이 이어받는다
        fs::remove_dir(paths.installed_version()).unwrap();
        fs::write(paths.installed_version(), "0.8.0").unwrap();
        assert!(place_pending(&paths));
        assert_eq!(fs::read_to_string(paths.exe()).unwrap(), "0.10.0");
        assert_eq!(installed_version(&paths), Some(Version(0, 10, 0)));
        assert!(!place_pending(&paths)); // 마친 것을 또 이어받거나 0.9.0으로 되돌리지 않는다
    }

    /// 링크는 앱을 바꾸기 전에 남긴다. 그 순간 돈 동기화가 이어받으면, 바꾸지 못했을 때 앱은 예전 버전인데 설치 폴더만 새 버전이 된다
    #[cfg(target_os = "macos")]
    #[test]
    fn nothing_is_pending_until_the_app_is_swapped() {
        let _serial = crate::test_support::serial();
        let (root, paths) = profile();
        let bundle = app(&root.path().join("Applications"), "old");
        let new = app(&root.path().join("staging"), "new");
        leave_link(&paths, SIGNED, &new.join(PROGRAM), &bundle.join(PROGRAM)).unwrap();
        assert!(!place_pending(&paths));
        assert!(!paths.exe().exists());
        let mut deployed = 0;
        let mut deploy = || {
            deployed += 1;
            Ok(())
        };
        let wait = Duration::from_secs(20);
        assert_eq!(install_when_idle(&paths, &mut deploy, wait, TICK), Ok(()));
        assert_eq!(deployed, 1); // 바꾸다 끊겼으면 앱의 버전을 기다리던 설치가 그대로 한다
        swap(&new, &bundle).unwrap();
        assert!(place_pending(&paths));
        assert_eq!(fs::read_to_string(paths.exe()).unwrap(), "new");
    }

    #[test]
    fn install_error_is_shown_once() {
        let (_root, paths) = profile();
        assert_eq!(take_error(&paths), None);
        record_error(&paths, "디스크가 가득 찼습니다");
        assert_eq!(take_error(&paths).unwrap(), "디스크가 가득 찼습니다");
        assert_eq!(take_error(&paths), None);
    }

    /// `folder/garmin-box.app`. 실행 파일 내용으로 버전을 구분한다
    #[cfg(target_os = "macos")]
    fn app(folder: &Path, version: &str) -> PathBuf {
        let bundle = folder.join("garmin-box.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::write(bundle.join("Contents/MacOS/GarminBox"), version).unwrap();
        bundle
    }

    /// 릴리스처럼 묶어 받아 둔 새 버전. 실행 파일 내용은 `new`다
    #[cfg(target_os = "macos")]
    fn pack(build: &Path, to: &Path) -> Downloaded {
        use std::os::unix::fs::PermissionsExt as _;
        let new = app(build, "new");
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        let file = to.join("new.tar.gz");
        let mut tar = Command::new("/usr/bin/tar");
        tar.arg("-czf").arg(&file).arg("-C").arg(build);
        assert!(tar.arg("garmin-box.app").status().unwrap().success());
        let version = SIGNED;
        Downloaded { version, file }
    }

    #[cfg(target_os = "macos")]
    fn installed(folder: &Path) -> (String, Vec<std::ffi::OsString>) {
        let exe = folder.join("garmin-box.app/Contents/MacOS/GarminBox");
        let names = fs::read_dir(folder).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name()).collect();
        (fs::read_to_string(exe).unwrap(), names)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bundle_is_swapped_whole_and_stays_readable_to_others() {
        use std::os::unix::fs::PermissionsExt as _;
        let _serial = crate::test_support::serial(); // umask는 프로세스 전체에 걸린다
        let (root, paths) = profile();
        let (applications, build) = (root.path().join("Applications"), root.path().join("build"));
        let bundle = app(&applications, "old");
        fs::write(bundle.join("Contents/removed-in-new"), "").unwrap();
        let update = pack(&build, root.path());
        let before = unsafe { libc::umask(0o077) }; // main과 같게
        let result = replace_bundle(&paths, &bundle, &update);
        unsafe { libc::umask(before) };
        assert_eq!(result, Ok(()));
        assert_eq!(
            installed(&applications),
            ("new".into(), vec!["garmin-box.app".into()])
        );
        assert!(place_pending(&paths)); // 설치가 끊기면 다음 동기화가 이어서 한다
        assert_eq!(fs::read_to_string(paths.exe()).unwrap(), "new");
        assert_eq!(installed_version(&paths), Some(SIGNED));
        assert!(!bundle.join("Contents/removed-in-new").exists());
        assert_eq!(
            fs::metadata(&bundle).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn broken_archive_keeps_the_current_app() {
        let _serial = crate::test_support::serial();
        let (root, paths) = profile();
        let applications = root.path().join("Applications");
        let bundle = app(&applications, "old");
        let (version, file) = (SIGNED, root.path().join("broken.tar.gz"));
        fs::write(&file, "압축 아님").unwrap();
        let error = replace_bundle(&paths, &bundle, &Downloaded { version, file }).unwrap_err();
        assert!(
            error.starts_with("앱을 새 버전으로 바꾸지 못했습니다: "),
            "{error}"
        );
        assert_eq!(
            installed(&applications),
            ("old".into(), vec!["garmin-box.app".into()])
        );
        assert!(!place_pending(&paths)); // 앱이 예전 버전이면 설치 폴더도 그대로 둔다
    }

    /// 맞바꾸지 못한 업데이트는 이어받지 않고, 먼저 끊긴 설치는 그대로 이어받는다
    #[cfg(target_os = "macos")]
    #[test]
    fn failed_swap_keeps_only_the_earlier_update_pending() {
        let _serial = crate::test_support::serial();
        let (root, paths) = profile();
        let (applications, build) = (root.path().join("Applications"), root.path().join("build"));
        fs::create_dir(&applications).unwrap();
        let update = pack(&build, root.path());
        let missing = applications.join("garmin-box.app"); // 없는 번들과는 맞바꿀 수 없다
        assert!(replace_bundle(&paths, &missing, &update).is_err());
        assert_eq!(pending(&paths), None);
        assert_eq!(fs::read_dir(&applications).unwrap().count(), 0);
        for version in ["9.9.8", "9.9.9"] {
            interrupted(root.path(), &paths, version);
            assert!(replace_bundle(&paths, &missing, &update).is_err());
            assert!(place_pending(&paths));
            assert_eq!(fs::read_to_string(paths.exe()).unwrap(), version);
        }
    }

    /// 앱 옆에 있던 폴더는 이름이 비슷해도 이 실행이 만든 것이 아니다
    #[cfg(target_os = "macos")]
    #[test]
    fn folder_already_next_to_the_app_is_kept() {
        let _serial = crate::test_support::serial();
        let (root, paths) = profile();
        let (applications, build) = (root.path().join("Applications"), root.path().join("build"));
        let bundle = app(&applications, "old");
        let mine = applications.join(".garmin-box-update/mine.txt");
        fs::create_dir(mine.parent().unwrap()).unwrap();
        fs::write(&mine, "내 파일").unwrap();
        drop(staging(&bundle).unwrap()); // 쓸 수 있는 위치인지 볼 때
        let update = pack(&build, root.path());
        assert_eq!(replace_bundle(&paths, &bundle, &update), Ok(())); // 바꿀 때
        assert_eq!(fs::read_to_string(&mine).unwrap(), "내 파일");
        assert_eq!(fs::read_dir(&applications).unwrap().count(), 2); // 임시 폴더는 남지 않는다
    }
}
