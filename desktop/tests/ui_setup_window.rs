//! 설정 창 UI 통합 테스트. 실제 창을 띄우고 가짜 run_batch.py(tests/fixtures/ui_run_batch.py)와 가짜 OS 처리로 동작을 본다.
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{NaiveDateTime, NaiveTime};
use garmin_box::app_lock::{AppLock, LockName};
use garmin_box::config_files::{Settings, load_settings, parse_env, read_status, save_settings};
use garmin_box::paths::Paths;
use garmin_box::schedule::{Registration, ScheduleOutcome};
use garmin_box::ui::machine::Machine;
use garmin_box::ui::setup_window::SetupWindow;
use garmin_box::update::{Downloaded, Version};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, TestAppContext, VisualTestContext, Window,
    WindowBounds, WindowOptions, px, size,
};
use serde_json::{Value, json};

/// 자식 프로세스를 띄우는 테스트끼리 겹치면 Mac에서 잠금 파일이 잠깐 자식에게 넘어가 잠금이 바로 풀리지 않는다
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
struct FakeMachine {
    calls: Mutex<Vec<String>>,
    deploy_error: Option<String>,
    /// 예전 설치 전환이 파일 준비 중에 예약을 다시 등록하는 경우
    deploy_registers: bool,
    /// 켜져 있는 예약의 실제 시각
    registered: Mutex<Registration>,
    /// 등록 거절 문구(예전 수동 작업이 켜져 있음 등). 거절하면 예약은 그대로다
    refuse: Option<String>,
    /// 새 버전 확인 결과
    update: Option<Result<Downloaded, String>>,
}

impl FakeMachine {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Machine for FakeMachine {
    fn deploy(&self, _: &Paths) -> Result<(), String> {
        self.calls.lock().unwrap().push("deploy".into());
        if self.deploy_registers {
            *self.registered.lock().unwrap() = Registration::Daily(saved_at()); // 저장된 시각으로 다시 등록한다
        }
        self.deploy_error.clone().map_or(Ok(()), Err)
    }

    fn register(&self, _: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("register {}", at.format("%H:%M")));
        if let Some(message) = &self.refuse {
            return Ok(ScheduleOutcome {
                registered: false,
                message: message.clone(),
                next_run: None,
            });
        }
        *self.registered.lock().unwrap() = Registration::Daily(at);
        let next_run = NaiveDateTime::parse_from_str("2026-12-22 09:10", "%Y-%m-%d %H:%M").unwrap();
        Ok(ScheduleOutcome {
            registered: true,
            message: "매일 자동 실행을 등록했습니다.".into(),
            next_run: Some(next_run),
        })
    }

    fn unregister(&self, _: &Paths) -> Result<(), String> {
        self.calls.lock().unwrap().push("unregister".into());
        *self.registered.lock().unwrap() = Registration::Missing;
        Ok(())
    }

    fn registration(&self, _: &Paths) -> Registration {
        *self.registered.lock().unwrap()
    }

    fn fetch_update(&self, _: &Paths) -> Result<Option<Downloaded>, String> {
        self.update.clone().transpose()
    }

    fn install_update(&self, _: &Paths, update: &Downloaded) {
        let call = format!("install {}", update.version);
        self.calls.lock().unwrap().push(call);
    }
}

struct Env {
    _root: tempfile::TempDir,
    paths: Paths,
    machine: Arc<FakeMachine>,
}

fn real_python() -> PathBuf {
    let program = std::env::var("GARMIN_BOX_TEST_PYTHON").unwrap_or_else(|_| "python3".into());
    let out = std::process::Command::new(program)
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

/// python.exe는 옆의 DLL·Lib을 찾으므로 복사로는 돌지 않는다. venv 실행기와 바로 옆의 pyvenv.cfg로 진짜 Python을 가리킨다
#[cfg(windows)]
fn venv_python(target: &std::path::Path) {
    static VENV: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let venv = VENV.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("garmin-box-ui-venv-{}", std::process::id()));
        let status = std::process::Command::new(real_python())
            .args(["-m", "venv", "--without-pip"])
            .arg(&dir)
            .status()
            .unwrap();
        assert!(status.success(), "venv를 만들지 못했다");
        dir
    });
    fs::copy(venv.join("Scripts").join("python.exe"), target).unwrap();
    fs::copy(venv.join("pyvenv.cfg"), target.with_file_name("pyvenv.cfg")).unwrap();
}

/// 상태 폴더에 가짜 런타임(실제 Python 링크 + 가짜 run_batch.py)을 둔 임시 프로필
fn env_with(plan: Value, machine: FakeMachine) -> Env {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
    fs::create_dir_all(paths.python().parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(real_python(), paths.python()).unwrap();
    #[cfg(windows)]
    venv_python(&paths.python());
    let app = paths.run_batch().parent().unwrap().to_path_buf();
    fs::create_dir_all(&app).unwrap();
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/ui_run_batch.py"
        ),
        paths.run_batch(),
    )
    .unwrap();
    fs::write(app.join("plan.json"), plan.to_string()).unwrap();
    fs::create_dir_all(paths.garmin_example().parent().unwrap()).unwrap();
    fs::write(
        paths.garmin_example(),
        r#"{"credentials":{"user":"","password":""},"data":{}}"#,
    )
    .unwrap();
    Env {
        _root: root,
        paths,
        machine: Arc::new(machine),
    }
}

fn env(plan: Value) -> Env {
    env_with(plan, FakeMachine::default())
}

/// 이미 설정을 마친 사용자: 이메일·비밀번호·연결 문자열·토큰·gist가 저장돼 있다
fn saved(env: &Env) {
    let paths = &env.paths;
    fs::create_dir_all(paths.garmindb_dir()).unwrap();
    fs::write(
        paths.garmin_config(),
        r#"{"credentials":{"user":"me@x.com","password":"pw"}}"#,
    )
    .unwrap();
    fs::write(paths.env_file(), "SUPA_DSN=postgresql://saved\nGITHUB_TOKEN=ghp_saved\nGIST_ID=abcdef1\nGIST_FILENAME=stats.json\n").unwrap();
    save_settings(
        paths,
        &Settings {
            schedule_time: "07:30".into(),
            config_complete: true,
        },
    )
    .unwrap();
}

/// saved()가 저장하는 예약 시각
fn saved_at() -> NaiveTime {
    NaiveTime::from_hms_opt(7, 30, 0).unwrap()
}

fn plan(env: &Env, plan: Value) {
    fs::write(
        env.paths.run_batch().with_file_name("plan.json"),
        plan.to_string(),
    )
    .unwrap();
}

fn calls(env: &Env) -> Vec<Value> {
    fs::read_to_string(env.paths.run_batch().with_file_name("calls.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn open(cx: &mut TestAppContext, env: &Env) -> AnyWindowHandle {
    cx.update(|cx| {
        gpui_kit::init(cx);
        garmin_box::ui::init(cx);
    });
    let paths = env.paths.clone();
    let machine: Arc<dyn Machine> = env.machine.clone();
    let handle = cx.update(|cx| {
        let bounds = Bounds::new(Default::default(), size(px(760.), px(1000.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| SetupWindow::new(paths, machine, window, cx))
        })
        .expect("open test window")
        .0
    });
    wait_idle(cx, handle);
    handle
}

fn ui<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    action: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    let result = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            action(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> String {
    ui(cx, handle, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

fn enabled(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
    ui(cx, handle, |window, _| {
        window.find(id).disabled() != Some(true)
    })
}

/// 칸을 비우고 입력한다
fn fill(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str, text: &str) {
    ui(cx, handle, |window, cx| {
        window.click(id, cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
        window.input(text, cx);
    });
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    ui(cx, handle, |window, cx| window.click(id, cx));
}

/// 실제 Python 하위 프로세스가 끝나 작업 중이 아닐 때까지 (취소 버튼이 꺼질 때까지) 기다린다
fn wait_idle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if !enabled(cx, handle, "cancel") && enabled(cx, handle, "email") {
            return;
        }
        assert!(
            Instant::now() < until,
            "작업이 끝나지 않았다: {}",
            label(cx, handle, "status")
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn check_ok(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    fill(cx, handle, "email", "me@x.com");
    fill(cx, handle, "password", "pw");
    fill(cx, handle, "dsn", "postgresql://entered");
    fill(cx, handle, "token", "ghp_entered");
    fill(cx, handle, "gist", "abcdef1");
    click(cx, handle, "check");
    wait_idle(cx, handle);
}

#[gpui_kit::test]
fn saved_values_fill_form_without_secrets(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    saved(&env);
    let handle = open(cx, &env);
    ui(cx, handle, |window, _| {
        assert_eq!(window.find("email").value(), Some("me@x.com"));
        assert_eq!(window.find("gist").value(), Some("abcdef1"));
        assert_eq!(window.find("gist-file").value(), Some("stats.json"));
        for id in ["password", "dsn", "token"] {
            assert_eq!(
                window.find(id).placeholder(),
                Some("저장됨 (바꿀 때만 입력)"),
                "{id}"
            );
        }
    });
    assert!(label(cx, handle, "recent").contains("최근 동기화 결과: 없음"));
    assert_eq!(env.machine.calls(), ["deploy"]);
}

#[gpui_kit::test]
fn check_shows_each_service_and_enables_setup(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    assert!(!enabled(cx, handle, "setup"));
    check_ok(cx, handle);
    assert_eq!(
        label(cx, handle, "check-result"),
        "✓ Garmin: 연결됨 (Me)\n✓ Supabase: 연결됨\n✓ GitHub: 연결됨"
    );
    assert_eq!(
        label(cx, handle, "gist-target"),
        "me의 공개 gist · 갱신할 파일: garmin-stats"
    );
    assert_eq!(
        label(cx, handle, "status"),
        "연결 확인 완료. 갱신할 gist 파일을 확인한 뒤 설정 시작을 누르세요."
    );
    assert!(enabled(cx, handle, "setup"));
    let call = &calls(&env)[0];
    assert_eq!(call["argv"], json!(["--await-start", "check"]));
    assert_eq!(
        call["env"],
        json!({"GARMIN_EMAIL": "me@x.com", "GARMIN_PASSWORD": "pw", "SUPA_DSN": "postgresql://entered", "GITHUB_TOKEN": "ghp_entered", "GIST_ID": "abcdef1"})
    );

    plan(&env, json!({"check": "github-fails"}));
    fill(cx, handle, "token", "ghp_wrong");
    click(cx, handle, "check");
    wait_idle(cx, handle);
    assert!(label(cx, handle, "check-result").ends_with("✗ GitHub: 토큰 오류"));
    assert_eq!(
        label(cx, handle, "status"),
        "실패한 항목의 입력을 고친 뒤 다시 연결 확인을 누르세요."
    );
    assert!(!enabled(cx, handle, "setup"));
}

/// Garmin 로그인이 실패해도 서비스별 결과를 남긴다: 어느 항목을 고칠지 보여야 한다
#[gpui_kit::test]
fn garmin_failure_keeps_each_service_result(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"check": "garmin-fails"}));
    let handle = open(cx, &env);
    check_ok(cx, handle);
    assert_eq!(
        label(cx, handle, "check-result"),
        "✗ Garmin: 로그인 실패\n✓ Supabase: 연결됨\n✓ GitHub: 연결됨"
    );
    assert_eq!(
        label(cx, handle, "status"),
        "실패한 항목의 입력을 고친 뒤 다시 연결 확인을 누르세요."
    );
    assert!(!enabled(cx, handle, "setup"));
    assert!(!env.paths.check_token().exists());
}

#[gpui_kit::test]
fn new_email_without_password_is_refused(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    click(cx, handle, "check");
    assert_eq!(label(cx, handle, "status"), "Garmin 이메일을 입력하세요.");
    fill(cx, handle, "email", "new@x.com");
    click(cx, handle, "check");
    assert_eq!(
        label(cx, handle, "status"),
        "Garmin 이메일을 새로 입력하거나 바꿀 때는 비밀번호도 입력하세요."
    );
    assert!(calls(&env).is_empty());
}

#[gpui_kit::test]
fn changing_garmin_inputs_discards_check_and_token(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    for id in ["email", "password"] {
        check_ok(cx, handle);
        assert!(env.paths.check_token().exists());
        fill(cx, handle, id, "changed@x.com");
        assert_eq!(
            label(cx, handle, "status"),
            "입력이 바뀌어 연결 확인 결과를 버렸습니다. 다시 연결 확인을 누르세요."
        );
        assert_eq!(label(cx, handle, "check-result"), "");
        assert!(!env.paths.check_token().exists(), "{id}");
        assert!(!enabled(cx, handle, "setup"));
    }
}

#[gpui_kit::test]
fn input_change_during_check_discards_result(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"check": "slow"}));
    let handle = open(cx, &env);
    fill(cx, handle, "email", "me@x.com");
    fill(cx, handle, "password", "pw");
    click(cx, handle, "check");
    fill(cx, handle, "dsn", "postgresql://other");
    wait_idle(cx, handle);
    assert_eq!(
        label(cx, handle, "status"),
        "확인하는 동안 입력이 바뀌어 결과를 버렸습니다. 다시 연결 확인을 누르세요."
    );
    assert!(!enabled(cx, handle, "setup"));
}

#[gpui_kit::test]
fn changing_other_inputs_keeps_verified_login(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    check_ok(cx, handle);
    fill(cx, handle, "dsn", "postgresql://fixed");
    assert!(!enabled(cx, handle, "setup"));
    assert!(env.paths.check_token().exists());
    click(cx, handle, "check");
    wait_idle(cx, handle);
    assert_eq!(
        calls(&env)[1]["argv"],
        json!(["--await-start", "check", "--skip-garmin"])
    );
    assert!(env.paths.check_token().exists());
    assert!(label(cx, handle, "check-result").starts_with("✓ Garmin: 연결됨 (Me)"));
    assert!(enabled(cx, handle, "setup"));
}

#[gpui_kit::test]
fn setup_saves_then_registers_schedule(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    check_ok(cx, handle);
    click(cx, handle, "setup");
    wait_idle(cx, handle);
    assert_eq!(
        label(cx, handle, "status"),
        "설정 완료 · 첫 동기화 12건 · 다음 실행 2026-12-22 09:10 (로그인되어 있을 때만)"
    );
    assert_eq!(env.machine.calls(), ["deploy", "register 09:10"]);
    assert!(load_settings(&env.paths).config_complete);
    let saved = parse_env(&fs::read_to_string(env.paths.env_file()).unwrap());
    assert_eq!(
        (
            saved["SUPA_DSN"].as_str(),
            saved["GIST_ID"].as_str(),
            saved["GIST_FILENAME"].as_str()
        ),
        ("postgresql://entered", "abcdef1", "garmin-stats")
    );
    assert!(env.paths.token().exists() && !env.paths.check_token().exists());
    assert_eq!(calls(&env)[1]["argv"], json!(["--await-start", "setup"]));
    ui(cx, handle, |window, _| {
        assert_eq!(
            window.find("password").placeholder(),
            Some("저장됨 (바꿀 때만 입력)")
        )
    });
    assert!(!enabled(cx, handle, "setup")); // 확인 결과는 저장과 함께 썼다
    assert!(label(cx, handle, "schedule-line").starts_with("자동 실행: 매일 09:10"));
}

#[gpui_kit::test]
fn sync_success_and_reauth_messages(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    saved(&env);
    let handle = open(cx, &env);
    click(cx, handle, "sync");
    wait_idle(cx, handle);
    assert_eq!(label(cx, handle, "status"), "동기화 완료 · 3건");
    assert!(label(cx, handle, "recent").contains("성공 · 3건"));
    assert!(label(cx, handle, "progress").contains("수집 중"));
    assert_eq!(calls(&env)[0]["argv"], json!(["--await-start", "sync"]));
    plan(&env, json!({"sync": "reauth"}));
    click(cx, handle, "sync");
    wait_idle(cx, handle);
    assert_eq!(
        label(cx, handle, "status"),
        "Garmin 재인증 필요: 비밀번호 칸을 비운 채 연결 확인을 눌러 다시 로그인하세요."
    );
    assert!(label(cx, handle, "recent").contains("Garmin 재인증 필요"));
}

#[gpui_kit::test]
fn deploy_failure_disables_everything(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(
        json!({}),
        FakeMachine {
            deploy_error: Some("디스크가 가득 찼습니다".into()),
            ..FakeMachine::default()
        },
    );
    saved(&env);
    *env.machine.registered.lock().unwrap() = Registration::Daily(saved_at());
    let handle = open(cx, &env);
    assert_eq!(
        label(cx, handle, "status"),
        "프로그램 파일을 준비하지 못했습니다: 디스크가 가득 찼습니다"
    );
    for id in ["check", "setup", "sync", "cancel", "register", "unregister"] {
        assert!(!enabled(cx, handle, id), "{id}");
    }
}

#[gpui_kit::test]
fn deploy_is_deferred_while_work_lock_is_held(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let held = AppLock::try_acquire(&env.paths, LockName::Work)
        .unwrap()
        .unwrap(); // 이전 버전의 예약 동기화가 실행 중
    let handle = open(cx, &env);
    assert!(env.machine.calls().is_empty());
    assert_eq!(
        label(cx, handle, "status"),
        "동기화가 진행 중입니다. 끝난 뒤 작업을 시작하면 프로그램 파일을 먼저 준비합니다."
    );
    fill(cx, handle, "email", "me@x.com");
    fill(cx, handle, "password", "pw");
    click(cx, handle, "check");
    assert_eq!(
        label(cx, handle, "status"),
        "다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 시도하세요."
    );
    assert!(calls(&env).is_empty());
    drop(held);
    click(cx, handle, "check");
    wait_idle(cx, handle);
    assert_eq!(env.machine.calls(), ["deploy"]); // 잠금을 잡은 첫 작업이 먼저 준비한다
    assert_eq!(calls(&env).len(), 1);
    click(cx, handle, "check");
    wait_idle(cx, handle);
    assert_eq!(env.machine.calls(), ["deploy"]); // 한 번만
}

/// 파일 준비가 예약을 되살리면 그 창에서도 등록됨으로 보인다(창을 열 때 준비하든, 잠금 때문에 미뤘든)
#[gpui_kit::test]
fn registration_is_reread_after_deploy(cx: &mut TestAppContext) {
    let _serial = serial();
    for deferred in [false, true] {
        let env = env_with(
            json!({}),
            FakeMachine {
                deploy_registers: true,
                ..Default::default()
            },
        );
        saved(&env);
        let held = deferred.then(|| {
            AppLock::try_acquire(&env.paths, LockName::Work)
                .unwrap()
                .unwrap()
        });
        let handle = open(cx, &env);
        if deferred {
            drop(held);
            click(cx, handle, "check");
        }
        wait_idle(cx, handle);
        assert_eq!(env.machine.calls(), ["deploy"], "deferred={deferred}");
        assert_eq!(
            label(cx, handle, "schedule-line"),
            "자동 실행: 매일 07:30",
            "deferred={deferred}"
        );
        assert!(enabled(cx, handle, "unregister"), "deferred={deferred}");
    }
}

/// 마지막으로 연 앱의 버전이 남는다. 전에 업데이트한 앱의 링크를 두면 다음 동기화가 그 앱의 버전으로 되돌린다.
/// 준비를 미뤘거나 못 했으면 그 링크로 이어서 설치해야 하므로 지우지 않는다
#[gpui_kit::test]
fn opened_app_replaces_earlier_update_once_deployed(cx: &mut TestAppContext) {
    let _serial = serial();
    for (deferred, error) in [(false, None), (true, None), (false, Some("디스크"))] {
        let env = env_with(
            json!({}),
            FakeMachine {
                deploy_error: error.map(Into::into),
                ..Default::default()
            },
        );
        saved(&env);
        fs::create_dir_all(env.paths.pending_dir()).unwrap();
        let held = deferred.then(|| {
            AppLock::try_acquire(&env.paths, LockName::Work)
                .unwrap()
                .unwrap()
        });
        let handle = open(cx, &env);
        if deferred {
            assert!(env.paths.pending_dir().exists());
            drop(held);
            click(cx, handle, "check");
        }
        wait_idle(cx, handle);
        let kept = env.paths.pending_dir().exists();
        assert_eq!(kept, error.is_some(), "deferred={deferred}");
    }
}

/// 이전 동기화가 잠금을 잡아 파일 준비를 미룬 동안에는 새 실행 파일이 없다. 그때 등록을 누르면 예약을 건드리지 않고,
/// 잠금이 풀린 뒤 누르면 준비부터 하고 등록한다
#[gpui_kit::test]
fn register_waits_for_deferred_deploy(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    saved(&env);
    let held = AppLock::try_acquire(&env.paths, LockName::Work)
        .unwrap()
        .unwrap();
    let handle = open(cx, &env);
    click(cx, handle, "register");
    assert_eq!(
        label(cx, handle, "status"),
        "다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 시도하세요."
    );
    assert!(env.machine.calls().is_empty());
    drop(held);
    // 파일 준비가 끝나기 전에 시각 칸을 바꿔도 누른 순간의 시각으로 등록한다
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("register", cx);
        window.render_frame(cx);
        window.click("run-at", cx);
        window.press("left", cx);
        window.input("0645", cx);
    })
    .unwrap();
    wait_idle(cx, handle);
    assert_eq!(env.machine.calls(), ["deploy", "register 07:30"]);
    assert_eq!(load_settings(&env.paths).schedule_time, "07:30");
    assert!(
        label(cx, handle, "status").starts_with("매일 자동 실행을 등록했습니다."),
        "{}",
        label(cx, handle, "status")
    );
}

fn registered_machine() -> FakeMachine {
    FakeMachine {
        registered: Mutex::new(Registration::Daily(saved_at())),
        ..Default::default()
    }
}

/// 본 창이 아닌 창(인증 코드 창)
fn mfa_window(cx: &mut TestAppContext, main: AnyWindowHandle) -> Option<AnyWindowHandle> {
    cx.update(|cx| cx.windows())
        .into_iter()
        .find(|window| *window != main)
}

/// 실제 하위 프로세스가 인증 코드를 요구해 창이 뜰 때까지 기다린다
fn wait_mfa(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if let Some(dialog) = mfa_window(cx, main) {
            return dialog;
        }
        assert!(Instant::now() < until, "인증 코드 창이 뜨지 않았다");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 가짜 run_batch.py가 표준 입력으로 받은 인증 코드 줄
fn mfa_answer(env: &Env) -> String {
    fs::read_to_string(env.paths.run_batch().with_file_name("mfa.txt")).unwrap()
}

/// 제목 표시줄의 닫기. 창이 닫혀도 되면 true
fn request_close(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    let closed = VisualTestContext::from_window(handle, cx).simulate_close();
    cx.run_until_parked();
    closed
}

/// 작업이 끝나 창이 모두 닫힐 때까지 기다린다
fn wait_closed(cx: &mut TestAppContext) {
    let until = Instant::now() + Duration::from_secs(20);
    while !cx.update(|cx| cx.windows()).is_empty() {
        assert!(Instant::now() < until, "작업을 끝내고 창을 닫지 않았다");
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn mfa_dialog_sends_code(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"sync": "mfa"}));
    saved(&env);
    let handle = open(cx, &env);
    click(cx, handle, "sync");
    let dialog = wait_mfa(cx, handle);
    assert!(label(cx, handle, "progress").contains("Garmin 인증 코드를 입력하세요."));
    ui(cx, dialog, |window, cx| {
        assert_eq!(window.find("mfa-code").focused(), Some(true));
        window.input(" 123456 ", cx);
        window.click("mfa-ok", cx);
    });
    wait_idle(cx, handle);
    assert_eq!(mfa_answer(&env), "123456\n");
    assert!(mfa_window(cx, handle).is_none());
    assert_eq!(label(cx, handle, "status"), "동기화 완료 · 3건");
}

#[gpui_kit::test]
fn mfa_dialog_cancel_and_escape_send_empty_line(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"sync": "mfa"}));
    saved(&env);
    let handle = open(cx, &env);
    for how in ["mfa-cancel", "escape"] {
        click(cx, handle, "sync");
        let dialog = wait_mfa(cx, handle);
        ui(cx, dialog, |window, cx| {
            window.input("999", cx);
            if how == "escape" {
                window.press("escape", cx);
            } else {
                window.click(how, cx);
            }
        });
        wait_idle(cx, handle);
        assert_eq!(mfa_answer(&env), "\n", "{how}");
        assert!(mfa_window(cx, handle).is_none(), "{how}");
    }
}

#[gpui_kit::test]
fn run_end_closes_open_mfa_dialog(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"sync": "mfa-hang"}));
    saved(&env);
    let handle = open(cx, &env);
    click(cx, handle, "sync");
    wait_mfa(cx, handle);
    // 인증 코드 창이 떠 있어도 본 화면의 취소를 누를 수 있다
    click(cx, handle, "cancel");
    wait_idle(cx, handle);
    assert!(mfa_window(cx, handle).is_none());
    assert_eq!(label(cx, handle, "status"), "취소했습니다.");
    assert_eq!(read_status(&env.paths).unwrap()["message"], "취소했습니다.");
}

#[gpui_kit::test]
fn register_button_saves_time_then_registers(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    saved(&env);
    let handle = open(cx, &env);
    assert!(!enabled(cx, handle, "unregister"));
    ui(cx, handle, |window, cx| {
        window.click("run-at", cx);
        window.press("left", cx);
        window.input("0645", cx);
    });
    click(cx, handle, "register");
    let settings = load_settings(&env.paths);
    assert_eq!(settings.schedule_time, "06:45");
    assert!(settings.config_complete);
    assert_eq!(env.machine.calls(), ["deploy", "register 06:45"]);
    assert_eq!(
        label(cx, handle, "status"),
        "매일 자동 실행을 등록했습니다. 다음 실행 2026-12-22 09:10 (로그인되어 있을 때만)"
    );
    assert_eq!(label(cx, handle, "schedule-line"), "자동 실행: 매일 06:45");
    assert!(enabled(cx, handle, "unregister"));
}

/// 시각 변경 등록이 거절되면 작업은 예전 시각에 돈다: 상태 줄은 저장한 희망 시각이 아니라 실제 예약 시각을 보여 준다
#[gpui_kit::test]
fn refused_time_change_keeps_showing_actual_schedule(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(
        json!({}),
        FakeMachine {
            refuse: Some("예전 수동 예약 작업이 켜져 있어 새 예약을 켜지 않았습니다.".into()),
            ..registered_machine()
        },
    );
    saved(&env);
    let handle = open(cx, &env);
    assert_eq!(label(cx, handle, "schedule-line"), "자동 실행: 매일 07:30");
    ui(cx, handle, |window, cx| {
        window.click("run-at", cx);
        window.press("left", cx);
        window.input("0645", cx);
    });
    click(cx, handle, "register");
    assert_eq!(
        label(cx, handle, "status"),
        "예전 수동 예약 작업이 켜져 있어 새 예약을 켜지 않았습니다."
    );
    assert_eq!(label(cx, handle, "schedule-line"), "자동 실행: 매일 07:30");
    assert!(enabled(cx, handle, "unregister"));
}

#[gpui_kit::test]
fn unregister_only_when_registered(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(json!({}), registered_machine());
    saved(&env);
    let handle = open(cx, &env);
    assert!(enabled(cx, handle, "unregister"));
    click(cx, handle, "unregister");
    assert_eq!(label(cx, handle, "status"), "자동 실행을 해제했습니다.");
    assert!(!enabled(cx, handle, "unregister"));
    assert_eq!(env.machine.calls(), ["deploy", "unregister"]);
}

/// 작업 스케줄러에서 끄거나 매일이 아니게 바꾼 작업: 상태 줄은 매일 실행 예약이 없다고 알리고(주간이면 돌 수 있어 '꺼짐'이라 하지 않음), 해제 버튼으로 앱에서 지울 수 있다
#[gpui_kit::test]
fn not_daily_task_is_shown_and_can_be_unregistered(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(
        json!({}),
        FakeMachine {
            registered: Mutex::new(Registration::NotDaily),
            ..Default::default()
        },
    );
    saved(&env);
    let handle = open(cx, &env);
    assert_eq!(
        label(cx, handle, "schedule-line"),
        "자동 실행: 매일 실행 예약 없음 — 매일 실행하려면 '자동 실행 등록'을 누르세요"
    );
    assert!(enabled(cx, handle, "unregister"));
    click(cx, handle, "unregister");
    assert_eq!(env.machine.calls(), ["deploy", "unregister"]);
    assert_eq!(
        label(cx, handle, "schedule-line"),
        "자동 실행: 등록되어 있지 않음"
    );
}

#[gpui_kit::test]
fn schedule_line_shows_state(cx: &mut TestAppContext) {
    let _serial = serial();
    let fresh = env(json!({}));
    let handle = open(cx, &fresh);
    assert_eq!(
        label(cx, handle, "schedule-line"),
        "자동 실행: 등록되어 있지 않음"
    );
    assert!(!enabled(cx, handle, "register"));
    let done = env_with(json!({}), registered_machine());
    saved(&done);
    let handle = open(cx, &done);
    assert_eq!(label(cx, handle, "schedule-line"), "자동 실행: 매일 07:30");
}

#[gpui_kit::test]
fn closing_while_busy_cancels_then_closes(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({"sync": "mfa-hang"}));
    saved(&env);
    let handle = open(cx, &env);
    click(cx, handle, "sync");
    wait_mfa(cx, handle);
    assert!(!request_close(cx, handle), "작업 중에는 바로 닫지 않는다");
    wait_closed(cx);
    assert_eq!(read_status(&env.paths).unwrap()["message"], "취소했습니다.");
}

#[gpui_kit::test]
fn closing_drops_unsaved_check_token(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    let handle = open(cx, &env);
    check_ok(cx, handle);
    assert!(env.paths.check_token().exists());
    assert!(request_close(cx, handle));
    assert!(!env.paths.check_token().exists());
}

#[gpui_kit::test]
fn preflight_failure_disables_everything(cx: &mut TestAppContext) {
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    fs::write(&state, "").unwrap(); // 폴더 자리에 파일이 있어 쓸 수 없다
    let env = Env {
        paths: Paths::under(&root.path().join("home"), &state),
        _root: root,
        machine: Arc::new(FakeMachine::default()),
    };
    let handle = open(cx, &env);
    assert!(label(cx, handle, "status").starts_with("설치 폴더에 쓸 수 없습니다."));
    for id in ["check", "setup", "sync", "cancel", "register", "unregister"] {
        assert!(!enabled(cx, handle, id), "{id}");
    }
    assert!(env.machine.calls().is_empty());
}

#[test]
fn second_window_is_refused() {
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::under(&root.path().join("home"), &root.path().join("state"));
    let _open = AppLock::try_acquire(&paths, LockName::Window)
        .unwrap()
        .unwrap();
    assert_eq!(
        garmin_box::ui::window_lock(&paths).err().as_deref(),
        Some("garmin-box 설정 창이 이미 열려 있습니다.")
    );
}

/// 설치 폴더에 쓸 수 없어도 창은 열린다(창이 문제를 알린다). Windows 뮤텍스는 폴더와 상관없이 잡고, Mac은 잠금 파일을 못 만들어 잠금 없이 연다
#[test]
fn window_opens_when_folder_is_unwritable() {
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("state");
    fs::write(&blocked, "").unwrap(); // 폴더 자리에 파일
    let paths = Paths::under(&root.path().join("home"), &blocked);
    let held = garmin_box::ui::window_lock(&paths).unwrap();
    assert_eq!(held.is_some(), cfg!(windows));
}

/// 쓰기 검사가 실패해도 다른 창이 열려 있으면 두 번째 창을 열지 않는다(잠금을 검사보다 먼저 잡는다)
#[cfg(windows)]
#[test]
fn second_window_is_refused_even_when_folder_check_fails() {
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("state");
    fs::write(&blocked, "").unwrap();
    let paths = Paths::under(&root.path().join("home"), &blocked);
    let _open = AppLock::try_acquire(&paths, LockName::Window)
        .unwrap()
        .unwrap();
    assert_eq!(
        garmin_box::ui::window_lock(&paths).err().as_deref(),
        Some("garmin-box 설정 창이 이미 열려 있습니다.")
    );
}

fn updating_machine() -> FakeMachine {
    FakeMachine {
        update: Some(Ok(Downloaded {
            version: Version(9, 9, 9),
            file: "받은 파일".into(),
        })),
        ..Default::default()
    }
}

#[gpui_kit::test]
fn downloaded_update_is_announced_and_installed_on_close(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(json!({}), updating_machine());
    let handle = open(cx, &env);
    assert_eq!(
        label(cx, handle, "update"),
        "새 버전(9.9.9)을 받았습니다. 창을 닫으면 설치됩니다."
    );
    assert_eq!(env.machine.calls(), ["deploy"]); // 창이 열려 있는 동안에는 설치하지 않는다
    assert!(request_close(cx, handle));
    assert_eq!(env.machine.calls(), ["deploy", "install 9.9.9"]);
}

/// README는 이 안내가 보이면 창을 닫으라고 한다: 가장 작은 창에서도 스크롤 없이 보인다
#[gpui_kit::test]
fn update_notice_is_never_scrolled_out_of_view(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(json!({}), updating_machine());
    let handle = open(cx, &env);
    cx.simulate_window_resize(handle, size(px(640.), px(560.)));
    ui(cx, handle, |window, _| {
        let update = window.find("update").bounds();
        let progress = window.find("progress").bounds();
        assert!(
            update.bottom() <= progress.top(),
            "안내 {update:?}, 진행 기록 {progress:?}"
        );
    });
}

/// 작업 중에 닫으면 취소하고 끝난 뒤 닫힌다. 설치도 그때 한 번만 시작한다
#[gpui_kit::test]
fn closing_during_work_installs_after_it_ends(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(json!({"sync": "mfa-hang"}), updating_machine());
    saved(&env);
    let handle = open(cx, &env);
    click(cx, handle, "sync");
    wait_mfa(cx, handle);
    assert!(!request_close(cx, handle));
    assert_eq!(env.machine.calls(), ["deploy"]);
    wait_closed(cx);
    assert_eq!(env.machine.calls(), ["deploy", "install 9.9.9"]);
}

#[gpui_kit::test]
fn update_failure_only_reaches_progress(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env_with(
        json!({}),
        FakeMachine {
            update: Some(Err("서명이 맞지 않습니다".into())),
            ..Default::default()
        },
    );
    let handle = open(cx, &env);
    let progress = label(cx, handle, "progress");
    assert!(
        progress.contains("업데이트하지 못했습니다: 서명이 맞지 않습니다"),
        "{progress}"
    );
    ui(cx, handle, |window, _| {
        assert!(window.try_find("status").is_none());
        assert!(window.try_find("update").is_none());
    });
    assert!(request_close(cx, handle));
    assert_eq!(env.machine.calls(), ["deploy"]);
}

/// 설치는 창이 닫힌 뒤에 한다. 그때 실패한 까닭은 다음에 연 창이 알린다
#[gpui_kit::test]
fn failed_install_is_reported_next_time(cx: &mut TestAppContext) {
    let _serial = serial();
    let env = env(json!({}));
    fs::write(env.paths.update_error(), "디스크가 가득 찼습니다").unwrap();
    let handle = open(cx, &env);
    let progress = label(cx, handle, "progress");
    assert!(
        progress.contains("지난번 업데이트를 설치하지 못했습니다: 디스크가 가득 찼습니다"),
        "{progress}"
    );
    assert!(!env.paths.update_error().exists());
}
