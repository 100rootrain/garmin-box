//! 설정 창. 입력 → 연결 확인 → 설정 시작(저장·첫 동기화·자동 실행 등록), 다시 열면 지금 동기화·최근 결과.
//! 규칙과 문구는 C# MainForm과 같다. 작업 잠금은 화면 스레드에서 잡고 화면 스레드에서 푼다(Windows 뮤텍스는 스레드 소유).
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveTime};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::link::Link;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::time_field::{HourCycle, TimeField, TimeFieldState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Axis, Context, Entity, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div,
    px,
};
use serde_json::Value;

use super::buttons::{ButtonState, buttons};
use super::machine::Machine;
use super::mfa_dialog::MfaDialog;
use crate::app_lock::{AppLock, LockName};
use crate::config_files::{
    SaveRequest, Settings, load_settings, parse_env, read_status, save_all, save_settings,
    write_failure_status,
};
use crate::paths::{Paths, preflight};
use crate::runner::{Event, Launch, Mode, RunOptions, RunResult, run_recorded};
use crate::schedule::{Registration, parse_time};
use crate::secret;
use crate::update::{self, Downloaded};

const SAVED_HINT: &str = "저장됨 (바꿀 때만 입력)";
const DEFAULT_GIST_FILE: &str = "garmin-stats";
const REAUTH: &str =
    "Garmin 재인증 필요: 비밀번호 칸을 비운 채 연결 확인을 눌러 다시 로그인하세요.";
const BUSY: &str = "다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 시도하세요.";
#[cfg(windows)]
const SCHEDULE_HELP: &str = "로그인되어 있을 때만 실행합니다. PC가 꺼져 있었다면 로그인 후 실행합니다. Windows 비밀번호는 받지 않습니다.";
#[cfg(not(windows))]
const SCHEDULE_HELP: &str = "로그인되어 있을 때만 실행합니다. Mac이 꺼져 있거나 잠자기였다면 로그인하거나 깨어난 뒤 실행합니다. Mac 비밀번호는 받지 않습니다.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Success,
    Failure,
}

/// 실행 스레드가 화면 스레드로 보내는 소식. 보낸 순서대로 받는다.
enum Message {
    Deployed,
    Prepared,
    Event(Event),
    Finished(Result<RunResult, String>),
}

/// 실행이 끝났을 때 할 일
enum Job {
    /// 시작할 때의 입력 판. 끝났을 때 다르면 결과를 버린다
    Check {
        version: u64,
        garmin_version: u64,
        skipped: bool,
    },
    Setup,
    Sync,
}

struct Running {
    _lock: AppLock,
    cancel: Arc<AtomicBool>,
    codes: mpsc::Sender<String>,
    job: Job,
    prepared: bool,
    check_event: Option<Value>,
    done_event: Option<Value>,
    failed: Option<String>,
}

/// 이 창에서 Garmin 로그인을 통과한 입력. 다른 칸만 고쳐 다시 확인할 때 로그인을 반복하지 않는다(요청 제한).
struct Verified {
    email: String,
    password: String,
    garmin: Value,
}

type Prepare = Box<dyn FnOnce(&Paths) -> Result<(), String> + Send>;

pub struct SetupWindow {
    paths: Paths,
    machine: Arc<dyn Machine>,
    email: Entity<InputState>,
    password: Entity<InputState>,
    dsn: Entity<InputState>,
    token: Entity<InputState>,
    gist: Entity<InputState>,
    gist_file: Entity<InputState>,
    run_at: Entity<TimeFieldState>,
    saved_email: Option<String>,
    /// 마지막으로 모두 통과한 연결 확인 결과. 입력이 바뀌면 버린다
    check: Option<Value>,
    check_lines: Vec<(bool, String)>,
    gist_files: Vec<String>,
    gist_url: Option<String>,
    verified: Option<Verified>,
    input_version: u64,
    garmin_version: u64,
    busy: bool,
    deploy_pending: bool,
    deploy_failed: bool,
    running: Option<Running>,
    /// 떠 있는 인증 코드 창
    mfa: Option<AnyWindowHandle>,
    /// 작업 중에 창 닫기를 눌렀다: 작업이 끝나면 닫는다
    closing: bool,
    status: Option<(Tone, String)>,
    settings: Settings,
    recent: Vec<String>,
    /// 예약 작업의 실제 상태와 시각. 칸의 시각은 저장한 희망 시각이다
    registered: Registration,
    /// 받아 둔 새 버전. 창을 닫을 때 설치한다
    update: Option<Downloaded>,
    progress: Vec<String>,
    progress_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl SetupWindow {
    pub fn new(
        paths: Paths,
        machine: Arc<dyn Machine>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let plain =
            |window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx));
        let secret = |window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).masked(true))
        };
        let (email, password, dsn, token) = (
            plain(window, cx),
            secret(window, cx),
            secret(window, cx),
            secret(window, cx),
        );
        let (gist, gist_file) = (plain(window, cx), plain(window, cx));
        let run_at = cx.new(|cx| TimeFieldState::new(window, cx).hour_cycle(HourCycle::H23));
        let mut subscriptions = Vec::new();
        for (input, garmin) in [
            (&email, true),
            (&password, true),
            (&dsn, false),
            (&token, false),
            (&gist, false),
        ] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this: &mut Self, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.on_input_changed(garmin, cx);
                    }
                },
            ));
        }
        // 갱신할 파일은 연결값이 아니라 확인 결과를 버리지 않는다(목록은 확인 뒤에 채워진다)
        subscriptions.push(cx.subscribe_in(
            &gist_file,
            window,
            |_: &mut Self, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        let registered = machine.registration(&paths);
        let mut this = SetupWindow {
            paths,
            machine,
            email,
            password,
            dsn,
            token,
            gist,
            gist_file,
            run_at,
            saved_email: None,
            check: None,
            check_lines: Vec::new(),
            gist_files: Vec::new(),
            gist_url: None,
            verified: None,
            input_version: 0,
            garmin_version: 0,
            busy: false,
            deploy_pending: false,
            deploy_failed: false,
            running: None,
            mfa: None,
            closing: false,
            status: None,
            settings: Settings::default(),
            recent: Vec::new(),
            registered,
            update: None,
            progress: Vec::new(),
            progress_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        // 제목 표시줄의 닫기: 작업 중이면 취소하고 끝난 뒤 닫는다
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, _| this.close_requested())
                .unwrap_or(true)
        });
        this.load_saved(window, cx);
        this.show_recent();
        match preflight(&this.paths) {
            // 설치 폴더에 쓸 수 없으면 어떤 작업도 못 한다: 알리고 버튼을 모두 끈다
            Some(problem) => {
                this.deploy_failed = true;
                this.show(Tone::Failure, problem);
            }
            None => {
                this.start_deploy(None, window, cx);
                this.fetch_update(cx);
            }
        }
        this
    }

    /// 저장된 설정을 화면에 채운다. 비밀값은 보여 주지 않고, 빈 칸이면 저장된 값을 쓴다.
    fn load_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = load_settings(&self.paths);
        self.run_at.update(cx, |state, cx| {
            state.set_time(parse_time(&settings.schedule_time), window, cx)
        });
        let garmin = match fs::read_to_string(self.paths.garmin_config()) {
            Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or_else(|error| {
                self.show(
                    Tone::Failure,
                    format!("Garmin 설정 파일을 읽지 못했습니다: {error}"),
                );
                Value::Null
            }),
            Err(_) => Value::Null,
        };
        let credentials = &garmin["credentials"];
        self.saved_email = credentials["user"]
            .as_str()
            .filter(|user| !user.is_empty())
            .map(String::from);
        let env = fs::read_to_string(self.paths.env_file())
            .map(|text| parse_env(&text))
            .unwrap_or_default();
        let has = |key: &str| env.get(key).is_some_and(|value| !value.is_empty());
        let email = self.saved_email.clone().unwrap_or_default();
        set_value(&self.email, email, window, cx);
        for (input, saved) in [
            (
                &self.password,
                credentials["password"]
                    .as_str()
                    .is_some_and(|password| !password.is_empty()),
            ),
            (&self.dsn, has("SUPA_DSN")),
            (&self.token, has("GITHUB_TOKEN")),
        ] {
            set_value(input, String::new(), window, cx);
            input.update(cx, |state, cx| {
                state.set_placeholder(if saved { SAVED_HINT } else { "" }, window, cx)
            });
        }
        set_value(
            &self.gist,
            env.get("GIST_ID").cloned().unwrap_or_default(),
            window,
            cx,
        );
        let file = env
            .get("GIST_FILENAME")
            .filter(|file| !file.is_empty())
            .cloned()
            .unwrap_or(DEFAULT_GIST_FILE.into());
        set_value(&self.gist_file, file, window, cx);
    }

    fn show_recent(&mut self) {
        self.settings = load_settings(&self.paths);
        let mut lines = Vec::new();
        if !self.settings.config_complete {
            lines.push(
                "설정이 완료되지 않았습니다. 정보를 입력하고 연결 확인 → 설정 시작을 누르세요."
                    .to_string(),
            );
        }
        match read_status(&self.paths) {
            None => lines.push("최근 동기화 결과: 없음".into()),
            Some(status) => {
                let result = match status["result"].as_str() {
                    Some("success") => "성공",
                    Some("reauth") => "Garmin 재인증 필요",
                    _ => "실패",
                };
                let count = status["activities"]
                    .as_i64()
                    .map(|n| format!(" · {n}건"))
                    .unwrap_or_default();
                let at = status["finished_at"].as_str().unwrap_or_default();
                let at = DateTime::parse_from_rfc3339(at)
                    .map(|time| {
                        time.with_timezone(&Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or(at.to_string());
                let (mode, message) = (text(&status["mode"]), text(&status["message"]));
                lines.push(format!(
                    "최근 동기화 결과({at}, {mode}): {result}{count} — {message}"
                ));
                for warning in status["warnings"].as_array().into_iter().flatten() {
                    lines.push(format!("경고: {}", text(warning)));
                }
                if status["result"] == "reauth" {
                    lines.push(REAUTH.into());
                }
            }
        }
        self.recent = lines;
    }

    /// 시작할 때 프로그램 파일을 준비한다. 동기화 중이면 런타임을 덮어쓰지 않고 다음 작업이 잠금을 잡은 직후로 미룬다.
    /// register_at이 있으면 미뤘던 준비를 등록 버튼이 하는 것이다: 준비가 끝나면 그 시각으로 등록하고, 잠금을 못 잡으면 예약을 건드리지 않는다.
    fn start_deploy(
        &mut self,
        register_at: Option<NaiveTime>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = match AppLock::try_acquire(&self.paths, LockName::Work) {
            Ok(Some(held)) => held,
            Ok(None) if register_at.is_some() => return self.show(Tone::Failure, BUSY),
            Ok(None) => {
                self.deploy_pending = true;
                self.show(Tone::Info, "동기화가 진행 중입니다. 끝난 뒤 작업을 시작하면 프로그램 파일을 먼저 준비합니다.");
                return;
            }
            Err(error) => {
                self.deploy_failed = true;
                self.show(
                    Tone::Failure,
                    format!("프로그램 파일을 준비하지 못했습니다: {error}"),
                );
                return;
            }
        };
        self.busy = true;
        self.append("프로그램 파일을 준비합니다.");
        let (paths, machine) = (self.paths.clone(), self.machine.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { deploy_opened(&*machine, &paths) })
                .await;
            this.update_in(cx, |this, window, cx| {
                drop(held);
                this.busy = false;
                this.registered = this.machine.registration(&this.paths); // 예전 설치 전환이 예약을 다시 등록했을 수 있다
                let deployed = result.is_ok();
                match result {
                    Ok(()) => {
                        this.deploy_pending = false;
                        this.append("프로그램 파일 준비 완료");
                    }
                    Err(error) => {
                        this.deploy_failed = true;
                        this.show(
                            Tone::Failure,
                            format!("프로그램 파일을 준비하지 못했습니다: {error}"),
                        );
                    }
                }
                if this.closing && this.close_requested() {
                    return window.remove_window();
                }
                if let Some(at) = register_at
                    && deployed
                {
                    this.save_and_register(at);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 뒤에서 새 버전을 받아 둔다. 실패해도 하던 일에는 지장이 없으므로 진행 기록에만 남긴다.
    fn fetch_update(&mut self, cx: &mut Context<Self>) {
        if let Some(error) = update::take_error(&self.paths) {
            self.append(format!("지난번 업데이트를 설치하지 못했습니다: {error}"));
        }
        let (paths, machine) = (self.paths.clone(), self.machine.clone());
        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_spawn(async move { machine.fetch_update(&paths) })
                .await;
            this.update(cx, |this, cx| {
                match fetched {
                    Ok(update) => this.update = update,
                    Err(error) => this.append(format!("업데이트하지 못했습니다: {error}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn on_input_changed(&mut self, garmin: bool, cx: &mut Context<Self>) {
        self.input_version += 1;
        if garmin {
            self.garmin_version += 1;
        }
        if self.check.is_some() {
            self.show(
                Tone::Info,
                "입력이 바뀌어 연결 확인 결과를 버렸습니다. 다시 연결 확인을 누르세요.",
            );
        }
        self.discard_check(garmin);
        cx.notify();
    }

    /// 확인 결과를 버린다. drop_login이면 Garmin 로그인 확인과 확인용 토큰도 버린다(이메일·비밀번호가 바뀌었다).
    fn discard_check(&mut self, drop_login: bool) {
        self.check = None;
        self.check_lines.clear();
        self.gist_url = None;
        if drop_login {
            self.verified = None;
            // 지우지 못하면 다음 연결 확인이 먼저 지운다
            let _ = fs::remove_file(self.paths.check_token());
        }
    }

    fn on_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let email = value(&self.email, cx).trim().to_string();
        let password = value(&self.password, cx);
        if email.is_empty() {
            return self.show(Tone::Failure, "Garmin 이메일을 입력하세요.");
        }
        let same_account = self
            .saved_email
            .as_ref()
            .is_some_and(|saved| saved.eq_ignore_ascii_case(&email));
        if !same_account && password.is_empty() {
            return self.show(
                Tone::Failure,
                "Garmin 이메일을 새로 입력하거나 바꿀 때는 비밀번호도 입력하세요.",
            );
        }
        let skipped = self
            .verified
            .as_ref()
            .is_some_and(|verified| verified.email == email && verified.password == password);
        self.discard_check(!skipped);
        // 입력한 값만 자식 환경으로 넘긴다. 빈 칸은 run_batch.py가 저장된 값을 쓴다
        let mut env = vec![("GARMIN_EMAIL".to_string(), email)];
        if !password.is_empty() {
            env.push(("GARMIN_PASSWORD".into(), password));
        }
        for (key, input) in [
            ("SUPA_DSN", &self.dsn),
            ("GITHUB_TOKEN", &self.token),
            ("GIST_ID", &self.gist),
        ] {
            let entered = value(input, cx).trim().to_string();
            if !entered.is_empty() {
                env.push((key.into(), entered));
            }
        }
        self.show(Tone::Info, "연결을 확인하는 중입니다.");
        let job = Job::Check {
            version: self.input_version,
            garmin_version: self.garmin_version,
            skipped,
        };
        let options = RunOptions {
            env,
            skip_garmin: skipped,
            ..RunOptions::new(Mode::Check)
        };
        // 확인 중 받는 토큰도 처음부터 보호한다
        let prepare: Prepare = Box::new(|paths| {
            fs::create_dir_all(paths.garmindb_dir())
                .and_then(|()| secret::protect_tree(&paths.garmindb_dir()))
                .map_err(|error| error.to_string())
        });
        self.run(options, job, prepare, window, cx);
    }

    fn on_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(found) = self.check.clone() else {
            return;
        };
        self.show(
            Tone::Info,
            "설정을 저장하고 첫 동기화를 시작합니다. 기록이 많으면 오래 걸릴 수 있습니다.",
        );
        let entered = |input: &Entity<InputState>| {
            Some(value(input, cx).trim().to_string()).filter(|value| !value.is_empty())
        };
        let file = entered(&self.gist_file).unwrap_or(DEFAULT_GIST_FILE.into());
        let request = SaveRequest {
            email: value(&self.email, cx).trim().into(),
            password: Some(value(&self.password, cx)).filter(|password| !password.is_empty()),
            dsn: entered(&self.dsn),
            token: entered(&self.token),
            gist_id: text(&found["github"]["gist_id"]),
            gist_filename: file,
            schedule_time: self.run_at.read(cx).time().format("%H:%M").to_string(),
            db_path: text(&found["garmin"]["db_path"]).into(),
        };
        let prepare: Prepare = Box::new(move |paths| save_all(paths, &request));
        self.run(
            RunOptions::new(Mode::Setup),
            Job::Setup,
            prepare,
            window,
            cx,
        );
    }

    fn on_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.show(Tone::Info, "동기화하는 중입니다.");
        self.run(
            RunOptions::new(Mode::Sync),
            Job::Sync,
            Box::new(|_| Ok(())),
            window,
            cx,
        );
    }

    /// 잠금을 잡고 run_batch.py를 실행 스레드에서 돌린다. 미룬 배치가 있으면 먼저 한다.
    fn run(
        &mut self,
        options: RunOptions,
        job: Job,
        prepare: Prepare,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let held = match AppLock::try_acquire(&self.paths, LockName::Work) {
            Ok(Some(held)) => held,
            Ok(None) => return self.show(Tone::Failure, BUSY),
            Err(error) => return self.show(Tone::Failure, error.to_string()),
        };
        if held.was_abandoned() {
            self.append("이전 작업이 비정상 종료됐습니다. 설정 상태를 다시 확인하고 진행합니다.");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (codes, code_receiver) = mpsc::channel();
        let (sender, receiver) = mpsc::channel();
        let (paths, machine, deploy, inherited, stop) = (
            self.paths.clone(),
            self.machine.clone(),
            self.deploy_pending,
            held.inheritable(),
            cancel.clone(),
        );
        std::thread::spawn(move || {
            let send = |message| {
                let _ = sender.send(message);
            };
            let prepared = (|| {
                if deploy {
                    deploy_opened(&*machine, &paths)?;
                    send(Message::Deployed);
                }
                prepare(&paths)?;
                send(Message::Prepared);
                Ok::<(), String>(())
            })();
            let result = match prepared {
                // 시작하지 못한 실행도 최근 결과로 남긴다. 안 남기면 이전 성공이 최근 결과로 보인다
                Err(error) => {
                    if options.mode != Mode::Check {
                        let _ = write_failure_status(
                            &paths,
                            options.mode.as_str(),
                            &format!("시작하지 못했습니다: {error}"),
                        );
                    }
                    Err(error)
                }
                Ok(()) => run_recorded(
                    &paths,
                    &Launch::installed(&paths),
                    inherited,
                    &options,
                    &mut |event| send(Message::Event(event)),
                    &code_receiver,
                    &stop,
                ),
            };
            send(Message::Finished(result));
        });
        self.busy = true;
        self.running = Some(Running {
            _lock: held,
            cancel,
            codes,
            job,
            prepared: false,
            check_event: None,
            done_event: None,
            failed: None,
        });
        cx.notify();
        // 실행 스레드는 화면의 비동기 실행기를 건드리지 않고 채널에만 쓴다. 화면이 50ms마다 꺼내 처리한다
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let mut messages = Vec::new();
                let finished = loop {
                    match receiver.try_recv() {
                        Ok(message) => {
                            let last = matches!(message, Message::Finished(_));
                            messages.push(message);
                            if last {
                                break true;
                            }
                        }
                        Err(TryRecvError::Empty) => break false,
                        Err(TryRecvError::Disconnected) => {
                            messages.push(Message::Finished(Err(
                                "실행 스레드가 비정상 종료됐습니다.".into(),
                            )));
                            break true;
                        }
                    }
                };
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        for message in messages {
                            this.on_message(message, window, cx);
                        }
                    })
                    .is_ok();
                if finished || !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_message(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            Message::Deployed => {
                self.deploy_pending = false;
                self.registered = self.machine.registration(&self.paths); // 예전 설치 전환이 예약을 다시 등록했을 수 있다
            }
            Message::Prepared => {
                if let Some(running) = &mut self.running {
                    running.prepared = true;
                }
            }
            Message::Event(event) => self.on_event(event, cx),
            Message::Finished(result) => {
                self.close_mfa(cx);
                // 잠금을 먼저 푼 뒤(Running을 버린다) 결과를 처리한다
                if let Some(Running {
                    job,
                    prepared,
                    check_event,
                    done_event,
                    failed,
                    ..
                }) = self.running.take()
                {
                    self.busy = false;
                    self.finish(
                        job,
                        result,
                        prepared,
                        check_event,
                        done_event,
                        failed,
                        window,
                        cx,
                    );
                }
                if self.closing && self.close_requested() {
                    return window.remove_window();
                }
            }
        }
        cx.notify();
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(running) = &mut self.running else {
            return;
        };
        match event {
            Event::Progress(message) | Event::Text(message) => self.append(message),
            Event::Warning(message) => self.append(format!("경고: {message}")),
            Event::MfaRequired => {
                let answer = running.codes.clone();
                self.append("Garmin 인증 코드를 입력하세요.");
                self.close_mfa(cx);
                self.mfa = MfaDialog::open(answer, cx);
            }
            Event::CheckResult(found) => running.check_event = Some(found),
            Event::Done(done) => running.done_event = Some(done),
            Event::Failed { kind, message } => {
                let message = if kind == "reauth" {
                    REAUTH.to_string()
                } else {
                    message
                };
                running.failed = Some(message.clone());
                self.append(format!("실패: {message}"));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        job: Job,
        result: Result<RunResult, String>,
        prepared: bool,
        check_event: Option<Value>,
        done_event: Option<Value>,
        failed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match job {
            Job::Check {
                version,
                garmin_version,
                skipped,
            } => {
                let result = match result {
                    Ok(result) => result,
                    Err(why) => {
                        self.discard_check(!skipped);
                        return self.show(Tone::Failure, why);
                    }
                };
                if version != self.input_version {
                    self.discard_check(garmin_version != self.garmin_version);
                    return self.show(
                        Tone::Info,
                        "확인하는 동안 입력이 바뀌어 결과를 버렸습니다. 다시 연결 확인을 누르세요.",
                    );
                }
                match check_event {
                    Some(found) => self.show_check(found, skipped, window, cx),
                    None => {
                        self.discard_check(!skipped);
                        let why = failed.unwrap_or(format!(
                            "연결 확인을 마치지 못했습니다(종료 코드 {}).",
                            result.exit_code
                        ));
                        self.show(Tone::Failure, why);
                    }
                }
            }
            Job::Setup => {
                // 저장이 끝났으면 화면을 저장된 값으로 다시 채운다(비밀값은 가림). 저장 전에 실패했으면 입력을 그대로 둔다
                if prepared {
                    self.load_saved(window, cx);
                }
                self.show_recent();
                let result = match result {
                    Ok(result) => result,
                    Err(why) => return self.show(Tone::Failure, why),
                };
                if result.exit_code != 0 {
                    return self.show_run_failure(result.exit_code, failed); // 확인 결과를 남겨 같은 입력으로 다시 시도할 수 있다
                }
                self.discard_check(true);
                let done = done_event.unwrap_or_default();
                if let Some(url) = done["gist_url"].as_str() {
                    self.gist_url = Some(url.into());
                }
                self.register_schedule(done["activities"].as_i64());
            }
            Job::Sync => {
                self.show_recent();
                let result = match result {
                    Ok(result) => result,
                    Err(why) => return self.show(Tone::Failure, why),
                };
                if result.exit_code != 0 {
                    return self.show_run_failure(result.exit_code, failed);
                }
                let count = done_event
                    .and_then(|done| done["activities"].as_i64())
                    .map(|n| format!(" · {n}건"))
                    .unwrap_or_default();
                self.show(Tone::Success, format!("동기화 완료{count}"));
            }
        }
    }

    fn show_check(
        &mut self,
        mut found: Value,
        skipped: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if skipped && let Some(verified) = &self.verified {
            found["garmin"] = verified.garmin.clone(); // 건너뛴 로그인은 앞서 통과한 결과(이름·DB 위치)를 쓴다
        }
        if found["garmin"]["ok"] != true {
            self.discard_check(true); // 실패한 로그인과 확인용 토큰은 버리고, 아래에서 채울 이번 결과는 남긴다
        }
        let mut lines = Vec::new();
        for (key, label) in [
            ("garmin", "Garmin"),
            ("postgres", "Supabase"),
            ("github", "GitHub"),
        ] {
            let item = &found[key];
            if item["ok"] == true {
                let who = if key == "garmin" {
                    item["name"].as_str().map(|name| format!(" ({name})"))
                } else {
                    None
                };
                lines.push((
                    true,
                    format!("✓ {label}: 연결됨{}", who.unwrap_or_default()),
                ));
            } else {
                lines.push((false, format!("✗ {label}: {}", text(&item["message"]))));
            }
        }
        let github = &found["github"];
        if github["ok"] == true {
            let mut files: Vec<String> = github["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(text)
                .collect();
            if !files.iter().any(|file| file == DEFAULT_GIST_FILE) {
                files.push(DEFAULT_GIST_FILE.into());
            }
            self.gist_files = files;
            if value(&self.gist_file, cx).trim().is_empty() {
                set_value(&self.gist_file, DEFAULT_GIST_FILE.into(), window, cx);
            }
            self.gist_url = github["url"].as_str().map(String::from);
        }
        let all_ok = lines.iter().all(|(ok, _)| *ok);
        self.check_lines = lines;
        if found["garmin"]["ok"] == true {
            let (email, password) = (
                value(&self.email, cx).trim().to_string(),
                value(&self.password, cx),
            );
            self.verified = Some(Verified {
                email,
                password,
                garmin: found["garmin"].clone(),
            });
        }
        if all_ok {
            self.check = Some(found);
            self.show(
                Tone::Success,
                "연결 확인 완료. 갱신할 gist 파일을 확인한 뒤 설정 시작을 누르세요.",
            );
        } else {
            self.show(
                Tone::Failure,
                "실패한 항목의 입력을 고친 뒤 다시 연결 확인을 누르세요.",
            );
        }
    }

    fn show_run_failure(&mut self, exit_code: i32, failed: Option<String>) {
        if exit_code == 4 {
            self.show(Tone::Failure, REAUTH);
        } else {
            self.show(
                Tone::Failure,
                failed.unwrap_or(format!(
                    "작업이 실패했습니다(종료 코드 {exit_code}). 다시 시도하세요."
                )),
            );
        }
    }

    /// 첫 동기화 성공 뒤 자동 실행만 등록한다. 실패하면 gist 갱신을 다시 하지 않고 등록만 다시 시도할 수 있다.
    fn register_schedule(&mut self, count: Option<i64>) {
        let at = parse_time(&load_settings(&self.paths).schedule_time);
        let synced = count.map_or("동기화 성공".to_string(), |n| {
            format!("첫 동기화 {n}건")
        });
        match self.register(at) {
            Ok(next) => self.show(
                Tone::Success,
                format!("설정 완료 · {synced} · 다음 실행 {next} (로그인되어 있을 때만)"),
            ),
            Err(why) => self.show(
                Tone::Failure,
                format!("동기화 성공 / 자동 실행 설정 실패: {why}"),
            ),
        }
    }

    /// 칸에 적힌 시각을 저장한 뒤 등록한다. 시각을 바꿀 때도 이것을 누른다.
    fn on_register(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let at = self.run_at.read(cx).time(); // 파일 준비를 기다리는 동안 칸을 바꿔도 누른 순간의 시각으로 등록한다
        if self.deploy_pending {
            return self.start_deploy(Some(at), window, cx); // 새 실행 파일이 아직 없다: 그 경로로 예약하면 돌지 않는다
        }
        self.save_and_register(at);
    }

    fn save_and_register(&mut self, at: NaiveTime) {
        let settings = Settings {
            schedule_time: at.format("%H:%M").to_string(),
            ..load_settings(&self.paths)
        };
        if let Err(error) = save_settings(&self.paths, &settings) {
            return self.show(
                Tone::Failure,
                format!("설정을 저장하지 못했습니다: {error}"),
            );
        }
        match self.register(at) {
            Ok(next) => self.show(
                Tone::Success,
                format!("매일 자동 실행을 등록했습니다. 다음 실행 {next} (로그인되어 있을 때만)"),
            ),
            Err(why) => self.show(Tone::Failure, why),
        }
    }

    fn on_unregister(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        match self.machine.unregister(&self.paths) {
            Ok(()) => self.show(Tone::Success, "자동 실행을 해제했습니다."),
            Err(why) => self.show(Tone::Failure, why),
        }
        self.registered = self.machine.registration(&self.paths);
    }

    /// 등록하고 다음 실행 시각을 글로 돌려준다. 실패하면 까닭.
    fn register(&mut self, at: NaiveTime) -> Result<String, String> {
        let result = match self.machine.register(&self.paths, at) {
            Ok(outcome) if outcome.registered => Ok(outcome
                .next_run
                .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default()),
            Ok(outcome) => Err(outcome.message),
            Err(error) => Err(error),
        };
        self.registered = self.machine.registration(&self.paths);
        self.show_recent();
        result
    }

    /// 창을 닫아도 되면 true(저장하지 않은 확인용 토큰은 버리고, 받아 둔 새 버전의 설치를 시작한다).
    /// 작업 중이면 취소하고, 끝난 뒤 닫는다(C#과 같음).
    pub fn close_requested(&mut self) -> bool {
        if self.busy {
            self.closing = true;
            self.cancel();
            return false;
        }
        let _ = fs::remove_file(self.paths.check_token());
        if let Some(update) = self.update.take() {
            self.machine.install_update(&self.paths, &update);
        }
        true
    }

    fn close_mfa(&mut self, cx: &mut App) {
        if let Some(dialog) = self.mfa.take() {
            // 이미 닫힌 창이면 할 일이 없다
            dialog
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
    }

    fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn append(&mut self, line: impl Into<String>) {
        let line = line.into();
        if !line.is_empty() {
            self.progress
                .push(format!("{} {line}", Local::now().format("%H:%M:%S")));
            self.progress_scroll.scroll_to_bottom();
        }
    }

    fn show(&mut self, tone: Tone, message: impl Into<String>) {
        let message = message.into();
        self.append(message.clone());
        self.status = Some((tone, message));
    }

    fn gist_target(&self, cx: &Context<Self>) -> Option<String> {
        let github = &self.check.as_ref()?["github"];
        let scope = if github["public"] == true {
            "공개"
        } else {
            "비공개"
        };
        let file = value(&self.gist_file, cx).trim().to_string();
        let file = if file.is_empty() {
            DEFAULT_GIST_FILE.to_string()
        } else {
            file
        };
        Some(format!(
            "{}의 {scope} gist · 갱신할 파일: {file}",
            text(&github["login"])
        ))
    }
}

/// 연 앱을 설치한다. 마지막으로 연 앱의 버전이 남아야 하므로, 다음 동기화가 전에 업데이트한 앱을 이어받지 않게 링크를 지운다.
/// `--install`은 지우지 않는다: 그때 닫히는 창이 막 남긴 것일 수 있다. 창은 하나만 열리고, 준비하는 동안에는 업데이트를 시작하지 않는다
fn deploy_opened(machine: &dyn Machine, paths: &Paths) -> Result<(), String> {
    machine.deploy(paths)?;
    let _ = fs::remove_dir_all(paths.pending_dir());
    Ok(())
}

fn value(input: &Entity<InputState>, cx: &gpui_kit::App) -> String {
    input.read(cx).value().to_string()
}

fn set_value(
    input: &Entity<InputState>,
    value: String,
    window: &mut Window,
    cx: &mut Context<SetupWindow>,
) {
    input.update(cx, |state, cx| state.set_value(value, window, cx));
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// 화면 읽기와 테스트가 읽는 글줄: 보이는 글과 같은 이름을 붙인다.
fn line(id: &'static str, text: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .test_support()
        .aria_label(text.clone())
        .text_color(color)
        .child(text)
}

impl Render for SetupWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let enabled = buttons(&ButtonState {
            busy: self.busy,
            running: self.running.is_some(),
            deploy_failed: self.deploy_failed,
            checked: self.check.is_some(),
            config_complete: self.settings.config_complete,
            registered: self.registered != Registration::Missing, // 꺼진 작업도 앱에서 지울 수 있다
        });
        let link = |id: &'static str, label: &'static str, url: &'static str| {
            Link::new(id).href(url).child(label)
        };
        let files = self.gist_files.clone();
        let view = cx.entity().downgrade();
        let gist_file =
            Input::new(&self.gist_file)
                .id("gist-file")
                .when(!files.is_empty(), |input| {
                    input.suffix(
                        Button::new("gist-files")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .dropdown_menu(move |menu, _, _| {
                                files.iter().fold(menu, |menu, file| {
                                    let (view, file) = (view.clone(), file.clone());
                                    menu.item(PopupMenuItem::new(file.clone()).on_click(
                                        move |_, window, cx| {
                                            view.update(cx, |this, cx| {
                                                set_value(&this.gist_file, file.clone(), window, cx)
                                            })
                                            .ok();
                                        },
                                    ))
                                })
                            }),
                    )
                });
        let form = Form::new()
            .label_layout(Axis::Horizontal)
            .child(Field::new().label("Garmin 이메일").child(Input::new(&self.email).id("email")))
            .child(Field::new().label("Garmin 비밀번호").child(Input::new(&self.password).id("password").mask_toggle()))
            .child(
                Field::new()
                    .label("Supabase 연결 문자열")
                    .description_fn(move |_, _| {
                        link("dsn-help", "연결 문자열 찾기 (Supabase 안내)", "https://supabase.com/docs/guides/database/connecting-to-postgres")
                    })
                    .child(Input::new(&self.dsn).id("dsn").mask_toggle()),
            )
            .child(
                Field::new()
                    .label("GitHub 토큰")
                    .description_fn(move |_, _| {
                        h_flex()
                            .gap_3()
                            .child(link("token-help", "gist 권한 토큰 만들기", "https://github.com/settings/tokens/new?scopes=gist&description=garmin-box"))
                            .child(link("new-gist", "새 gist 만들기", "https://gist.github.com/"))
                    })
                    .child(Input::new(&self.token).id("token").mask_toggle()),
            )
            .child(Field::new().label("Gist URL 또는 ID").child(Input::new(&self.gist).id("gist")))
            .child(Field::new().label("갱신할 gist 파일").child(gist_file))
            .child(
                // 글의 최소 너비가 칸 너비를 밀어내지 않게(w_0 + min_w_full) 해서 칸 안에서 줄바꿈한다
                Field::new().label("매일 실행 시각").child(
                    v_flex()
                        .w_0()
                        .min_w_full()
                        .gap_1()
                        .child(h_flex().child(div().id("run-at").test_support().child(TimeField::new(&self.run_at))))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(SCHEDULE_HELP)),
                ),
            );

        let check_text = self
            .check_lines
            .iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let check_result = div()
            .id("check-result")
            .test_support()
            .aria_label(SharedString::from(check_text))
            .children(self.check_lines.iter().map(|(ok, line)| {
                div()
                    .text_color(if *ok { theme.success } else { theme.danger })
                    .child(line.clone())
            }));
        let gist = self.gist_target(cx).map(|target| {
            h_flex()
                .gap_2()
                .child(line("gist-target", target, theme.foreground))
                .children(
                    self.gist_url
                        .clone()
                        .map(|url| Link::new("gist-url").href(url.clone()).child(url)),
                )
        });
        let status = self.status.clone().map(|(tone, message)| {
            let color = match tone {
                Tone::Info => theme.foreground,
                Tone::Success => theme.success,
                Tone::Failure => theme.danger,
            };
            (message, color)
        });
        let schedule = match self.registered {
            Registration::Daily(at) => format!("자동 실행: 매일 {}", at.format("%H:%M")),
            // 주간·격일로 바꾼 작업은 그 주기로 돌 수 있으므로 '꺼짐'이라 하지 않는다
            Registration::NotDaily => {
                "자동 실행: 매일 실행 예약 없음 — 매일 실행하려면 '자동 실행 등록'을 누르세요"
                    .to_string()
            }
            Registration::Missing => "자동 실행: 등록되어 있지 않음".to_string(),
        };
        let update = self.update.as_ref().map(|update| {
            let text = format!(
                "새 버전({})을 받았습니다. 창을 닫으면 설치됩니다.",
                update.version
            );
            line("update", text, theme.foreground)
        });
        let actions = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(Button::new("check").label("연결 확인").disabled(!enabled.check).on_click(cx.listener(|this, _, window, cx| this.on_check(window, cx))))
                    .child(check_result),
            )
            .children(gist)
            .child(
                h_flex()
                    .gap_3()
                    .child(Button::new("setup").primary().label("설정 시작").disabled(!enabled.setup).on_click(cx.listener(|this, _, window, cx| this.on_setup(window, cx))))
                    .child(div().flex_1().min_w_0().text_sm().text_color(theme.muted_foreground).child("설정 파일 저장 → Supabase 테이블 생성 → 운동 기록 업로드 → 선택한 gist 파일 갱신 → 매일 자동 실행 등록")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("sync").label("지금 동기화").disabled(!enabled.sync).on_click(cx.listener(|this, _, window, cx| this.on_sync(window, cx))))
                    .child(Button::new("cancel").label("취소").disabled(!enabled.cancel).on_click(cx.listener(|this, _, _, _| this.cancel()))),
            )
            .children(status.map(|(text, color)| line("status", text, color)))
            .child(line("recent", self.recent.join("\n"), theme.foreground))
            .child(
                h_flex()
                    .gap_2()
                    .child(line("schedule-line", schedule, theme.foreground))
                    .child(Button::new("register").label("자동 실행 등록").disabled(!enabled.register).on_click(cx.listener(|this, _, window, cx| this.on_register(window, cx))))
                    .child(Button::new("unregister").label("자동 실행 해제").disabled(!enabled.unregister).on_click(cx.listener(|this, _, _, cx| this.on_unregister(cx)))),
            );
        let progress = div()
            .id("progress")
            .test_support()
            .aria_label(SharedString::from(self.progress.join("\n")))
            .flex_1()
            .min_h(px(120.))
            .mx_4()
            .mb_4()
            .p_2()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .overflow_y_scroll()
            .track_scroll(&self.progress_scroll)
            .children(self.progress.iter().map(|line| div().child(line.clone())));
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .id("form")
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(v_flex().p_4().gap_4().child(form).child(actions)),
            )
            // 스크롤 영역에 두면 기본 창에서 가려져, 창을 닫으면 설치된다는 것을 알 수 없다
            .children(update.map(|update| div().px_4().py_2().child(update)))
            .child(progress)
    }
}
