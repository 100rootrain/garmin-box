//! run_batch.py 실행. 이전 C# PythonRunner·setup_mac.run과 같은 규칙이다.
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::app_lock::InheritedLock;
use crate::config_files::{record_unreported_failure, write_failure_status};
use crate::paths::Paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Check,
    Setup,
    Sync,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Check => "check",
            Mode::Setup => "setup",
            Mode::Sync => "sync",
        }
    }

    pub fn timeout(self) -> Duration {
        Duration::from_secs(match self {
            Mode::Check => 10 * 60,
            Mode::Setup => 6 * 60 * 60,
            Mode::Sync => 55 * 60,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Progress(String),
    Text(String),
    Warning(String),
    MfaRequired,
    CheckResult(Value),
    Done(Value),
    Failed { kind: String, message: String },
}

/// run_batch.py의 JSON 한 줄. 프로토콜에 없는 줄(라이브러리 출력 등)은 그대로 보여 줄 텍스트다.
pub fn parse_event(line: &str) -> Event {
    let value: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    match value["event"].as_str() {
        Some("progress") => Event::Progress(text("message")),
        Some("warning") => Event::Warning(text("message")),
        Some("mfa_required") => Event::MfaRequired,
        Some("failed") => Event::Failed {
            kind: text("kind"),
            message: text("message"),
        },
        Some("check_result") => Event::CheckResult(value),
        Some("done") => Event::Done(value),
        _ => Event::Text(line.to_string()),
    }
}

/// 실행할 인터프리터와 스크립트. 실제 앱은 상태 폴더에 푼 런타임을 쓰고, 테스트는 가짜 스크립트를 쓴다.
#[derive(Clone, Debug)]
pub struct Launch {
    pub python: PathBuf,
    pub script: PathBuf,
}

impl Launch {
    pub fn installed(paths: &Paths) -> Launch {
        Launch {
            python: paths.python(),
            script: paths.run_batch(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub mode: Mode,
    /// 자식에게만 넘기는 비밀값 (명령줄 인수에 넣지 않는다)
    pub env: Vec<(String, String)>,
    pub prompt: bool,
    pub skip_garmin: bool,
    pub timeout: Duration,
}

impl RunOptions {
    pub fn new(mode: Mode) -> RunOptions {
        RunOptions {
            mode,
            env: Vec::new(),
            prompt: true,
            skip_garmin: false,
            timeout: mode.timeout(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub cancelled: bool,
}

const OWN_KEYS: [&str; 7] = [
    "SUPA_DSN",
    "GITHUB_TOKEN",
    "GIST_ID",
    "GIST_FILENAME",
    "GARMIN_EMAIL",
    "GARMIN_PASSWORD",
    "GARMINTOKENS",
];

/// 셸에 export된 GITHUB_TOKEN 등이 저장한 값을 덮어쓰지 않게 지우고, 넘긴 값만 더한다.
fn secret_env(command: &mut Command, entered: &[(String, String)]) {
    for key in OWN_KEYS {
        command.env_remove(key);
    }
    command.envs(entered.iter().map(|(key, value)| (key, value)));
}

/// 작업 잠금을 잡은 상태에서 run_batch.py를 실행한다. 시간 초과·취소면 프로세스 묶음(GarminDB CLI 같은 손자 포함)을
/// 끝내고, 모두 끝난 것을 확인한 뒤 돌아온다: 호출자가 잠금을 풀었을 때 남은 프로세스가 없게.
pub fn run_batch(
    launch: &Launch,
    lock: InheritedLock,
    options: &RunOptions,
    on_event: &mut dyn FnMut(Event),
    mfa_codes: &Receiver<String>,
    cancel: &AtomicBool,
) -> io::Result<RunResult> {
    let mut command = Command::new(&launch.python);
    command
        .args(["-I", "-X", "utf8"])
        .arg(&launch.script)
        .args(["--await-start", options.mode.as_str()]);
    if !options.prompt {
        command.arg("--no-prompt");
    }
    if options.skip_garmin {
        command.arg("--skip-garmin");
    }
    secret_env(&mut command, &options.env);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    tree::prepare(&mut command, lock);
    let mut child = command.spawn()?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    // 시작 신호 전에는 Python이 아무것도 하지 않는다. Windows는 Job에 넣은 뒤에 보내고, 넣지 못하면 끝낸다
    let tree = match tree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    if let Err(error) = stdin.write_all(b"START\n") {
        tree.kill(&mut child);
        let _ = child.wait();
        return Err(error);
    }
    let lines = read_lines(child.stdout.take().expect("stdout piped"));
    let deadline = Instant::now() + options.timeout;
    let mut stopped: Option<bool> = None; // Some(취소했는가)
    let mut check = |child: &mut Child, stopped: &mut Option<bool>| {
        if stopped.is_none() && (cancel.load(Ordering::SeqCst) || Instant::now() >= deadline) {
            *stopped = Some(cancel.load(Ordering::SeqCst));
            tree.kill(child);
        }
    };
    loop {
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                let event = parse_event(&line);
                if event == Event::MfaRequired {
                    while mfa_codes.try_recv().is_ok() {} // 이전 요청에 늦게 온 코드는 버린다
                    on_event(event);
                    let code = wait_for_code(&mut child, mfa_codes, &mut stopped, &mut check);
                    answer(&mut stdin, &code);
                } else {
                    on_event(event);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break, // EOF: stdout을 가진 프로세스가 모두 끝났다
        }
        check(&mut child, &mut stopped); // 출력이 계속 와도 기한을 확인한다
    }
    drop(stdin);
    // 출력만 먼저 닫고 계속 도는 경우에도 기한·취소를 확인한다
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        check(&mut child, &mut stopped);
        std::thread::sleep(Duration::from_millis(100));
    };
    if let Some(cancelled) = stopped {
        tree.wait_empty(&mut child);
        return Ok(RunResult {
            exit_code: -1,
            timed_out: !cancelled,
            cancelled,
        });
    }
    Ok(RunResult {
        exit_code: status.code().unwrap_or(-1),
        timed_out: false,
        cancelled: false,
    })
}

/// 코드가 오거나, 취소·기한이 되거나, 자식이 먼저 끝날 때까지 기다린다. 코드가 없으면 빈 줄을 보낸다.
fn wait_for_code(
    child: &mut Child,
    codes: &Receiver<String>,
    stopped: &mut Option<bool>,
    check: &mut dyn FnMut(&mut Child, &mut Option<bool>),
) -> String {
    loop {
        match codes.recv_timeout(Duration::from_millis(100)) {
            Ok(code) => return code,
            Err(RecvTimeoutError::Disconnected) => return String::new(),
            Err(RecvTimeoutError::Timeout) => {
                check(child, stopped);
                if stopped.is_some() || !matches!(child.try_wait(), Ok(None)) {
                    return String::new();
                }
            }
        }
    }
}

fn answer(stdin: &mut ChildStdin, code: &str) {
    // 자식이 이미 끝났으면 파이프가 닫혀 실패한다. 결과는 종료 코드로 판단한다
    let _ = stdin
        .write_all(format!("{}\n", code.trim()).as_bytes())
        .and_then(|()| stdin.flush());
}

fn read_lines(stdout: impl io::Read + Send + 'static) -> Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            let text = String::from_utf8_lossy(&line);
            if sender
                .send(text.trim_end_matches(['\r', '\n']).to_string())
                .is_err()
            {
                break;
            }
            line.clear();
        }
    });
    receiver
}

/// run_batch에 더해, check가 아니면 결과를 status.json에 남긴다 (C# MainForm.RunLocked 규칙).
/// 끝까지 실행됐으면 Ok(종료 코드 포함), 시간 초과·취소·시작 실패면 화면에 보일 문구를 Err로 돌려준다.
pub fn run_recorded(
    paths: &Paths,
    launch: &Launch,
    lock: InheritedLock,
    options: &RunOptions,
    on_event: &mut dyn FnMut(Event),
    mfa_codes: &Receiver<String>,
    cancel: &AtomicBool,
) -> Result<RunResult, String> {
    let mode = options.mode;
    let record = |message: &str| {
        if mode != Mode::Check {
            let _ = write_failure_status(paths, mode.as_str(), message); // 상태 파일도 못 쓰면 화면의 오류가 전부다
        }
    };
    let before: Option<SystemTime> = std::fs::metadata(paths.status())
        .and_then(|meta| meta.modified())
        .ok();
    match run_batch(launch, lock, options, on_event, mfa_codes, cancel) {
        Ok(result) if result.timed_out || result.cancelled => {
            let why = if result.cancelled {
                "취소했습니다."
            } else {
                "제한 시간 안에 끝나지 않아 중단했습니다."
            };
            record(why);
            Err(why.into())
        }
        Ok(result) => {
            if mode != Mode::Check {
                let _ = record_unreported_failure(paths, mode.as_str(), before, result.exit_code);
            }
            Ok(result)
        }
        Err(error) => {
            let why = format!("시작하지 못했습니다: {error}");
            record(&why);
            Err(why)
        }
    }
}

/// 프로세스 묶음 관리. Mac은 새 프로세스 그룹과 killpg, Windows는 Job.
#[cfg(unix)]
mod tree {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    use crate::app_lock::InheritedLock;

    pub fn prepare(command: &mut Command, lock: InheritedLock) {
        command.process_group(0);
        let fd = lock.fd;
        // 잠금 fd를 물려줘서 이 앱이 강제 종료돼도 남은 작업이 끝날 때까지 새 동기화가 시작되지 않는다
        unsafe {
            command.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags == -1 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    /// 자식이 이끄는 프로세스 그룹
    pub struct Tree;

    pub fn attach(_child: &Child) -> io::Result<Tree> {
        Ok(Tree)
    }

    impl Tree {
        pub fn kill(&self, child: &mut Child) {
            // 이미 끝난 그룹이면 ESRCH, macOS는 EPERM도 낸다: 어느 쪽이든 할 일이 없다
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        }

        /// 그룹에 남은 프로세스(stdout을 닫은 손자)가 없어질 때까지 최대 10초 기다린다.
        pub fn wait_empty(&self, child: &mut Child) {
            let group = child.id() as i32;
            for _ in 0..100 {
                if unsafe { libc::killpg(group, 0) } != 0 {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

#[cfg(windows)]
mod tree {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    use crate::app_lock::InheritedLock;

    pub fn prepare(command: &mut Command, _lock: InheritedLock) {
        // 창 없는 앱(설정 창·예약 실행)이 콘솔 프로그램을 띄우면 검은 창이 뜬다
        command.creation_flags(CREATE_NO_WINDOW.0);
    }

    /// KILL_ON_JOB_CLOSE Job. 핸들은 상속하지 않고 breakaway도 허용하지 않아 자식·손자가 모두 같은 Job에 속한다.
    /// 앱이 강제 종료돼 핸들이 닫히면 OS가 남은 프로세스를 모두 끝낸다.
    pub struct Tree(HANDLE);

    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub fn attach(child: &Child) -> io::Result<Tree> {
        let tree = Tree(unsafe { CreateJobObjectW(None, None) }?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                tree.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            )?;
            AssignProcessToJobObject(tree.0, HANDLE(child.as_raw_handle()))?;
        }
        Ok(tree)
    }

    impl Tree {
        pub fn kill(&self, _child: &mut Child) {
            unsafe {
                let _ = TerminateJobObject(self.0, 1);
            }
        }

        /// Job에 남은 프로세스가 없어질 때까지 최대 10초 기다린다.
        pub fn wait_empty(&self, _child: &mut Child) {
            for _ in 0..100 {
                let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
                let read = unsafe {
                    QueryInformationJobObject(
                        Some(self.0),
                        JobObjectBasicAccountingInformation,
                        (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                        size_of_val(&accounting) as u32,
                        None,
                    )
                };
                if read.is_err() || accounting.ActiveProcesses == 0 {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_lock::{AppLock, LockName};
    use crate::config_files::read_status;
    use serde_json::json;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Instant;

    struct Fixture {
        _root: tempfile::TempDir,
        paths: Paths,
        lock: AppLock,
        launch: Launch,
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
        fs::create_dir_all(paths.state()).unwrap();
        let lock = AppLock::try_acquire(&paths, LockName::Work)
            .unwrap()
            .unwrap();
        let python = crate::test_support::python().get_program().into();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_run_batch.py");
        Fixture {
            _root: root,
            paths,
            lock,
            launch: Launch { python, script },
        }
    }

    fn options(mode: Mode, behavior: &str) -> RunOptions {
        RunOptions {
            env: vec![("FAKE_BEHAVIOR".into(), behavior.into())],
            ..RunOptions::new(mode)
        }
    }

    /// 이벤트를 모으며 실행한다. on_mfa가 Some이면 인증 코드 요청에 그 코드를 보낸다.
    fn run(
        f: &Fixture,
        options: &RunOptions,
        on_mfa: Option<&str>,
        cancel: &AtomicBool,
    ) -> (Result<RunResult, String>, Vec<Event>) {
        let (codes_tx, codes) = mpsc::channel();
        let mut events = Vec::new();
        let result = run_recorded(
            &f.paths,
            &f.launch,
            f.lock.inheritable(),
            options,
            &mut |event| {
                if let (Event::MfaRequired, Some(code)) = (&event, on_mfa) {
                    codes_tx.send(code.to_string()).unwrap();
                }
                if let Event::Progress(message) = &event
                    && message.starts_with("pid=")
                    && options
                        .env
                        .iter()
                        .any(|(k, v)| k == "FAKE_CANCEL" && v == "1")
                {
                    cancel.store(true, Ordering::SeqCst);
                }
                events.push(event);
            },
            &codes,
            cancel,
        );
        (result, events)
    }

    fn grandchild_pid(events: &[Event]) -> u32 {
        events
            .iter()
            .find_map(|event| match event {
                Event::Progress(message) => {
                    message.strip_prefix("pid=").map(|pid| pid.parse().unwrap())
                }
                _ => None,
            })
            .expect("손자 pid 이벤트")
    }

    #[cfg(unix)]
    fn alive(pid: u32) -> bool {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    #[cfg(windows)]
    fn alive(pid: u32) -> bool {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }

    fn gone_within_a_second(pid: u32) -> bool {
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            if !alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn status_message(paths: &Paths) -> (String, String) {
        let status = read_status(paths).expect("status.json");
        (
            status["result"].as_str().unwrap().into(),
            status["message"].as_str().unwrap().into(),
        )
    }

    #[test]
    fn modes_and_timeouts_match_today() {
        assert_eq!(
            [Mode::Check, Mode::Setup, Mode::Sync].map(Mode::as_str),
            ["check", "setup", "sync"]
        );
        assert_eq!(Mode::Check.timeout(), Duration::from_secs(10 * 60));
        assert_eq!(Mode::Setup.timeout(), Duration::from_secs(6 * 60 * 60));
        assert_eq!(Mode::Sync.timeout(), Duration::from_secs(55 * 60));
    }

    #[test]
    fn parse_event_reads_protocol_and_falls_back_to_text() {
        assert_eq!(
            parse_event(r#"{"event":"progress","stage":"x","message":"한글"}"#),
            Event::Progress("한글".into())
        );
        assert_eq!(
            parse_event(r#"{"event":"warning","message":"w"}"#),
            Event::Warning("w".into())
        );
        assert_eq!(
            parse_event(r#"{"event":"mfa_required"}"#),
            Event::MfaRequired
        );
        assert_eq!(
            parse_event(r#"{"event":"failed","kind":"reauth","message":"m"}"#),
            Event::Failed {
                kind: "reauth".into(),
                message: "m".into()
            }
        );
        assert_eq!(
            parse_event(r#"{"event":"done","activities":3}"#),
            Event::Done(json!({"event": "done", "activities": 3}))
        );
        assert!(matches!(
            parse_event(r#"{"event":"check_result","garmin":{}}"#),
            Event::CheckResult(_)
        ));
        for line in [
            "plain",
            "[1]",
            r#"{"no":"event"}"#,
            r#"{"event":"unknown"}"#,
        ] {
            assert_eq!(parse_event(line), Event::Text(line.into()), "{line}");
        }
    }

    #[test]
    fn collects_events_and_passes_mode() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let (result, events) = run(
            &f,
            &options(Mode::Check, "args"),
            None,
            &AtomicBool::new(false),
        );
        assert_eq!(
            result.unwrap(),
            RunResult {
                exit_code: 0,
                timed_out: false,
                cancelled: false
            }
        );
        assert_eq!(events[0], Event::Progress("--await-start check".into()));
        assert_eq!(events[1], Event::Text("plain text line".into()));
        assert_eq!(events[2], Event::Warning("조심".into()));
        assert!(matches!(&events[3], Event::Done(value) if value["activities"] == 3));
        let flags = RunOptions {
            prompt: false,
            skip_garmin: true,
            ..options(Mode::Setup, "args")
        };
        let (_, events) = run(&f, &flags, None, &AtomicBool::new(false));
        assert_eq!(
            events[0],
            Event::Progress("--await-start setup --no-prompt --skip-garmin".into())
        );
    }

    #[test]
    fn shell_secrets_do_not_reach_child() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let script = f.paths.state().join("env.py");
        fs::write(
            &script,
            "import json, os\nprint(json.dumps({'event': 'progress', 'message': ','.join(f'{k}={os.environ.get(k)}' for k in ('GITHUB_TOKEN', 'GARMIN_PASSWORD', 'SUPA_DSN', 'KEEP'))}))\n",
        )
        .unwrap();
        let launch = Launch {
            script,
            ..f.launch.clone()
        };
        let f = Fixture { launch, ..f };
        // 부모 환경을 직접 바꾸면 다른 테스트와 겹치므로, 명령에 지울 변수로 걸렸는지 확인한다
        let options = RunOptions {
            env: vec![("SUPA_DSN".into(), "entered".into())],
            ..RunOptions::new(Mode::Check)
        };
        let mut command = std::process::Command::new("x");
        secret_env(&mut command, &options.env);
        let env: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap(), v.map(|v| v.to_str().unwrap())))
            .collect();
        for key in ["GITHUB_TOKEN", "GARMIN_PASSWORD", "GARMINTOKENS", "GIST_ID"] {
            assert_eq!(env[key], None, "{key}");
        }
        assert_eq!(env["SUPA_DSN"], Some("entered"));
        let (_, events) = run(&f, &options, None, &AtomicBool::new(false));
        assert!(matches!(&events[0], Event::Progress(m) if m.contains("SUPA_DSN=entered")));
    }

    #[test]
    fn mfa_code_reaches_child() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let (result, events) = run(
            &f,
            &options(Mode::Check, "mfa"),
            Some("123456"),
            &AtomicBool::new(false),
        );
        assert_eq!(result.unwrap().exit_code, 0);
        assert_eq!(
            events,
            [Event::MfaRequired, Event::Progress("code=123456".into())]
        );
    }

    #[test]
    fn child_dying_before_mfa_answer_is_a_plain_failure() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let started = Instant::now();
        let (result, _) = run(
            &f,
            &options(Mode::Sync, "die-before-mfa"),
            None,
            &AtomicBool::new(false),
        );
        assert_eq!(
            result.unwrap(),
            RunResult {
                exit_code: 1,
                timed_out: false,
                cancelled: false
            }
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "죽은 자식의 인증 코드를 기다리지 않는다"
        );
        assert_eq!(status_message(&f.paths).0, "failed");
    }

    #[test]
    fn timeout_kills_whole_tree_and_records_failure() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let options = RunOptions {
            timeout: Duration::from_secs(1),
            ..options(Mode::Sync, "grandchild")
        };
        let (result, events) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(
            result.unwrap_err(),
            "제한 시간 안에 끝나지 않아 중단했습니다."
        );
        assert!(gone_within_a_second(grandchild_pid(&events)));
        assert_eq!(
            status_message(&f.paths),
            (
                "failed".into(),
                "제한 시간 안에 끝나지 않아 중단했습니다.".into()
            )
        );
    }

    #[test]
    fn timeout_applies_while_child_keeps_printing() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let options = RunOptions {
            timeout: Duration::from_secs(1),
            ..options(Mode::Sync, "chatty")
        };
        let (result, _) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(
            result.unwrap_err(),
            "제한 시간 안에 끝나지 않아 중단했습니다."
        );
    }

    /// 출력을 먼저 닫고 계속 도는 경우에도 기한·취소를 확인한다: 잠금을 잡은 채 끝없이 기다리지 않게
    #[test]
    fn timeout_applies_after_child_closes_stdout() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let started = Instant::now();
        let options = RunOptions {
            timeout: Duration::from_secs(1),
            ..options(Mode::Sync, "close-stdout")
        };
        let (result, _) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(
            result.unwrap_err(),
            "제한 시간 안에 끝나지 않아 중단했습니다."
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn timeout_interrupts_mfa_wait() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let started = Instant::now();
        let options = RunOptions {
            timeout: Duration::from_secs(1),
            ..options(Mode::Sync, "mfa-wait")
        };
        let (result, events) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(
            result.unwrap_err(),
            "제한 시간 안에 끝나지 않아 중단했습니다."
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(events, [Event::MfaRequired]);
        assert_eq!(
            status_message(&f.paths).1,
            "제한 시간 안에 끝나지 않아 중단했습니다."
        );
    }

    #[test]
    fn cancel_kills_whole_tree_and_records_failure() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let mut options = options(Mode::Setup, "grandchild");
        options.env.push(("FAKE_CANCEL".into(), "1".into()));
        let (result, events) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(result.unwrap_err(), "취소했습니다.");
        assert!(gone_within_a_second(grandchild_pid(&events)));
        assert_eq!(
            status_message(&f.paths),
            ("failed".into(), "취소했습니다.".into())
        );
    }

    #[test]
    fn check_mode_records_nothing() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let options = RunOptions {
            timeout: Duration::from_secs(1),
            ..options(Mode::Check, "mfa-wait")
        };
        assert!(run(&f, &options, None, &AtomicBool::new(false)).0.is_err());
        assert!(!f.paths.status().exists());
    }

    #[test]
    fn unreported_error_exit_is_recorded_but_reported_one_is_kept() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let (result, _) = run(
            &f,
            &options(Mode::Sync, "exit-without-status"),
            None,
            &AtomicBool::new(false),
        );
        assert_eq!(result.unwrap().exit_code, 2);
        assert_eq!(
            status_message(&f.paths).1,
            "결과를 남기지 못하고 종료됐습니다(종료 코드 2). 다시 시도하세요."
        );
        let mut reauth = options(Mode::Sync, "reauth");
        reauth
            .env
            .push(("FAKE_STATUS".into(), f.paths.status().display().to_string()));
        std::thread::sleep(Duration::from_millis(20)); // mtime이 달라지게
        let (result, _) = run(&f, &reauth, None, &AtomicBool::new(false));
        assert_eq!(result.unwrap().exit_code, 4);
        assert_eq!(status_message(&f.paths), ("reauth".into(), "재인증".into()));
    }

    #[test]
    fn start_failure_is_recorded() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let launch = Launch {
            python: f.paths.state().join("no-python"),
            ..f.launch.clone()
        };
        let f = Fixture { launch, ..f };
        let error = run(
            &f,
            &options(Mode::Sync, "args"),
            None,
            &AtomicBool::new(false),
        )
        .0
        .unwrap_err();
        assert!(error.starts_with("시작하지 못했습니다: "), "{error}");
        assert_eq!(status_message(&f.paths).1, error);
    }

    #[cfg(unix)]
    #[test]
    fn child_inherits_work_lock() {
        let _serial = crate::test_support::serial();
        let f = fixture();
        let mut options = options(Mode::Check, "report-lock-fd");
        options
            .env
            .push(("FAKE_LOCK_FD".into(), f.lock.inheritable().fd.to_string()));
        let (_, events) = run(&f, &options, None, &AtomicBool::new(false));
        assert_eq!(events, [Event::Progress("lock-open".into())]);
    }
}
