//! 창 없는 동기화 (`--sync [--scheduled]`). GPUI를 시작하지 않아 Mac Dock에 아이콘이 뜨지 않는다.
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDateTime, NaiveTime};
use serde_json::Value;

use crate::app_lock::{AppLock, LockName};
use crate::config_files::{load_settings, read_status, write_failure_status};
use crate::install;
use crate::paths::Paths;
use crate::runner::{Launch, Mode, RunOptions, run_recorded};
use crate::schedule::parse_time;
#[cfg(target_os = "macos")]
use crate::update;

/// 로그아웃 등으로 launchd가 끝내라고 하거나(SIGTERM·SIGHUP) 터미널에서 Ctrl+C(SIGINT)를 누르면
/// 하위 프로세스 묶음을 정리하고 실패를 기록한다. Python은 다른 프로세스 그룹이라 SIGINT를 직접 받지 않는다.
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn stop_on_signals() {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        unsafe { libc::signal(signal, stop as *const () as libc::sighandler_t) };
    }
}

pub fn sync_command(paths: &Paths, scheduled: bool) -> i32 {
    #[cfg(unix)]
    stop_on_signals();
    // 받은 폴더의 예전 실행 파일로 돌리면 설치된 런타임을 예전 것으로 되돌리게 되므로, 설치된 실행 파일만 맞춘다
    let payload = install::payload().filter(|_| install::is_installed(paths));
    sync_with(
        paths,
        &Launch::installed(paths),
        payload,
        scheduled,
        // 잠자기에서 깨어나거나 로그인한 직후에는 Wi-Fi가 아직 없다. 그래도 없으면 실행해 실패를 기록한다
        &mut || {
            wait_until(
                github_reachable,
                Duration::from_secs(5 * 60),
                Duration::from_secs(5),
            )
        },
        &mut show,
    )
}

/// 수동 실행의 결과 안내. Mac은 터미널에 출력하고, Windows는 창 없이 실행되므로 메시지 창을 띄운다.
#[cfg(not(windows))]
fn show(message: &str) {
    println!("{message}");
}

#[cfg(windows)]
fn show(message: &str) {
    crate::message_box(message, false);
}

/// 예약 실행(Mac)은 setup_mac.scheduled 순서를 따른다: 그날 실행했으면 건너뛰고, 네트워크를 기다린 뒤 잠금 안에서
/// 다시 확인한다. 기다리는 동안 수동 동기화가 끝났으면 실행하지 않고, 연결하지 못해 실패한 것만 다시 한다.
/// Windows 예약은 작업 스케줄러가 놓친 실행을 보충하므로 Program.Sync처럼 바로 실행한다. 다만 작업 잠금을 기다렸다면
/// 그동안 수동 동기화가 끝났는지 Mac처럼 확인한다.
pub(crate) fn sync_with(
    paths: &Paths,
    launch: &Launch,
    payload: Option<(&[u8], &str)>,
    scheduled: bool,
    wait_network: &mut dyn FnMut(),
    show: &mut dyn FnMut(&str),
) -> i32 {
    let ran_today = || {
        already_ran(
            parse_time(&load_settings(paths).schedule_time),
            Local::now().naive_local(),
            read_status(paths).as_ref(),
        )
    };
    let catch_up = scheduled && cfg!(not(windows));
    if catch_up {
        if ran_today() {
            return 0;
        }
        wait_network();
        if STOP.load(std::sync::atomic::Ordering::SeqCst) {
            return 1; // 기다리는 동안 끝내라고 했다. 기록을 남기지 않아 다음 로그인 때 다시 보충한다
        }
    }
    let mut lock = AppLock::try_acquire(paths, LockName::Work);
    // 업데이트를 설치하는 중이면 끝난 뒤 돈다. 그냥 끝나면 Windows 작업은 다음 날까지 다시 돌지 않는다
    let waited = scheduled && matches!(lock, Ok(None));
    if waited {
        wait_until(
            || {
                lock = AppLock::try_acquire(paths, LockName::Work);
                !matches!(lock, Ok(None))
            },
            Duration::from_secs(4 * 60), // 동기화 제한 시간(55분)을 더해도 작업 스케줄러의 1시간 제한 안이다
            Duration::from_millis(100),
        );
    }
    let held = match lock {
        Ok(Some(held)) => held,
        Ok(None) => {
            if !scheduled {
                show("다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 실행하세요.");
            }
            return 1;
        }
        Err(error) => {
            if !scheduled {
                show(&error.to_string());
            }
            return 1;
        }
    };
    if (catch_up || waited)
        && read_status(paths).is_some_and(|status| status["kind"] != "network")
        && ran_today()
    {
        return 0;
    }
    // 업데이트가 앱 번들만 바꾸고 끊겼으면(창을 닫자마자 Mac을 끔) 설치를 이어서 하고, 새 프로그램으로 처음부터 다시 돈다.
    // 성공하면 돌아오지 않고 잠금도 풀린다. 새 프로그램을 띄우지 못하면 이번만 예전 버전으로 돈다
    #[cfg(target_os = "macos")]
    if update::place_pending(paths) {
        use std::os::unix::process::CommandExt as _;
        let _ = std::process::Command::new(paths.exe())
            .arg("--sync")
            .args(scheduled.then_some("--scheduled"))
            .exec();
    }
    let options = RunOptions {
        prompt: false,
        ..RunOptions::new(Mode::Sync)
    };
    let (_, no_codes) = mpsc::channel();
    // 업데이트가 실행 파일만 바꾸고 끊겼으면(창을 닫자마자 PC를 끔) 예전 코드로 돌지 않게 런타임부터 맞춘다
    let ready = payload.map_or(Ok(()), |payload| {
        install::ensure_runtime(paths, payload).inspect_err(|error| {
            let why = format!("시작하지 못했습니다: {error}");
            let _ = write_failure_status(paths, options.mode.as_str(), &why);
        })
    });
    let code = match ready.and_then(|()| {
        run_recorded(
            paths,
            launch,
            held.inheritable(),
            &options,
            &mut |_| {},
            &no_codes,
            &STOP,
        )
    }) {
        Ok(result) => result.exit_code,
        Err(_) => 1, // 문구는 status.json에 남았다
    };
    drop(held); // 안내 창이 잠금을 잡고 있지 않게 먼저 푼다
    if !scheduled {
        let status = read_status(paths);
        show(
            status
                .as_ref()
                .and_then(|status| status["message"].as_str())
                .unwrap_or("결과를 읽지 못했습니다."),
        );
    }
    code
}

/// 가장 최근 예정 시각 뒤에 끝난 실행(성공·실패 무관)이 있는지. now는 현지 시각이다.
pub fn already_ran(at: NaiveTime, now: NaiveDateTime, status: Option<&Value>) -> bool {
    let mut due = now.date().and_time(at);
    if due > now {
        due -= chrono::Duration::days(1);
    }
    let Some(finished) = status
        .and_then(|status| status["finished_at"].as_str())
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
    else {
        return false;
    };
    let finished = finished.with_timezone(&Local).naive_local();
    due <= finished && finished <= now
}

/// `ready`가 될 때까지 최대 max 기다린다. 끝내라는 신호(STOP)를 받으면 바로 멈춘다.
pub fn wait_until(mut ready: impl FnMut() -> bool, max: Duration, pause: Duration) {
    let stopped = || STOP.load(std::sync::atomic::Ordering::SeqCst);
    let until = Instant::now() + max;
    while Instant::now() < until && !stopped() {
        if ready() {
            return;
        }
        // sleep은 신호를 받아도 끝까지 자므로 잘게 나눠 자며 확인한다
        let resume = Instant::now() + pause;
        while Instant::now() < resume && !stopped() {
            std::thread::sleep(pause.min(Duration::from_millis(100)));
        }
    }
}

fn github_reachable() -> bool {
    ("api.github.com", 443)
        .to_socket_addrs()
        .is_ok_and(|mut addresses| {
            addresses
                .any(|address| TcpStream::connect_timeout(&address, Duration::from_secs(5)).is_ok())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_files::{Settings, save_settings};
    use chrono::{Local, TimeZone, Utc};
    use serde_json::json;
    use std::cell::Cell;
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    fn at(hour: u32, minute: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
    }

    fn day(d: u32, hour: u32, minute: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, d)
            .unwrap()
            .and_time(at(hour, minute))
    }

    /// 현지 시각을 Python isoformat처럼 시간대를 붙여 적는다
    fn finished(local: NaiveDateTime) -> Value {
        json!({ "finished_at": Local.from_local_datetime(&local).earliest().unwrap().to_rfc3339() })
    }

    #[test]
    fn runs_only_when_latest_due_time_was_missed() {
        assert!(already_ran(
            at(9, 10),
            day(21, 10, 0),
            Some(&finished(day(21, 9, 30)))
        ));
        assert!(!already_ran(
            at(9, 10),
            day(21, 10, 0),
            Some(&finished(day(21, 9, 0)))
        )); // 오늘 예정 시각 전
        assert!(!already_ran(
            at(9, 10),
            day(21, 10, 0),
            Some(&finished(day(20, 23, 0)))
        ));
        assert!(already_ran(
            at(9, 10),
            day(21, 8, 0),
            Some(&finished(day(20, 12, 0)))
        )); // 오늘 시각 전이면 어제 예정분
        assert!(!already_ran(
            at(9, 10),
            day(21, 8, 0),
            Some(&finished(day(20, 9, 0)))
        ));
    }

    #[test]
    fn future_or_broken_record_does_not_block_runs() {
        assert!(!already_ran(
            at(9, 10),
            day(21, 10, 0),
            Some(&finished(day(21, 11, 0)))
        ));
        for status in [
            json!({}),
            json!({"finished_at": "어제"}),
            json!({"finished_at": 3}),
            json!([1]),
        ] {
            assert!(
                !already_ran(at(9, 10), day(21, 10, 0), Some(&status)),
                "{status}"
            );
        }
        assert!(!already_ran(at(9, 10), day(21, 10, 0), None));
    }

    #[test]
    fn other_timezone_record_is_read_as_local() {
        let local = Local
            .from_local_datetime(&day(21, 9, 30))
            .earliest()
            .unwrap();
        let utc = json!({ "finished_at": local.with_timezone(&Utc).to_rfc3339() });
        assert!(utc["finished_at"].as_str().unwrap().ends_with("+00:00"));
        assert!(already_ran(at(9, 10), day(21, 10, 0), Some(&utc)));
    }

    #[test]
    fn network_wait_stops_when_reachable_or_after_max() {
        let calls = Cell::new(0);
        wait_until(
            || {
                calls.set(calls.get() + 1);
                calls.get() == 3
            },
            Duration::from_secs(5),
            Duration::from_millis(1),
        );
        assert_eq!(calls.get(), 3);
        let started = Instant::now();
        wait_until(
            || false,
            Duration::from_millis(50),
            Duration::from_millis(5),
        );
        assert!(
            started.elapsed() >= Duration::from_millis(50)
                && started.elapsed() < Duration::from_secs(2)
        );
    }

    struct Profile {
        _root: tempfile::TempDir,
        paths: Paths,
        launch: Launch,
    }

    /// 받은 인수를 argv.txt에 남기고, 현재 시각으로 상태를 쓰고 exit_code로 끝나는 run_batch 대역
    fn profile(schedule_time: &str, exit_code: i32) -> Profile {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
        fs::create_dir_all(paths.state()).unwrap();
        save_settings(
            &paths,
            &Settings {
                schedule_time: schedule_time.into(),
                config_complete: true,
            },
        )
        .unwrap();
        let script = root.path().join("run_batch.py");
        fs::write(
            &script,
            format!(
                "import datetime, json, pathlib, sys\nstate = pathlib.Path({state:?})\n(state / 'argv.txt').write_text(' '.join(sys.argv[1:]))\n(state / 'status.json').write_text(json.dumps({{'finished_at': datetime.datetime.now().astimezone().isoformat(timespec='seconds'), 'result': 'x', 'message': '동기화 결과 문구'}}))\nsys.exit({exit_code})\n",
                state = paths.state().display().to_string()
            ),
        )
        .unwrap();
        let python = crate::test_support::python().get_program().into();
        Profile {
            _root: root,
            paths,
            launch: Launch { python, script },
        }
    }

    fn ran(p: &Profile) -> Option<String> {
        fs::read_to_string(p.paths.state().join("argv.txt")).ok()
    }

    fn minute_ago() -> String {
        (Local::now() - chrono::Duration::minutes(1))
            .format("%H:%M")
            .to_string()
    }

    fn write_status(path: &Path, status: Value) {
        fs::write(path, status.to_string()).unwrap();
    }

    /// Windows는 작업 스케줄러가 놓친 실행을 보충하므로 그날 실행 여부·네트워크를 보지 않고 바로 실행한다
    #[cfg(windows)]
    #[test]
    fn windows_scheduled_run_starts_at_once_and_never_prompts() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 3);
        write_status(
            &p.paths.status(),
            json!({"finished_at": Local::now().to_rfc3339(), "result": "success"}),
        );
        let code = sync_with(
            &p.paths,
            &p.launch,
            None,
            true,
            &mut || panic!("Windows 예약은 네트워크를 기다리지 않는다"),
            &mut |_| panic!("예약 실행은 알리지 않는다"),
        );
        assert_eq!(code, 3);
        assert_eq!(ran(&p).unwrap(), "--await-start sync --no-prompt");
    }

    #[cfg(not(windows))]
    #[test]
    fn scheduled_run_waits_for_network_and_never_prompts() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 3);
        let waited = Cell::new(false);
        let code = sync_with(
            &p.paths,
            &p.launch,
            None,
            true,
            &mut || waited.set(true),
            &mut |_| panic!("예약 실행은 알리지 않는다"),
        );
        assert_eq!(code, 3);
        assert!(waited.get());
        assert_eq!(ran(&p).unwrap(), "--await-start sync --no-prompt");
    }

    #[cfg(not(windows))]
    #[test]
    fn scheduled_run_does_nothing_when_already_ran() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 0);
        write_status(
            &p.paths.status(),
            json!({"finished_at": Local::now().to_rfc3339(), "result": "failed"}),
        );
        let code = sync_with(
            &p.paths,
            &p.launch,
            None,
            true,
            &mut || panic!("기다리지 않는다"),
            &mut |_| {},
        );
        assert_eq!(code, 0);
        assert_eq!(ran(&p), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn manual_sync_during_network_wait_replaces_the_scheduled_run_unless_it_had_no_network() {
        let _serial = crate::test_support::serial();
        for (status, runs) in [
            (json!({"result": "success"}), false),
            (json!({"result": "reauth", "kind": "reauth"}), false),
            (json!({"result": "failed", "kind": "rate_limit"}), false),
            (json!({"result": "failed", "kind": "network"}), true),
        ] {
            let p = profile(&minute_ago(), 0);
            let mut manual = status.clone();
            manual["finished_at"] = json!(Local::now().to_rfc3339());
            let code = sync_with(
                &p.paths,
                &p.launch,
                None,
                true,
                &mut || write_status(&p.paths.status(), manual.clone()),
                &mut |_| {},
            );
            assert_eq!(code, 0);
            assert_eq!(ran(&p).is_some(), runs, "{status}");
        }
    }

    /// 로그인 직후 네트워크를 기다리다 로그아웃 신호를 받으면 더 기다리지 않고 Python도 시작하지 않는다
    #[cfg(not(windows))]
    #[test]
    fn stop_signal_during_network_wait_ends_wait_and_skips_run() {
        use std::sync::atomic::Ordering::SeqCst;
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 0);
        let started = Instant::now();
        let code = sync_with(
            &p.paths,
            &p.launch,
            None,
            true,
            &mut || {
                // 연결 확인이 실패하는 순간 신호가 오면 다음 간격(실제로는 5초)을 채우지 않는다
                wait_until(
                    || {
                        STOP.store(true, SeqCst);
                        false
                    },
                    Duration::from_secs(30),
                    Duration::from_secs(5),
                );
            },
            &mut |_| panic!("예약 실행은 알리지 않는다"),
        );
        STOP.store(false, SeqCst);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(code, 1);
        assert_eq!(ran(&p), None);
    }

    #[test]
    fn manual_sync_prints_result_and_returns_code() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 4);
        write_status(
            &p.paths.status(),
            json!({"finished_at": Local::now().to_rfc3339(), "result": "success"}),
        ); // 수동은 그날 실행 여부를 보지 않는다
        let mut shown = Vec::new();
        let code = sync_with(
            &p.paths,
            &p.launch,
            None,
            false,
            &mut || panic!("수동은 네트워크를 기다리지 않는다"),
            &mut |m| shown.push(m.to_string()),
        );
        assert_eq!(code, 4);
        assert_eq!(ran(&p).unwrap(), "--await-start sync --no-prompt");
        assert_eq!(shown, ["동기화 결과 문구"]);
    }

    /// 창을 닫자마자 PC를 끄면 실행 파일만 새것이 된다. 창을 다시 열지 않아도 동기화가 런타임을 맞춘 뒤 새 코드로 돈다
    #[test]
    fn sync_finishes_interrupted_install_before_running() {
        let _serial = crate::test_support::serial();
        let mut p = profile(&minute_ago(), 3);
        let installed = p.paths.run_batch();
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::copy(&p.launch.script, &installed).unwrap(); // 예전 코드는 3으로 끝난다
        p.launch.script = installed;
        let (bytes, sha) = install::tests::archive(); // 새 코드는 0으로 끝난다
        let code = sync_with(
            &p.paths,
            &p.launch,
            Some((&bytes, &sha)),
            true,
            &mut || {},
            &mut |_| panic!("예약 실행은 알리지 않는다"),
        );
        assert_eq!(code, 0);
        assert_eq!(ran(&p), None);
        assert!(install::is_current(&p.paths.runtime(), &sha));
    }

    #[test]
    fn sync_reports_runtime_it_cannot_update_instead_of_running_old_code() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 0);
        let mut shown = Vec::new();
        let code = sync_with(
            &p.paths,
            &p.launch,
            Some((b"broken", "another-sha")),
            false,
            &mut || {},
            &mut |m| shown.push(m.to_string()),
        );
        assert_eq!(code, 1);
        assert_eq!(ran(&p), None);
        assert_eq!(
            shown,
            [
                "시작하지 못했습니다: Python 번들 무결성 확인에 실패했습니다. 프로그램을 다시 내려받으세요."
            ]
        );
    }

    /// 다른 스레드가 작업 잠금을 잡고 있다가 `then`을 하고 놓는다. 잡은 뒤에 돌아온다
    fn hold_work(
        paths: &Paths,
        then: impl FnOnce(&Paths) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let paths = paths.clone();
        let (locked, wait) = mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _held = AppLock::try_acquire(&paths, LockName::Work)
                .unwrap()
                .unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            then(&paths);
        });
        wait.recv().unwrap();
        holder
    }

    /// 그냥 끝나면 Windows 작업은 다음 날까지 다시 돌지 않아 그날 동기화가 빠진다
    #[test]
    fn scheduled_run_waits_for_update_install_to_finish() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 3);
        let install = hold_work(&p.paths, |_| {});
        let code = sync_with(&p.paths, &p.launch, None, true, &mut || {}, &mut |_| {
            panic!("예약 실행은 알리지 않는다")
        });
        install.join().unwrap();
        assert_eq!(code, 3);
        assert_eq!(ran(&p).unwrap(), "--await-start sync --no-prompt");
    }

    #[test]
    fn manual_sync_that_scheduled_run_waited_for_replaces_it() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 3);
        let manual = hold_work(&p.paths, |paths| {
            write_status(
                &paths.status(),
                json!({"finished_at": Local::now().to_rfc3339(), "result": "success"}),
            )
        });
        let code = sync_with(&p.paths, &p.launch, None, true, &mut || {}, &mut |_| {});
        manual.join().unwrap();
        assert_eq!(code, 0);
        assert_eq!(ran(&p), None);
    }

    #[test]
    fn busy_lock_skips_and_tells_manual_user() {
        let _serial = crate::test_support::serial();
        let p = profile(&minute_ago(), 0);
        let _held =
            crate::app_lock::AppLock::try_acquire(&p.paths, crate::app_lock::LockName::Work)
                .unwrap()
                .unwrap();
        let mut shown = Vec::new();
        assert_eq!(
            sync_with(&p.paths, &p.launch, None, false, &mut || {}, &mut |m| shown
                .push(m.to_string())),
            1
        );
        assert_eq!(
            shown,
            ["다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 실행하세요."]
        );
        assert_eq!(ran(&p), None);
    }

    /// 터미널의 Ctrl+C도 로그아웃처럼 취소 경로로 보낸다: 앱만 죽으면 다른 프로세스 그룹의 Python이 잠금을 잡고 남는다
    #[cfg(unix)]
    #[test]
    fn terminal_interrupt_cancels_like_logout() {
        use std::sync::atomic::Ordering::SeqCst;
        let _serial = crate::test_support::serial(); // STOP을 쓰는 sync_with 테스트와 겹치지 않게
        stop_on_signals();
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            STOP.store(false, SeqCst);
            unsafe { libc::raise(signal) };
            assert!(STOP.load(SeqCst), "신호 {signal}");
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
        STOP.store(false, SeqCst);
    }

    #[test]
    fn next_run_is_tomorrow_once_today_has_passed() {
        assert_eq!(
            crate::schedule::next_run(at(9, 10), day(21, 8, 0)),
            day(21, 9, 10)
        );
        assert_eq!(
            crate::schedule::next_run(at(9, 10), day(21, 9, 10)),
            day(22, 9, 10)
        );
    }
}
