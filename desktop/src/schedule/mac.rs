//! LaunchAgent `garmin-box`. 규칙은 setup_mac.register와 같고, 실행 대상만 상태 폴더의 GarminBox 복사본이다.
use std::fs;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output};
use std::time::Duration;

use chrono::{NaiveTime, Timelike};

use super::ScheduleOutcome;
use crate::config_files::load_settings;
use crate::paths::Paths;

pub const LABEL: &str = "garmin-box";

pub fn agent(paths: &Paths) -> PathBuf {
    paths.home().join("Library/LaunchAgents/garmin-box.plist")
}

/// 정해진 시각과 로그인 때 실행한다. 꺼져 있어 놓친 실행은 로그인 때 보충된다(그날 실행 여부는 headless가 판단).
pub fn agent_plist(exe: &Path, at: NaiveTime) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--sync</string>
		<string>--scheduled</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>StartCalendarInterval</key>
	<dict>
		<key>Hour</key>
		<integer>{}</integer>
		<key>Minute</key>
		<integer>{}</integer>
	</dict>
</dict>
</plist>
"#,
        escape(&exe.to_string_lossy()),
        at.hour(),
        at.minute()
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

pub fn register(paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String> {
    register_with(paths, at, &launchctl)
}

pub fn register_with(
    paths: &Paths,
    at: NaiveTime,
    launchctl: &dyn Fn(&[&str]) -> Output,
) -> Result<ScheduleOutcome, String> {
    install_with(paths, at, launchctl).inspect_err(|_| {
        let _ = fs::remove_file(agent(paths)); // 실패로 알렸는데 다음 로그인 때 등록되지 않게
    })
}

/// 실패해도 plist를 지우지 않는다: 예전 설치 전환은 실패하면 예전 plist로 되돌려 다음 실행에서 다시 등록한다.
fn install_with(
    paths: &Paths,
    at: NaiveTime,
    launchctl: &dyn Fn(&[&str]) -> Output,
) -> Result<ScheduleOutcome, String> {
    launchctl(&["bootout", &format!("{}/{LABEL}", domain())]); // 이미 등록된 이름은 bootstrap이 거부한다. 없으면 실패하지만 괜찮다
    let agent = agent(paths);
    let failed = |error: io::Error| format!("자동 실행을 등록하지 못했습니다: {error}");
    fs::create_dir_all(agent.parent().unwrap()).map_err(failed)?;
    replace(&agent, agent_plist(&paths.exe(), at)).map_err(failed)?;
    let target = agent.to_string_lossy();
    let mut last = String::new();
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500)); // bootout이 끝나기 전이면 잠시 실패한다
        }
        let done = launchctl(&["bootstrap", &domain(), &target]);
        if done.status.success() {
            let next_run = super::next_run(at, chrono::Local::now().naive_local());
            return Ok(ScheduleOutcome {
                registered: true,
                message: "매일 자동 실행을 등록했습니다.".into(),
                next_run: Some(next_run),
            });
        }
        last = stderr(&done);
    }
    Err(format!("자동 실행을 등록하지 못했습니다: {last}"))
}

/// 임시 파일에 쓰고 이름을 바꿔, 중간에 끝나도 예전 파일이나 새 파일 중 하나는 남게 한다.
/// 임시 파일은 점으로 시작하고 .plist로 끝나지 않아 launchd가 읽지 않는다.
fn replace(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let temp = path.with_file_name(".garmin-box.plist.tmp");
    fs::write(&temp, contents)?;
    fs::rename(&temp, path)
}

pub fn unregister(paths: &Paths) -> Result<(), String> {
    unregister_with(paths, &launchctl)
}

fn unregister_with(paths: &Paths, launchctl: &dyn Fn(&[&str]) -> Output) -> Result<(), String> {
    launchctl(&["bootout", &format!("{}/{LABEL}", domain())]); // 등록돼 있지 않으면 실패하지만 괜찮다
    match fs::remove_file(agent(paths)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(format!("자동 실행을 해제하지 못했습니다: {error}"))
        }
        _ => Ok(()),
    }
}

// shortcut: 시각은 plist가 아니라 저장한 설정에서 읽는다. Mac 등록은 bootout 뒤에 실패하면 작업이 내려가 어긋나기 어렵다. 어긋나는 경우가 생기면 plist의 StartCalendarInterval을 읽는다
pub fn registration(paths: &Paths) -> super::Registration {
    if launchctl(&["print", &format!("{}/{LABEL}", domain())])
        .status
        .success()
    {
        super::Registration::Daily(super::parse_time(&load_settings(paths).schedule_time))
    } else {
        super::Registration::Missing
    }
}

/// launchd에 올라간 작업이 이 실행 파일을 돌리는지. bootout이 실패하면 같은 이름으로 예전 작업이 남아 있을 수 있다.
fn runs_ours(paths: &Paths, launchctl: &dyn Fn(&[&str]) -> Output) -> bool {
    let printed = launchctl(&["print", &format!("{}/{LABEL}", domain())]);
    let program = format!("program = {}", paths.exe().to_string_lossy());
    printed.status.success()
        && String::from_utf8_lossy(&printed.stdout)
            .lines()
            .any(|line| line.trim_start() == program)
}

/// 터미널 설치(setup_mac.sh)에서 넘어온 경우를 정리한다. 작업 잠금을 잡은 상태에서 부른다.
pub fn migrate_legacy(paths: &Paths) -> Result<(), String> {
    migrate_legacy_with(paths, &launchctl)
}

/// 예전 Python을 가리키는 LaunchAgent는 저장된 시각으로 다시 등록하고, 그 뒤에 예전 app/ 폴더와 ~/Applications 런처를
/// 지운다. 등록돼 있지 않았으면 등록하지 않는다. 다시 등록한 뒤에는 plist가 새 실행 파일을 가리켜 다음 실행에서 건너뛴다.
/// 등록에 실패하면 예전 plist를 되돌려 두어, 다음 로그인에는 예전 예약이 돌고 다음 실행에서 다시 등록한다.
/// 예전 파일이 남아 있으면 전환이 끝나지 않은 것이다: 새 plist를 쓰고 bootstrap 전에 끝났을 수 있어 실제 등록을 확인한다.
/// plist는 지우지 않고 바꿔 쓰기만 해, 어느 순간에 끝나도 다음 실행이 다시 등록할 근거가 디스크에 남는다.
pub fn migrate_legacy_with(
    paths: &Paths,
    launchctl: &dyn Fn(&[&str]) -> Output,
) -> Result<(), String> {
    let ours = format!(
        "<string>{}</string>",
        escape(&paths.exe().to_string_lossy())
    );
    let app = paths.state().join("app");
    let launcher = paths.home().join("Applications/garmin-box.command");
    let migrating = app.exists() || launcher.exists();
    // 바이트로 읽는다: plutil로 바꾼 바이너리 plist도 예전 예약이고, 되돌릴 때 그대로 써야 한다
    let old = match fs::read(agent(paths)) {
        Ok(old) => Some(old),
        // 읽지 못한 것을 없는 것으로 보면 예약이 남은 채 그 예약이 돌리는 예전 파일을 지운다
        Err(error) if migrating && error.kind() != io::ErrorKind::NotFound => {
            return Err(format!(
                "{} 파일을 읽지 못해 예전 설치를 정리하지 않았습니다: {error}",
                agent(paths).display()
            ));
        }
        Err(_) => None, // 없으면 등록돼 있지 않았던 것이다. 예전 설치가 없으면 지울 것도 없다
    };
    if let Some(old) = old
        && (!String::from_utf8_lossy(&old).contains(&ours)
            || (migrating && !runs_ours(paths, launchctl)))
        && let Err(error) = install_with(
            paths,
            super::parse_time(&load_settings(paths).schedule_time),
            launchctl,
        )
    {
        let _ = replace(&agent(paths), &old); // 되돌리지 못해도 plist는 남아 다음 실행에서 다시 등록한다
        return Err(error);
    }
    let failed = |error: io::Error| format!("예전 설치를 정리하지 못했습니다: {error}");
    if app.exists() {
        fs::remove_dir_all(&app).map_err(failed)?;
    }
    if launcher.exists() {
        fs::remove_file(&launcher).map_err(failed)?;
    }
    Ok(())
}

fn launchctl(args: &[&str]) -> Output {
    Command::new("/bin/launchctl")
        .args(args)
        .output()
        .unwrap_or_else(|error| Output {
            status: ExitStatus::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: error.to_string().into_bytes(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_files::{Settings, save_settings};
    use serde_json::Value;
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    fn parse(plist: &str) -> Value {
        let mut child = Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), plist.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "plist 형식 오류");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn output(code: i32, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn profile() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
        fs::create_dir_all(paths.state()).unwrap();
        (root, paths)
    }

    #[test]
    fn plist_runs_installed_copy_daily_and_at_login() {
        let (_root, paths) = profile();
        let plist = parse(&agent_plist(
            &paths.exe(),
            NaiveTime::from_hms_opt(7, 5, 0).unwrap(),
        ));
        assert_eq!(plist["Label"], "garmin-box");
        assert_eq!(
            plist["ProgramArguments"],
            serde_json::json!([paths.exe().to_str().unwrap(), "--sync", "--scheduled"])
        );
        assert_eq!(
            plist["StartCalendarInterval"],
            serde_json::json!({"Hour": 7, "Minute": 5})
        );
        assert_eq!(plist["RunAtLoad"], true);
    }

    #[test]
    fn plist_escapes_ampersand_in_path() {
        let exe = Path::new("/Users/a&b <c>/GarminBox");
        let plist = parse(&agent_plist(
            exe,
            NaiveTime::from_hms_opt(9, 10, 0).unwrap(),
        ));
        assert_eq!(plist["ProgramArguments"][0], "/Users/a&b <c>/GarminBox");
    }

    #[test]
    fn register_bootstraps_after_bootout() {
        let (_root, paths) = profile();
        let calls = RefCell::new(Vec::new());
        let outcome = register_with(
            &paths,
            NaiveTime::from_hms_opt(9, 10, 0).unwrap(),
            &|args| {
                calls.borrow_mut().push(args.join(" "));
                output(0, "")
            },
        )
        .unwrap();
        assert!(outcome.registered);
        assert_eq!(outcome.message, "매일 자동 실행을 등록했습니다.");
        assert!(outcome.next_run.is_some());
        let uid = unsafe { libc::getuid() };
        assert_eq!(
            *calls.borrow(),
            [
                format!("bootout gui/{uid}/garmin-box"),
                format!("bootstrap gui/{uid} {}", agent(&paths).display())
            ]
        );
        assert!(
            fs::read_to_string(agent(&paths))
                .unwrap()
                .contains(paths.exe().to_str().unwrap())
        );
    }

    #[test]
    fn register_failure_removes_plist_and_reports() {
        let (_root, paths) = profile();
        let bootstraps = RefCell::new(0);
        let error = register_with(
            &paths,
            NaiveTime::from_hms_opt(9, 10, 0).unwrap(),
            &|args| {
                if args[0] == "bootstrap" {
                    *bootstraps.borrow_mut() += 1;
                    return output(5, "Bootstrap failed: 5: Input/output error\n");
                }
                output(0, "")
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            "자동 실행을 등록하지 못했습니다: Bootstrap failed: 5: Input/output error"
        );
        assert_eq!(*bootstraps.borrow(), 10);
        assert!(!agent(&paths).exists()); // 실패로 알렸는데 다음 로그인 때 등록되지 않게
    }

    fn legacy(paths: &Paths, registered: bool) -> PathBuf {
        fs::create_dir_all(paths.state().join("app")).unwrap();
        fs::write(paths.state().join("app/setup_mac.py"), "").unwrap();
        let launcher = paths.home().join("Applications/garmin-box.command");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, "").unwrap();
        if registered {
            fs::create_dir_all(agent(paths).parent().unwrap()).unwrap();
            fs::write(
                agent(paths),
                "<plist><string>/old/runtime/python/bin/python3</string></plist>",
            )
            .unwrap();
        }
        save_settings(
            paths,
            &Settings {
                schedule_time: "07:30".into(),
                config_complete: true,
            },
        )
        .unwrap();
        launcher
    }

    #[test]
    fn legacy_mac_install_is_migrated() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, true);
        let calls = RefCell::new(Vec::new());
        let fake = |args: &[&str]| {
            calls.borrow_mut().push(args[0].to_string());
            output(0, "")
        };
        migrate_legacy_with(&paths, &fake).unwrap();
        assert!(!paths.state().join("app").exists());
        assert!(!launcher.exists());
        let plist = parse(&fs::read_to_string(agent(&paths)).unwrap());
        assert_eq!(plist["ProgramArguments"][0], paths.exe().to_str().unwrap());
        assert_eq!(
            plist["StartCalendarInterval"],
            serde_json::json!({"Hour": 7, "Minute": 30})
        );
        assert_eq!(*calls.borrow(), ["bootout", "bootstrap"]);
        migrate_legacy_with(&paths, &fake).unwrap(); // 이미 새 실행 파일을 가리키면 다시 등록하지 않는다
        assert_eq!(calls.borrow().len(), 2);
    }

    /// 첫 재등록이 실패해도 예전 예약과 설치를 남겨, 다음 실행에서 다시 등록하고 그때 정리한다
    #[test]
    fn failed_reregistration_keeps_legacy_install_and_retries_next_time() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, true);
        let old = fs::read_to_string(agent(&paths)).unwrap();
        let error = migrate_legacy_with(&paths, &|args| {
            if args[0] == "bootstrap" {
                return output(5, "Bootstrap failed: 5: Input/output error\n");
            }
            output(0, "")
        })
        .unwrap_err();
        assert_eq!(
            error,
            "자동 실행을 등록하지 못했습니다: Bootstrap failed: 5: Input/output error"
        );
        assert_eq!(fs::read_to_string(agent(&paths)).unwrap(), old);
        assert!(paths.state().join("app/setup_mac.py").exists());
        assert!(launcher.exists());

        let calls = RefCell::new(Vec::new());
        migrate_legacy_with(&paths, &|args| {
            calls.borrow_mut().push(args[0].to_string());
            output(0, "")
        })
        .unwrap();
        assert_eq!(*calls.borrow(), ["bootout", "bootstrap"]);
        let plist = parse(&fs::read_to_string(agent(&paths)).unwrap());
        assert_eq!(plist["ProgramArguments"][0], paths.exe().to_str().unwrap());
        assert!(!paths.state().join("app").exists());
        assert!(!launcher.exists());
    }

    /// 예전 plist를 지운 뒤 새 plist를 쓰기 전에 끝나면(강제 종료) 다음 실행은 등록을 건너뛰고 예전 파일만 지운다.
    /// 새 파일을 만들 수 없게 막은 폴더(ACL)로 '지운 채 멈춘' 상태를 드러낸다: 실패해도 plist는 디스크에 남아야 한다
    #[test]
    fn reregistration_never_leaves_launch_agents_without_plist() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, true);
        let old = fs::read_to_string(agent(&paths)).unwrap();
        let dir = agent(&paths).parent().unwrap().to_path_buf();
        let chmod = |args: &[&str]| {
            assert!(
                Command::new("/bin/chmod")
                    .args(args)
                    .arg(&dir)
                    .status()
                    .unwrap()
                    .success()
            )
        };
        chmod(&["+a", "everyone deny add_file"]);
        let result = migrate_legacy_with(&paths, &|_| output(0, ""));
        chmod(&["-N"]);
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(agent(&paths)).unwrap(), old);
        assert!(paths.state().join("app/setup_mac.py").exists());
        assert!(launcher.exists());
    }

    /// plist를 읽지 못하면 없는 것으로 보지 않는다: 그러면 예약이 남은 채 그 예약이 돌리는 예전 파일을 지운다
    #[test]
    fn unreadable_plist_stops_migration_and_keeps_legacy_install() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, true);
        let chmod =
            |mode| fs::set_permissions(agent(&paths), fs::Permissions::from_mode(mode)).unwrap();
        chmod(0o000);
        let error =
            migrate_legacy_with(&paths, &|_| panic!("launchctl을 부르지 않는다")).unwrap_err();
        chmod(0o644);
        assert!(
            error.contains("파일을 읽지 못해 예전 설치를 정리하지 않았습니다"),
            "{error}"
        );
        assert!(paths.state().join("app/setup_mac.py").exists());
        assert!(launcher.exists());
    }

    /// plutil로 바꾼 바이너리 plist도 예전 예약이다. 다시 등록하고, 실패하면 원래 바이트 그대로 되돌린다
    #[test]
    fn binary_legacy_plist_is_migrated_and_restored_byte_for_byte() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, true);
        let at = NaiveTime::from_hms_opt(7, 30, 0).unwrap();
        fs::write(
            agent(&paths),
            agent_plist(Path::new("/old/runtime/python/bin/python3"), at),
        )
        .unwrap();
        let converted = Command::new("/usr/bin/plutil")
            .args(["-convert", "binary1"])
            .arg(agent(&paths))
            .status()
            .unwrap();
        assert!(converted.success());
        let old = fs::read(agent(&paths)).unwrap();
        migrate_legacy_with(&paths, &|args| {
            output(
                if args[0] == "bootstrap" { 5 } else { 0 },
                "Bootstrap failed: 5\n",
            )
        })
        .unwrap_err();
        assert_eq!(fs::read(agent(&paths)).unwrap(), old);
        assert!(launcher.exists());

        let calls = RefCell::new(Vec::new());
        migrate_legacy_with(&paths, &|args| {
            calls.borrow_mut().push(args[0].to_string());
            output(0, "")
        })
        .unwrap();
        assert_eq!(*calls.borrow(), ["bootout", "bootstrap"]);
        let plist = parse(&fs::read_to_string(agent(&paths)).unwrap());
        assert_eq!(plist["ProgramArguments"][0], paths.exe().to_str().unwrap());
        assert!(!paths.state().join("app").exists());
        assert!(!launcher.exists());
    }

    /// 새 plist를 쓰고 bootstrap 전에 끝났으면(강제 종료) 예전 파일이 남은 동안은 launchd에 올라간 작업이
    /// 새 실행 파일을 돌리는지 보고 아니면 다시 등록한다. bootout이 실패해 예전 작업이 남은 경우도 같다
    #[test]
    fn interrupted_migration_checks_launchd_while_legacy_files_remain() {
        for (loaded, expected) in [
            (None, vec!["print", "bootout", "bootstrap"]),
            (Some(false), vec!["print", "bootout", "bootstrap"]),
            (Some(true), vec!["print"]),
        ] {
            let (_root, paths) = profile();
            let launcher = legacy(&paths, true);
            fs::write(
                agent(&paths),
                agent_plist(&paths.exe(), NaiveTime::from_hms_opt(7, 30, 0).unwrap()),
            )
            .unwrap();
            let calls = RefCell::new(Vec::new());
            migrate_legacy_with(&paths, &|args| {
                calls.borrow_mut().push(args[0].to_string());
                match (args[0], loaded) {
                    ("print", None) => output(113, ""),
                    ("print", Some(ours)) => Output {
                        stdout: format!(
                            "gui/501/garmin-box = {{\n\tprogram = {}\n}}\n",
                            if ours {
                                paths.exe().display().to_string()
                            } else {
                                "/old/runtime/python/bin/python3".into()
                            }
                        )
                        .into_bytes(),
                        ..output(0, "")
                    },
                    _ => output(0, ""),
                }
            })
            .unwrap();
            assert_eq!(*calls.borrow(), expected, "loaded={loaded:?}");
            assert!(!paths.state().join("app").exists());
            assert!(!launcher.exists());
        }
    }

    #[test]
    fn unregistered_legacy_install_stays_unregistered() {
        let (_root, paths) = profile();
        let launcher = legacy(&paths, false);
        migrate_legacy_with(&paths, &|_| panic!("launchctl을 부르지 않는다")).unwrap();
        assert!(!paths.state().join("app").exists());
        assert!(!launcher.exists());
        assert!(!agent(&paths).exists());
    }
}
