//! Mac 업데이트는 앱 번들을 먼저 바꾼다. 그 뒤 설치가 끊기면(창을 닫자마자 Mac을 끔) 다음 동기화가 이어서 설치하는지 실제 프로그램으로 본다.
#![cfg(target_os = "macos")]
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::process::Command;

use garmin_box::paths::Paths;

#[test]
fn sync_installs_program_of_swapped_app_and_restarts_as_it() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("Library/Application Support/garmin-box");
    let paths = Paths::under(home.path(), &state);
    let app = home.path().join("garmin-box.app/Contents/MacOS/GarminBox");
    fs::create_dir_all(app.parent().unwrap()).unwrap();
    fs::create_dir_all(paths.pending_dir()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_GarminBox"), paths.exe()).unwrap();
    // 새 버전 대역: 받은 인수, 예전 프로그램이 잠금을 놓기 전에 적은 버전, 작업 잠금을 놓았는지를 남긴다
    fs::write(
        &app,
        "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho \"$@\" $(cat version.txt) > ran.txt\n/usr/bin/lockf -ks -t 0 sync.lock true && echo unlocked >> ran.txt\nexit 7\n",
    )
    .unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o755)).unwrap();
    let name = format!("9.9.9-{}", fs::metadata(&app).unwrap().ino());
    symlink(&app, paths.pending_dir().join(name)).unwrap();
    fs::write(paths.update_error(), "기다리다 그만두었습니다").unwrap();
    let status = Command::new(paths.exe())
        .arg("--sync")
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(7));
    assert_eq!(
        fs::read_to_string(state.join("ran.txt")).unwrap(),
        "--sync 9.9.9\nunlocked\n"
    );
    assert!(app.exists());
    assert!(fs::read(paths.exe()).unwrap().starts_with(b"#!/bin/sh")); // 다음 실행부터는 바로 새 버전이다
    assert!(!paths.update_error().exists()); // 이제 설치됐으므로 옛 까닭이다
}
