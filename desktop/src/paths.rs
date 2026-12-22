use std::path::{Path, PathBuf};

/// 고정 경로. 자식 Python(`Path.home()`, `run_batch.state_directory()`)과 같은 위치를 본다.
#[derive(Clone, Debug)]
pub struct Paths {
    home: PathBuf,
    state: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Paths, String> {
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .ok_or(format!("{name} 환경 변수가 없습니다."))
        };
        #[cfg(windows)]
        return Ok(Paths::under(
            &var("USERPROFILE")?,
            &var("LOCALAPPDATA")?.join("garmin-box"),
        ));
        #[cfg(not(windows))]
        {
            let home = var("HOME")?;
            Ok(Paths::under(
                &home,
                &home.join("Library/Application Support/garmin-box"),
            ))
        }
    }

    pub fn under(home: &Path, state: &Path) -> Paths {
        Paths {
            home: home.into(),
            state: state.into(),
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn state(&self) -> PathBuf {
        self.state.clone()
    }

    pub fn exe(&self) -> PathBuf {
        self.state.join(if cfg!(windows) {
            "GarminBox.exe"
        } else {
            "GarminBox"
        })
    }

    pub fn runtime(&self) -> PathBuf {
        self.state.join("runtime")
    }

    pub fn python(&self) -> PathBuf {
        self.runtime().join(if cfg!(windows) {
            "python/python.exe"
        } else {
            "python/bin/python3"
        })
    }

    pub fn run_batch(&self) -> PathBuf {
        self.runtime().join("app/run_batch.py")
    }

    pub fn garmin_example(&self) -> PathBuf {
        let site = if cfg!(windows) {
            "python/Lib/site-packages"
        } else {
            "python/lib/python3.13/site-packages"
        };
        self.runtime()
            .join(site)
            .join("garmindb/GarminConnectConfig.json.example")
    }

    pub fn settings(&self) -> PathBuf {
        self.state.join("settings.json")
    }

    pub fn status(&self) -> PathBuf {
        self.state.join("status.json")
    }

    /// 받아 둔 새 버전 (버전마다 폴더 하나)
    pub fn update_dir(&self) -> PathBuf {
        self.state.join("update")
    }

    /// 설치하지 못한 까닭. 창이 없을 때 실패하므로 남겨 두었다가 다음에 창을 열 때 알린다
    pub fn update_error(&self) -> PathBuf {
        self.state.join("update-error.txt")
    }

    /// 설치된 실행 파일의 버전. 늦게 차례가 온 예전 설치가 새 버전을 되돌리지 않게 본다
    pub fn installed_version(&self) -> PathBuf {
        self.state.join("version.txt")
    }

    /// 업데이트로 바꾼 앱을 가리키는 링크를 두는 폴더(Mac만, `update::leave_link`).
    /// 앱이 설치된 것보다 새 버전이면 설치가 끊긴 것이라, 다음 동기화가 앱의 실행 파일을 설치한다
    pub fn pending_dir(&self) -> PathBuf {
        self.state.join("next")
    }

    pub fn garmindb_dir(&self) -> PathBuf {
        self.home.join(".GarminDb")
    }

    pub fn garmin_config(&self) -> PathBuf {
        self.garmindb_dir().join("GarminConnectConfig.json")
    }

    /// GarminDB 운영 토큰
    pub fn token(&self) -> PathBuf {
        self.garmindb_dir().join("garmin_tokens.json")
    }

    /// 연결 확인용 토큰 (run_batch.py와 같은 이름). 설정을 저장할 때만 운영 토큰이 된다
    pub fn check_token(&self) -> PathBuf {
        self.garmindb_dir().join("garmin_tokens.check.json")
    }

    pub fn env_file(&self) -> PathBuf {
        self.home.join(".garmin-box.env")
    }
}

/// 정보 입력 전에 통과해야 한다. 문제가 없으면 None.
pub fn preflight(paths: &Paths) -> Option<String> {
    let state = paths.state();
    // Windows Python 번들은 비 ASCII 경로의 CA 파일을 libcurl이 읽지 못한다(C# 실행 검증 기록). 우회하지 않고 멈춘다
    if cfg!(windows) && !state.to_string_lossy().is_ascii() {
        return Some(format!(
            "현재 Python 번들은 한글 등 비 ASCII 설치 경로에서 인증서를 읽지 못합니다. 이 PC에서는 설정을 진행할 수 없습니다.\n경로: {}",
            state.display()
        ));
    }
    // 실행마다 다른 이름: 동시에 연 다른 실행이 같은 파일을 먼저 지워 이 검사가 실패하지 않게
    let probe = state.join(format!(".write-check-{}", std::process::id()));
    let written = std::fs::create_dir_all(&state)
        .and_then(|()| std::fs::write(&probe, ""))
        .and_then(|()| std::fs::remove_file(&probe));
    let hint = if cfg!(windows) {
        "Windows 정책이나 권한을 확인하세요."
    } else {
        "권한을 확인하세요."
    };
    written.err().map(|error| {
        format!(
            "설치 폴더에 쓸 수 없습니다. {hint}\n경로: {}\n{error}",
            state.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_os_layout() {
        let paths = Paths::under(Path::new("/h"), Path::new("/s"));
        assert_eq!(paths.runtime(), Path::new("/s/runtime"));
        assert_eq!(paths.run_batch(), Path::new("/s/runtime/app/run_batch.py"));
        assert_eq!(paths.settings(), Path::new("/s/settings.json"));
        assert_eq!(paths.status(), Path::new("/s/status.json"));
        assert_eq!(paths.env_file(), Path::new("/h/.garmin-box.env"));
        assert_eq!(
            paths.garmin_config(),
            Path::new("/h/.GarminDb/GarminConnectConfig.json")
        );
        assert_eq!(paths.token(), Path::new("/h/.GarminDb/garmin_tokens.json"));
        assert_eq!(
            paths.check_token(),
            Path::new("/h/.GarminDb/garmin_tokens.check.json")
        );
        if cfg!(windows) {
            assert_eq!(paths.exe(), Path::new("/s/GarminBox.exe"));
            assert_eq!(paths.python(), Path::new("/s/runtime/python/python.exe"));
            assert!(
                paths.garmin_example().ends_with(
                    "python/Lib/site-packages/garmindb/GarminConnectConfig.json.example"
                )
            );
        } else {
            assert_eq!(paths.exe(), Path::new("/s/GarminBox"));
            assert_eq!(paths.python(), Path::new("/s/runtime/python/bin/python3"));
            assert!(paths.garmin_example().ends_with(
                "python/lib/python3.13/site-packages/garmindb/GarminConnectConfig.json.example"
            ));
        }
    }

    #[test]
    #[cfg(windows)]
    fn non_ascii_install_path_stops_before_anything() {
        let root = tempfile::tempdir().unwrap();
        let korean = root.path().join("홍길동");
        let problem = preflight(&Paths::under(root.path(), &korean.join("garmin-box"))).unwrap();
        assert!(problem.starts_with(
            "현재 Python 번들은 한글 등 비 ASCII 설치 경로에서 인증서를 읽지 못합니다. 이 PC에서는 설정을 진행할 수 없습니다."
        ));
        assert!(problem.contains(&korean.join("garmin-box").display().to_string()));
        assert!(!korean.exists(), "파일 배치 전에 멈춘다");
    }

    #[test]
    fn preflight_reports_unwritable_state() {
        let root = tempfile::tempdir().unwrap();
        let blocked = root.path().join("state");
        std::fs::write(&blocked, "").unwrap(); // 폴더 자리에 파일
        let message = preflight(&Paths::under(root.path(), &blocked)).expect("문제를 알려야 한다");
        assert!(
            message.starts_with("설치 폴더에 쓸 수 없습니다."),
            "{message}"
        );
        assert!(preflight(&Paths::under(root.path(), &root.path().join("ok"))).is_none());
    }

    /// 동시에 연 다른 실행의 검사 파일(예전 고정 이름 .write-check)이 있거나 먼저 지워져도 이 검사는 실패하지 않는다
    #[test]
    fn preflight_ignores_another_runs_probe() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        std::fs::create_dir_all(state.join(".write-check")).unwrap(); // 지울 수 없는 자리
        assert_eq!(preflight(&Paths::under(root.path(), &state)), None);
    }
}
