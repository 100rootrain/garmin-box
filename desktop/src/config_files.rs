//! settings.json·.env·Garmin 설정·status.json 읽기와 쓰기. 규칙은 이전 C# ConfigFiles.cs·setup_mac.py와 같다(같은 파일을 이어 쓴다).
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::paths::Paths;
use crate::secret;

/// 비밀값 없는 앱 상태. config_complete가 true일 때만 run_batch.py가 setup·sync를 실행한다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schedule_time: String,
    pub config_complete: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schedule_time: "09:10".into(),
            config_complete: false,
        }
    }
}

/// 없거나 깨졌으면 설정 미완료.
pub fn load_settings(paths: &Paths) -> Settings {
    fs::read_to_string(paths.settings())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_settings(paths: &Paths, settings: &Settings) -> io::Result<()> {
    atomic_write(&paths.settings(), &serde_json::to_string_pretty(settings)?)
}

/// KEY=VALUE, 첫 '='만 구분자. run_batch.py와 같은 규칙. 맨 앞 BOM은 Python(utf-8-sig)·이전 C#처럼 뗀다.
pub fn parse_env(text: &str) -> BTreeMap<String, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split('\n')
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('=').filter(|(key, _)| !key.is_empty()))
        .map(|(key, value)| (key.trim().to_string(), value.to_string()))
        .collect()
}

pub fn format_env(values: &BTreeMap<String, String>) -> Result<String, String> {
    let mut text = String::new();
    for (key, value) in values {
        if format!("{key}{value}").contains(['\r', '\n', '\0']) {
            return Err(format!(
                "{key} 값에는 줄바꿈이나 NUL 문자를 넣을 수 없습니다."
            ));
        }
        text.push_str(&format!("{key}={value}\n"));
    }
    Ok(text)
}

/// 기존 파일이 있으면 알 수 없는 설정·사용자 지정 데이터 경로를 보존하고, 없으면 번들 GarminDB 예제에서 시작한다.
/// 깨진 기존 파일은 거부한다(기본값으로 덮어쓰지 않는다).
pub fn merge_garmin_config(
    existing: Option<&str>,
    example: &str,
    email: &str,
    password: Option<&str>,
) -> Result<String, String> {
    let mut root: Value =
        serde_json::from_str(existing.unwrap_or(example)).map_err(|error| error.to_string())?;
    let root_map = root
        .as_object_mut()
        .ok_or("Garmin 설정이 JSON 객체가 아닙니다.")?;
    let credentials = root_map
        .entry("credentials")
        .or_insert_with(|| Value::Object(Map::new()));
    if !credentials.is_object() {
        *credentials = Value::Object(Map::new());
    }
    let credentials = credentials.as_object_mut().unwrap();
    credentials.insert("user".into(), email.into());
    if let Some(password) = password {
        credentials.insert("password".into(), password.into());
        credentials.insert("secure_password".into(), false.into());
        credentials.insert("password_file".into(), Value::Null);
    }
    serde_json::to_string_pretty(&root).map_err(|error| error.to_string())
}

/// 보호된 임시 파일에 완성한 뒤 교체하고 직전 파일을 .bak 하나로 보관한다. 실패하면 임시 파일을 지운다.
/// 기존 대상·백업을 먼저 보호해서, 교체 결과와 백업 모두 제한된 권한을 가진다.
pub fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
    let backup = with_suffix(path, ".bak");
    let temp = with_suffix(path, ".tmp");
    for existing in [path, backup.as_path()] {
        if existing.is_file() {
            secret::protect(existing)?;
        }
    }
    remove_file(&temp)?;
    let result = (|| {
        let mut file = secret::create_private(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if path.exists() {
            // 백업도 처음부터 제한된 파일로 만든다: 복사본은 Windows에서 부모 폴더의 넓은 권한을 물려받는다
            let old = fs::read(path)?;
            remove_file(&backup)?;
            secret::create_private(&backup)?.write_all(&old)?;
        }
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = remove_file(&temp);
    }
    result
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// 연결 확인을 통과한 입력. 비밀값이 None이면 저장된 값을 쓴다.
#[derive(Clone, Debug, Default)]
pub struct SaveRequest {
    pub email: String,
    pub password: Option<String>,
    pub dsn: Option<String>,
    pub token: Option<String>,
    pub gist_id: String,
    pub gist_filename: String,
    pub schedule_time: String,
    /// 연결 확인 결과의 garmin.db_path. 다른 계정의 DB가 있으면 계정 변경을 막는다
    pub db_path: PathBuf,
}

/// 작업 잠금을 잡은 상태에서 부른다. 두 파일 저장과 권한 확인이 모두 끝나야 설정 완료로 표시한다.
/// 파일 간 자동 롤백은 없다: 중간에 실패하면 미완료 상태로 남아 동기화가 막히고, 사용자가 다시 저장한다.
pub fn save_all(paths: &Paths, request: &SaveRequest) -> Result<(), String> {
    let text = |error: io::Error| error.to_string();
    let config_path = paths.garmin_config();
    // 쓰기 전에 모든 값을 만들고 검사한다: 깨진 설정이나 줄바꿈이 든 값이면 아무 파일도 바꾸지 않는다
    let existing = config_path
        .is_file()
        .then(|| fs::read_to_string(&config_path))
        .transpose()
        .map_err(text)?;
    let example = match existing {
        Some(_) => String::new(),
        None => fs::read_to_string(paths.garmin_example()).map_err(text)?,
    };
    let email = request.email.trim();
    let garmin = merge_garmin_config(
        existing.as_deref(),
        &example,
        email,
        request.password.as_deref(),
    )
    .map_err(|_| {
        format!(
            "Garmin 설정 파일을 읽지 못해 저장하지 않았습니다: {}",
            config_path.display()
        )
    })?;
    let env_path = paths.env_file();
    let mut env = if env_path.is_file() {
        parse_env(&fs::read_to_string(&env_path).map_err(text)?)
    } else {
        BTreeMap::new()
    };
    for (key, value) in [("SUPA_DSN", &request.dsn), ("GITHUB_TOKEN", &request.token)] {
        if let Some(value) = value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            env.insert(key.into(), value.into());
        }
    }
    env.insert("GIST_ID".into(), request.gist_id.trim().into());
    env.insert("GIST_FILENAME".into(), request.gist_filename.trim().into());
    let env_text = format_env(&env)?;

    // 확인 뒤 수동 동기화가 DB를 처음 만들었을 수 있어 여기서 다시 막는다 (run_batch.refuse_account_change와 같은 규칙)
    let saved = existing.as_deref().and_then(user_of).unwrap_or_default();
    let same_account = saved.to_lowercase() == email.to_lowercase();
    if !same_account && !saved.is_empty() && request.db_path.exists() {
        let _ = remove_file(&paths.check_token()); // 거부한 계정의 확인 토큰이 다음 같은 계정 저장에서 운영 토큰이 되지 않게
        let place = if cfg!(windows) { "PC" } else { "Mac" };
        return Err(format!(
            "이 {place}에는 다른 Garmin 계정의 운동 DB가 있어 계정을 바꿀 수 없습니다."
        ));
    }
    // 계정을 바꾸면 새 이메일을 디스크에 쓰기 전에 이전 계정 토큰부터 지운다. 중간에 실패한 뒤 재시도할 때는 저장된
    // 이메일이 이미 새 계정이라 같은 계정으로 보이므로, 그때 남은 토큰을 새 계정 것으로 오인하지 않게 한다.
    if !same_account {
        remove_file(&paths.token()).map_err(text)?;
    }
    let settings = Settings {
        schedule_time: request.schedule_time.clone(),
        config_complete: false,
    };
    save_settings(paths, &settings).map_err(text)?;
    fs::create_dir_all(paths.garmindb_dir()).map_err(text)?;
    secret::protect_tree(&paths.garmindb_dir()).map_err(text)?; // 기존 설정·토큰·백업의 과도한 권한도 여기서 정리
    atomic_write(&config_path, &garmin).map_err(text)?;
    atomic_write(&env_path, &env_text).map_err(text)?;
    // 연결 확인에서 받은 토큰은 설정이 저장된 뒤에만 운영 토큰이 된다
    if paths.check_token().exists() {
        fs::rename(paths.check_token(), paths.token()).map_err(text)?;
    }
    save_settings(
        paths,
        &Settings {
            config_complete: true,
            ..settings
        },
    )
    .map_err(text)
}

fn user_of(json: &str) -> Option<String> {
    serde_json::from_str::<Value>(json).ok()?["credentials"]["user"]
        .as_str()
        .map(String::from)
}

pub fn read_status(paths: &Paths) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(paths.status()).ok()?).ok()
}

/// Python이 상태를 쓰지 못한 경우(시간 초과로 종료, 시작 실패)에만 쓴다. 모양은 run_batch.write_status와 같다.
pub fn write_failure_status(paths: &Paths, mode: &str, message: &str) -> io::Result<()> {
    let status = json!({
        "finished_at": chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        "mode": mode,
        "result": "failed",
        "message": message,
        "warnings": [],
    });
    atomic_write(&paths.status(), &serde_json::to_string_pretty(&status)?)
}

/// 상태 파일이 실행 전 그대로인 오류 종료만 기본 실패로 남긴다. Python이 남긴 reauth·실패 원인은 덮어쓰지 않는다.
pub fn record_unreported_failure(
    paths: &Paths,
    mode: &str,
    before: Option<SystemTime>,
    exit_code: i32,
) -> io::Result<()> {
    let now = fs::metadata(paths.status())
        .and_then(|meta| meta.modified())
        .ok();
    if exit_code != 0 && now == before {
        write_failure_status(
            paths,
            mode,
            &format!("결과를 남기지 못하고 종료됐습니다(종료 코드 {exit_code}). 다시 시도하세요."),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    struct Profile {
        _root: tempfile::TempDir,
        paths: Paths,
    }

    /// 상태 폴더·~/.GarminDb·번들 예제가 있는 임시 프로필
    fn profile() -> Profile {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
        fs::create_dir_all(paths.state()).unwrap();
        fs::create_dir_all(paths.garmindb_dir()).unwrap();
        fs::create_dir_all(paths.garmin_example().parent().unwrap()).unwrap();
        fs::write(paths.garmin_example(), r#"{"credentials":{"user":"","secure_password":false,"password":"","password_file":null},"data":{"download_latest_activities":25}}"#).unwrap();
        Profile { _root: root, paths }
    }

    fn request(email: &str) -> SaveRequest {
        SaveRequest {
            email: email.into(),
            password: Some("pw".into()),
            dsn: Some("postgresql://x".into()),
            token: Some("ghp_x".into()),
            gist_id: "abcdef1".into(),
            gist_filename: "garmin-stats".into(),
            schedule_time: "07:30".into(),
            db_path: PathBuf::from("/no/such/garmin_activities.db"),
        }
    }

    fn read(path: impl AsRef<Path>) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn env_keeps_equals_unicode_and_empty_values() {
        let values = BTreeMap::from([
            (
                "SUPA_DSN".to_string(),
                "host=db password='a=b' 한글".to_string(),
            ),
            ("GIST_FILENAME".to_string(), String::new()),
            ("GITHUB_TOKEN".to_string(), "ghp_x".to_string()),
        ]);
        assert_eq!(parse_env(&format_env(&values).unwrap()), values);
        assert_eq!(
            parse_env("# 주석\n=x\nA=1\r\n"),
            BTreeMap::from([("A".to_string(), "1".to_string())])
        );
    }

    #[test]
    fn env_drops_leading_bom_like_python_and_csharp() {
        assert_eq!(
            parse_env("\u{feff}SUPA_DSN=x\nA=1\n"),
            BTreeMap::from([
                ("A".to_string(), "1".to_string()),
                ("SUPA_DSN".to_string(), "x".to_string())
            ])
        );
    }

    #[test]
    fn env_rejects_line_breaks_and_nul() {
        for value in ["a\nb", "a\rb", "a\0b"] {
            assert!(
                format_env(&BTreeMap::from([("X".to_string(), value.to_string())])).is_err(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn garmin_config_keeps_unknown_settings_and_custom_data_path() {
        let existing = r#"{"directories":{"relative_to_home":false,"base_dir":"D:\\Health"},"custom":{"x":1},"credentials":{"user":"me@x.com","password":"old"}}"#;
        let merged: Value = serde_json::from_str(
            &merge_garmin_config(Some(existing), "{}", "me@x.com", None).unwrap(),
        )
        .unwrap();
        assert_eq!(merged["directories"]["base_dir"], "D:\\Health");
        assert_eq!(merged["custom"]["x"], 1);
        assert_eq!(merged["credentials"]["password"], "old"); // 빈 입력은 저장된 비밀번호를 지우지 않는다
    }

    #[test]
    fn new_garmin_config_starts_from_bundled_example() {
        let example = r#"{"credentials":{"user":"","secure_password":true,"password":"","password_file":"x"},"data":{"download_latest_activities":25}}"#;
        let merged: Value = serde_json::from_str(
            &merge_garmin_config(None, example, "me@x.com", Some("pw")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            merged["credentials"],
            json!({"user": "me@x.com", "secure_password": false, "password": "pw", "password_file": null})
        );
        assert_eq!(merged["data"]["download_latest_activities"], 25);
    }

    #[test]
    fn corrupt_garmin_config_is_not_overwritten() {
        assert!(merge_garmin_config(Some("{ broken"), "{}", "a", Some("b")).is_err());
        assert!(merge_garmin_config(Some("[1]"), "{}", "a", Some("b")).is_err());
    }

    #[test]
    fn atomic_write_keeps_one_backup() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.json");
        for text in ["1", "2", "3"] {
            atomic_write(&path, text).unwrap();
        }
        assert_eq!(read(&path), "3");
        assert_eq!(read(root.path().join("a.json.bak")), "2");
        assert!(!root.path().join("a.json.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn first_save_writes_private_files_and_completes() {
        use std::os::unix::fs::PermissionsExt;
        let profile = profile();
        let paths = &profile.paths;
        fs::write(
            paths.garmin_config(),
            r#"{"credentials":{"user":"me@x.com"}}"#,
        )
        .unwrap(); // 같은 계정: 토큰을 유지한다
        fs::write(paths.token(), "A").unwrap();
        fs::set_permissions(paths.token(), fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(paths.garmindb_dir(), fs::Permissions::from_mode(0o755)).unwrap();
        save_all(paths, &request("me@x.com")).unwrap();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(paths.garmindb_dir()), 0o700);
        for file in [
            paths.token(),
            paths.garmin_config(),
            paths.env_file(),
            paths.settings(),
        ] {
            assert_eq!(mode(file.clone()), 0o600, "{}", file.display());
        }
        assert_eq!(
            load_settings(paths),
            Settings {
                schedule_time: "07:30".into(),
                config_complete: true
            }
        );
        let env = parse_env(&read(paths.env_file()));
        assert_eq!(env["SUPA_DSN"], "postgresql://x");
        assert_eq!(env["GIST_ID"], "abcdef1");
        assert_eq!(env["GIST_FILENAME"], "garmin-stats");
    }

    #[test]
    fn blank_secrets_keep_saved_values_and_unknown_settings() {
        let profile = profile();
        let paths = &profile.paths;
        save_all(paths, &request("me@x.com")).unwrap();
        fs::write(
            paths.env_file(),
            format!("{}EXTRA=1\n", read(paths.env_file())),
        )
        .unwrap();
        let again = SaveRequest {
            password: None,
            dsn: None,
            token: None,
            gist_filename: "other".into(),
            ..request("me@x.com")
        };
        save_all(paths, &again).unwrap();
        let env = parse_env(&read(paths.env_file()));
        assert_eq!(
            (
                env["SUPA_DSN"].as_str(),
                env["GITHUB_TOKEN"].as_str(),
                env["EXTRA"].as_str()
            ),
            ("postgresql://x", "ghp_x", "1")
        );
        assert_eq!(env["GIST_FILENAME"], "other");
        let garmin: Value = serde_json::from_str(&read(paths.garmin_config())).unwrap();
        assert_eq!(garmin["credentials"]["password"], "pw");
    }

    #[test]
    fn failed_save_leaves_sync_blocked() {
        let profile = profile();
        let paths = &profile.paths;
        fs::create_dir_all(paths.env_file()).unwrap(); // 같은 이름의 폴더 → .env 저장 실패
        fs::write(
            paths.garmin_config(),
            r#"{"credentials":{"user":"me@x.com"}}"#,
        )
        .unwrap(); // 같은 계정
        fs::write(paths.token(), "A").unwrap();
        fs::write(paths.check_token(), "B").unwrap();
        assert!(save_all(paths, &request("me@x.com")).is_err());
        assert!(!load_settings(paths).config_complete);
        assert!(!paths.home().join(".garmin-box.env.tmp").exists()); // 평문 비밀 임시 파일이 남지 않는다
        assert_eq!(read(paths.token()), "A"); // 저장이 끝나지 않으면 운영 토큰도 그대로
    }

    #[test]
    fn successful_save_marks_complete_and_promotes_checked_token() {
        let profile = profile();
        let paths = &profile.paths;
        fs::write(paths.token(), "old").unwrap();
        fs::write(paths.check_token(), "checked").unwrap();
        save_all(paths, &request("me@x.com")).unwrap();
        assert!(read(paths.settings()).contains("\"config_complete\": true")); // run_batch.py가 읽는 이름
        assert_eq!(read(paths.token()), "checked");
        assert!(!paths.check_token().exists());
    }

    #[test]
    fn account_change_is_refused_when_db_exists() {
        let profile = profile();
        let paths = &profile.paths;
        fs::write(
            paths.garmin_config(),
            r#"{"credentials":{"user":"a@x.com"}}"#,
        )
        .unwrap();
        fs::write(paths.token(), "A").unwrap();
        fs::write(paths.check_token(), "B").unwrap(); // DB가 없을 때 B로 확인했다
        let db = paths.state().join("garmin_activities.db");
        fs::write(&db, "").unwrap(); // 그 사이 A 설정의 수동 동기화가 DB를 만들었다
        let error = save_all(
            paths,
            &SaveRequest {
                db_path: db.clone(),
                ..request("b@x.com")
            },
        )
        .unwrap_err();
        let place = if cfg!(windows) { "PC" } else { "Mac" };
        assert_eq!(
            error,
            format!("이 {place}에는 다른 Garmin 계정의 운동 DB가 있어 계정을 바꿀 수 없습니다.")
        );
        assert_eq!(read(paths.token()), "A"); // 다음 동기화도 A로 로그인한다
        assert!(read(paths.garmin_config()).contains("a@x.com"));
        assert!(!paths.check_token().exists()); // 거부한 B의 확인 토큰은 남기지 않는다
        save_all(
            paths,
            &SaveRequest {
                db_path: db,
                ..request("A@X.com")
            },
        )
        .unwrap(); // 같은 계정은 통과
        assert_eq!(read(paths.token()), "A"); // B 토큰이 A 운영 토큰으로 승격되지 않았다
    }

    #[test]
    fn account_change_without_checked_token_drops_old_token() {
        let profile = profile();
        let paths = &profile.paths;
        fs::write(
            paths.garmin_config(),
            r#"{"credentials":{"user":"a@x.com"}}"#,
        )
        .unwrap();
        fs::write(paths.token(), "A").unwrap(); // 로컬 DB 없음, B 확인은 로그인만 되고 확인 토큰 저장은 실패했다
        save_all(paths, &request("b@x.com")).unwrap();
        assert!(!paths.token().exists()); // 다음 동기화는 A 토큰이 아니라 B 자격증명으로 로그인한다
        fs::write(paths.token(), "B").unwrap();
        save_all(paths, &request("B@x.com")).unwrap();
        assert_eq!(read(paths.token()), "B"); // 같은 계정이면 기존 토큰을 그대로 쓴다
    }

    #[test]
    fn retry_after_partial_account_change_does_not_reuse_old_token() {
        let profile = profile();
        let paths = &profile.paths;
        fs::write(
            paths.garmin_config(),
            r#"{"credentials":{"user":"a@x.com"}}"#,
        )
        .unwrap();
        fs::write(paths.token(), "A").unwrap();
        fs::write(paths.check_token(), "B").unwrap();
        fs::create_dir_all(paths.env_file()).unwrap(); // B 설정을 쓴 뒤 .env 저장 실패
        assert!(save_all(paths, &request("b@x.com")).is_err());
        assert!(read(paths.garmin_config()).contains("b@x.com")); // 디스크에는 이미 B
        assert!(!paths.token().exists()); // A 토큰은 B를 쓰기 전에 지웠다
        fs::remove_file(paths.check_token()).unwrap(); // 창을 닫아 확인 결과를 버렸다
        fs::remove_dir(paths.env_file()).unwrap();
        save_all(
            paths,
            &SaveRequest {
                password: None,
                ..request("b@x.com")
            },
        )
        .unwrap();
        assert!(load_settings(paths).config_complete);
        assert!(!paths.token().exists()); // 다음 로그인도 A 토큰이 아니라 B 자격증명
    }

    #[test]
    fn pasted_trailing_newline_is_trimmed_but_inner_newline_is_refused() {
        let profile = profile();
        let paths = &profile.paths;
        save_all(
            paths,
            &SaveRequest {
                dsn: Some("postgresql://x\n".into()),
                token: Some(" ghp_x\r\n".into()),
                ..request("me@x.com")
            },
        )
        .unwrap();
        let env = parse_env(&read(paths.env_file()));
        assert_eq!(
            (env["SUPA_DSN"].as_str(), env["GITHUB_TOKEN"].as_str()),
            ("postgresql://x", "ghp_x")
        );

        let before: Vec<String> = [paths.env_file(), paths.garmin_config(), paths.settings()]
            .iter()
            .map(read)
            .collect();
        assert!(
            save_all(
                paths,
                &SaveRequest {
                    dsn: Some("postgresql://a\nb".into()),
                    ..request("me@x.com")
                }
            )
            .is_err()
        );
        let after: Vec<String> = [paths.env_file(), paths.garmin_config(), paths.settings()]
            .iter()
            .map(read)
            .collect();
        assert_eq!(before, after); // 아무 파일도 바뀌지 않는다
    }

    #[test]
    fn unreported_failure_keeps_status_python_wrote() {
        let profile = profile();
        let paths = &profile.paths;
        let mtime = || {
            fs::metadata(paths.status())
                .ok()
                .and_then(|m| m.modified().ok())
        };
        fs::write(paths.status(), r#"{"result":"success"}"#).unwrap();
        let before = mtime();
        record_unreported_failure(paths, "sync", before, 0).unwrap();
        assert_eq!(read_status(paths).unwrap()["result"], "success"); // 정상 종료는 그대로
        fs::write(paths.status(), r#"{"result":"reauth"}"#).unwrap();
        fs::File::options()
            .write(true)
            .open(paths.status())
            .unwrap()
            .set_modified(before.unwrap() + std::time::Duration::from_secs(1))
            .unwrap();
        record_unreported_failure(paths, "sync", before, 4).unwrap();
        assert_eq!(read_status(paths).unwrap()["result"], "reauth"); // 이번 실행의 Python이 남긴 원인
        let before = mtime();
        record_unreported_failure(paths, "sync", before, 1).unwrap(); // Python이 아무것도 남기지 못하고 끝났다
        let status = read_status(paths).unwrap();
        assert_eq!(
            (status["mode"].as_str(), status["result"].as_str()),
            (Some("sync"), Some("failed"))
        );
        assert_eq!(
            status["message"],
            "결과를 남기지 못하고 종료됐습니다(종료 코드 1). 다시 시도하세요."
        );
        assert_eq!(status["warnings"], json!([]));
        assert!(
            chrono::DateTime::parse_from_str(
                status["finished_at"].as_str().unwrap(),
                "%Y-%m-%dT%H:%M:%S%:z"
            )
            .is_ok()
        );
    }
}
