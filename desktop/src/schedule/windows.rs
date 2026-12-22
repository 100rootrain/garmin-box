//! Windows 작업 스케줄러. 정의 XML과 다시 읽은 정의의 검사는 Scheduler.cs와 같다.
//! XML 규칙은 어느 OS에서나 테스트하고, 등록(COM)은 Windows에서만 한다.
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};
use roxmltree::{Document, Node};

use super::{Registration, next_run};

pub const TASK_NAME: &str = "garmin-box";
const NS: &str = "http://schemas.microsoft.com/windows/2004/02/mit/task";

/// 현재 사용자·일반 권한·로그인 상태에서만 실행. 1시간 제한은 멈춘 실행이 다음 실행을 막지 않게 하는 마지막 안전장치다.
pub fn build_xml(exe: &str, at: NaiveTime, user_id: &str, start_day: NaiveDate) -> String {
    let (start, user, exe) = (
        format!("{}T{}:00", start_day.format("%Y-%m-%d"), at.format("%H:%M")),
        escape(user_id),
        escape(exe),
    );
    format!(
        r#"<Task version="1.2" xmlns="{NS}">
  <RegistrationInfo><Description>garmin-box 매일 동기화</Description></RegistrationInfo>
  <Triggers><CalendarTrigger><StartBoundary>{start}</StartBoundary><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--sync --scheduled</Arguments></Exec></Actions>
</Task>
"#
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn child<'a, 'input>(parent: Option<Node<'a, 'input>>, name: &str) -> Option<Node<'a, 'input>> {
    parent?
        .children()
        .find(|node| node.has_tag_name((NS, name)))
}

fn first_text<'a>(document: &'a Document, name: &str) -> Option<&'a str> {
    let node = document
        .descendants()
        .find(|node| node.has_tag_name((NS, name)))?;
    Some(node.text().unwrap_or("").trim())
}

/// 등록 후 다시 읽은 정의 검사. Windows는 기본값과 같은 항목을 생략할 수 있어 없으면 기본값으로 읽는다.
pub fn problems(xml: &str, exe: &str, at: NaiveTime) -> Vec<String> {
    let Ok(document) = Document::parse(xml) else {
        return vec!["XML".into()];
    };
    let task = Some(document.root_element());
    let settings = child(task, "Settings");
    let principal = child(child(task, "Principals"), "Principal");
    let mut problems = Vec::new();
    let mut expect = |parent: Option<Node>, name: &str, fallback: &str, want: &str| {
        let value = child(parent, name).map_or(fallback, |node| node.text().unwrap_or("").trim());
        if !value.eq_ignore_ascii_case(want) {
            problems.push(format!("{name}={value}"));
        }
    };
    expect(settings, "DisallowStartIfOnBatteries", "true", "false");
    expect(settings, "StopIfGoingOnBatteries", "true", "false");
    expect(settings, "StartWhenAvailable", "false", "true");
    expect(settings, "ExecutionTimeLimit", "PT72H", "PT1H");
    expect(
        settings,
        "MultipleInstancesPolicy",
        "IgnoreNew",
        "IgnoreNew",
    );
    expect(settings, "Enabled", "true", "true");
    expect(principal, "LogonType", "", "InteractiveToken");
    expect(principal, "RunLevel", "LeastPrivilege", "LeastPrivilege");
    if !is_ours(xml, exe) {
        problems.push("실행 파일".into());
    }
    if first_text(&document, "Arguments") != Some("--sync --scheduled") {
        problems.push("인수".into());
    }
    let time = format!("T{}", at.format("%H:%M"));
    if !first_text(&document, "StartBoundary").is_some_and(|start| start.contains(&time)) {
        problems.push("실행 시각".into());
    }
    if first_text(&document, "DaysInterval") != Some("1") {
        problems.push("매일 반복".into());
    }
    problems
}

/// 실행 동작마다 (명령, 명령과 인수를 이은 글)
fn execs(xml: &str) -> Vec<(String, String)> {
    let Ok(document) = Document::parse(xml) else {
        return Vec::new();
    };
    document
        .descendants()
        .filter(|node| node.has_tag_name((NS, "Exec")))
        .map(|exec| {
            let command = child(Some(exec), "Command")
                .and_then(|node| node.text())
                .unwrap_or("");
            let all: String = exec.descendants().filter_map(|node| node.text()).collect();
            (command.trim().trim_matches('"').to_string(), all)
        })
        .collect()
}

pub fn is_ours(xml: &str, exe: &str) -> bool {
    execs(xml)
        .iter()
        .any(|(command, _)| expand_env(command).to_lowercase() == exe.to_lowercase())
}

/// 다시 읽은 정의로 본 이 실행 파일 작업의 상태. 켜져 있고 다음 실행이 종료 시각 전인 매일(DaysInterval 1) 트리거의
/// 시작 시각(초까지)이 실제 실행 시각이다: 등록이 거절돼도 작업은 이 시각에 돈다. 그런 트리거가 없거나 작업이 꺼졌으면 NotDaily
pub fn registration_of(xml: &str, exe: &str, enabled: bool, now: DateTime<Local>) -> Registration {
    if !is_ours(xml, exe) {
        return Registration::Missing;
    }
    let Ok(document) = Document::parse(xml) else {
        return Registration::NotDaily;
    };
    fn text<'a>(node: Option<Node<'a, '_>>) -> Option<&'a str> {
        node?.text().map(str::trim)
    }
    let daily = document
        .descendants()
        .filter(|node| node.has_tag_name((NS, "CalendarTrigger")))
        .filter(|trigger| {
            text(child(Some(*trigger), "Enabled")).is_none_or(|on| on.eq_ignore_ascii_case("true"))
                && text(child(
                    child(Some(*trigger), "ScheduleByDay"),
                    "DaysInterval",
                )) == Some("1")
        })
        .find_map(|trigger| {
            let (_, time) = text(child(Some(trigger), "StartBoundary"))?.split_once('T')?;
            let at = NaiveTime::parse_from_str(time.get(..8)?, "%H:%M:%S").ok()?;
            let next = next_run(at, now.naive_local());
            text(child(Some(trigger), "EndBoundary"))
                .is_none_or(|end| !ended(end, next))
                .then_some(at)
        });
    match daily {
        Some(at) if enabled => Registration::Daily(at),
        _ => Registration::NotDaily,
    }
}

/// 트리거 종료 시각(EndBoundary)이 현지 시각 run 이전인지. 오프셋이 없으면 이 PC의 현지 시각이다. 읽지 못하면 아닌 것으로 본다
fn ended(end: &str, run: NaiveDateTime) -> bool {
    match DateTime::parse_from_rfc3339(end) {
        Ok(end) => end.with_timezone(&Local).naive_local() <= run,
        Err(_) => {
            NaiveDateTime::parse_from_str(end, "%Y-%m-%dT%H:%M:%S%.f").is_ok_and(|end| end <= run)
        }
    }
}

/// 예전 README는 작업 이름을 정하지 않았으므로 실행 동작·인수의 런처 파일명으로 찾는다.
pub fn is_legacy_batch(xml: &str) -> bool {
    execs(xml).iter().any(|(_, all)| {
        let all = all.to_lowercase();
        all.contains("run_garmin_batch_hidden.vbs") || all.contains("run_garmin_batch.ps1")
    })
}

/// `%NAME%`를 환경 변수 값으로 바꾼다(C# ExpandEnvironmentVariables와 같이 없는 이름은 그대로 둔다).
fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after
            .find('%')
            .filter(|&end| end > 0)
            .and_then(|end| Some((end, std::env::var(&after[..end]).ok()?)))
        {
            Some((end, value)) => {
                out.push_str(&value);
                rest = &after[end + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

#[cfg(windows)]
pub use registration::{register, registration, unregister};

#[cfg(windows)]
mod registration {
    use ::windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use ::windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use ::windows::Win32::System::TaskScheduler::{
        IRegisteredTask, ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_ENUM_HIDDEN,
        TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
    };
    use ::windows::Win32::System::Variant::VARIANT;
    use ::windows::core::{BSTR, Error};
    use chrono::{Local, NaiveTime};

    use super::{TASK_NAME, build_xml, is_legacy_batch, is_ours, problems, registration_of};
    use crate::paths::Paths;
    use crate::schedule::{Registration, ScheduleOutcome, next_run};

    pub(super) fn root() -> Result<ITaskFolder, Error> {
        unsafe {
            // 화면 스레드는 이미 COM을 초기화했다(S_FALSE·RPC_E_CHANGED_MODE). 어느 쪽이든 그대로 쓴다
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service.Connect(&empty, &empty, &empty, &empty)?;
            service.GetFolder(&BSTR::from("\\"))
        }
    }

    /// 없는 작업(0x80070002)은 None
    pub(super) fn find_task(
        folder: &ITaskFolder,
        name: &str,
    ) -> Result<Option<IRegisteredTask>, Error> {
        match unsafe { folder.GetTask(&BSTR::from(name)) } {
            Ok(task) => Ok(Some(task)),
            Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn xml(task: &IRegisteredTask) -> Result<String, Error> {
        Ok(unsafe { task.Xml() }?.to_string())
    }

    /// 숨김을 포함해 모든 폴더의 예전 런처 작업 (경로, 켜짐). 다른 사용자·시스템 작업처럼 읽을 수 없는 작업·폴더는 건너뛴다.
    fn legacy_tasks(folder: &ITaskFolder, found: &mut Vec<(String, bool)>) {
        unsafe {
            if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
                for index in 1..=tasks.Count().unwrap_or(0) {
                    let Ok(task) = tasks.get_Item(&VARIANT::from(index)) else {
                        continue;
                    };
                    if let (Ok(text), Ok(path), Ok(enabled)) =
                        (xml(&task), task.Path(), task.Enabled())
                        && is_legacy_batch(&text)
                    {
                        found.push((path.to_string(), enabled.as_bool()));
                    }
                }
            }
            if let Ok(folders) = folder.GetFolders(0) {
                for index in 1..=folders.Count().unwrap_or(0) {
                    if let Ok(sub) = folders.get_Item(&VARIANT::from(index)) {
                        legacy_tasks(&sub, found);
                    }
                }
            }
        }
    }

    fn refused(message: String) -> ScheduleOutcome {
        ScheduleOutcome {
            registered: false,
            message,
            next_run: None,
        }
    }

    pub fn register(paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String> {
        let failed = |error: Error| format!("자동 실행을 등록하지 못했습니다: {error}");
        let exe = paths.exe().to_string_lossy().into_owned();
        let root = root().map_err(failed)?;
        let mut legacy = Vec::new();
        legacy_tasks(&root, &mut legacy);
        let enabled: Vec<String> = legacy
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(path, _)| path)
            .collect();
        if !enabled.is_empty() {
            // 자동 삭제·이전하지 않고 안내만 한다
            return Ok(refused(format!(
                "예전 수동 예약 작업이 켜져 있어 새 예약을 켜지 않았습니다. 작업 스케줄러에서 다음 작업을 '사용 안 함'으로 바꾼 뒤 '자동 실행 등록'을 누르세요: {}",
                enabled.join(", ")
            )));
        }
        // 같은 이름의 예전 수동 작업은 위 안내대로 꺼져 있으면 덮어쓴다
        if let Some(existing) = find_task(&root, TASK_NAME).map_err(failed)?
            && let text = xml(&existing).map_err(failed)?
            && !is_ours(&text, &exe)
            && !is_legacy_batch(&text)
        {
            return Ok(refused(format!(
                "같은 이름({TASK_NAME})의 다른 예약 작업이 있어 덮어쓰지 않았습니다."
            )));
        }
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(domain), Ok(name)) => format!("{domain}\\{name}"),
            _ => {
                return Err(
                    "자동 실행을 등록하지 못했습니다: 사용자 이름을 읽지 못했습니다.".into(),
                );
            }
        };
        // 오늘 시각이 지났으면 내일부터: 지난 시작 시각 + StartWhenAvailable이면 등록 직후 놓친 실행으로 돌 수 있다
        let first = next_run(at, Local::now().naive_local());
        unsafe {
            root.RegisterTask(
                &BSTR::from(TASK_NAME),
                &BSTR::from(build_xml(&exe, at, &user, first.date())),
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::from(user.as_str()),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::default(),
            )
        }
        .map_err(failed)?;
        let stored = find_task(&root, TASK_NAME)
            .map_err(failed)?
            .ok_or("자동 실행을 등록하지 못했습니다: 등록한 작업을 찾지 못했습니다.")?;
        let problems = problems(&xml(&stored).map_err(failed)?, &exe, at);
        if !problems.is_empty() {
            return Ok(refused(format!(
                "등록한 예약 작업의 설정이 예상과 다릅니다: {}",
                problems.join(", ")
            )));
        }
        Ok(ScheduleOutcome {
            registered: true,
            message: "매일 자동 실행을 등록했습니다.".into(),
            next_run: Some(first),
        })
    }

    /// 이 실행 파일의 작업만 지운다. 같은 이름의 남의 작업은 건드리지 않는다.
    pub fn unregister(paths: &Paths) -> Result<(), String> {
        let failed = |error: Error| format!("자동 실행을 해제하지 못했습니다: {error}");
        let root = root().map_err(failed)?;
        if let Some(task) = find_task(&root, TASK_NAME).map_err(failed)?
            && is_ours(&xml(&task).map_err(failed)?, &paths.exe().to_string_lossy())
        {
            unsafe { root.DeleteTask(&BSTR::from(TASK_NAME), 0) }.map_err(failed)?;
        }
        Ok(())
    }

    /// 읽지 못한 작업은 이 앱의 것인지 알 수 없으므로 없는 것으로 본다
    pub fn registration(paths: &Paths) -> Registration {
        let Some(task) = root()
            .and_then(|root| find_task(&root, TASK_NAME))
            .ok()
            .flatten()
        else {
            return Registration::Missing;
        };
        let enabled = unsafe { task.Enabled() }.is_ok_and(|on| on.as_bool());
        xml(&task).map_or(Registration::Missing, |text| {
            registration_of(&text, &paths.exe().to_string_lossy(), enabled, Local::now())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\me\AppData\Local\garmin-box\GarminBox.exe";

    fn at() -> NaiveTime {
        NaiveTime::from_hms_opt(9, 10, 0).unwrap()
    }

    fn built() -> String {
        build_xml(
            EXE,
            at(),
            r"PC\me",
            NaiveDate::from_ymd_opt(2026, 10, 29).unwrap(),
        )
    }

    fn task(command: &str, arguments: &str) -> String {
        format!(
            r#"<Task xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task"><Actions><Exec><Command>{command}</Command><Arguments>{arguments}</Arguments></Exec></Actions></Task>"#
        )
    }

    #[test]
    fn built_definition_passes_read_back_check() {
        assert_eq!(problems(&built(), EXE, at()), Vec::<String>::new());
        // 경로의 &는 XML로 이스케이프하고, 다시 읽으면 원래 경로다
        let odd = r"C:\Users\R&D\AppData\Local\garmin-box\GarminBox.exe";
        let xml = build_xml(
            odd,
            at(),
            r"PC\R&D",
            NaiveDate::from_ymd_opt(2026, 10, 29).unwrap(),
        );
        assert_eq!(problems(&xml, odd, at()), Vec::<String>::new());
    }

    #[test]
    fn registration_follows_enabled_daily_trigger() {
        use super::super::Registration::{Daily, Missing, NotDaily};
        use chrono::{Local, TimeZone};
        let now = Local.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap();
        let state = |xml: &str, enabled: bool| registration_of(xml, EXE, enabled, now);
        let six_45 = NaiveTime::from_hms_opt(6, 45, 0).unwrap();
        assert_eq!(state(&built(), true), Daily(at()));
        assert_eq!(
            registration_of(&built(), r"C:\other\GarminBox.exe", true, now),
            Missing
        );
        // 작업 스케줄러에서 작업 전체를 '사용 안 함'
        assert_eq!(state(&built(), false), NotDaily);
        // 작업은 켠 채 트리거만 '사용 안 함'
        let trigger_off = built().replace(
            "<CalendarTrigger>",
            "<CalendarTrigger><Enabled>false</Enabled>",
        );
        assert_eq!(state(&trigger_off, true), NotDaily);
        // 매일이 아닌 트리거(켜져 있으면 그 주기로 돈다)
        let weekly = built().replace(
            "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>",
            "<ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><Monday /></DaysOfWeek></ScheduleByWeek>",
        );
        assert_eq!(state(&weekly, true), NotDaily);
        let every_other_day = built().replace("<DaysInterval>1<", "<DaysInterval>2<");
        assert_eq!(state(&every_other_day, true), NotDaily);
        // '표준 시간대 간 동기화'를 켜면 시각 뒤에 오프셋이 붙는다
        let synced = built().replace("T09:10:00<", "T06:45:00+09:00<");
        assert_eq!(state(&synced, true), Daily(six_45));
        // 다음 실행이 종료 시각(EndBoundary) 전에 없는 트리거로는 시작하지 않는다. 오프셋이 없으면 현지 시각이다
        let ending = |end: &str| {
            built().replace(
                "</StartBoundary>",
                &format!("</StartBoundary><EndBoundary>{end}</EndBoundary>"),
            )
        };
        assert_eq!(state(&ending("2026-12-22T08:59:00"), true), NotDaily);
        assert_eq!(state(&ending("2026-10-30T00:00:00+09:00"), true), NotDaily);
        // 종료 시각은 아직이지만 오늘 09:10 실행이 그 뒤다
        assert_eq!(state(&ending("2026-12-22T09:01:00"), true), NotDaily);
        assert_eq!(state(&ending("2026-12-22T09:11:00"), true), Daily(at()));
        assert_eq!(
            state(&ending("2027-01-01T00:00:00+09:00"), true),
            Daily(at())
        );
        // 시작 시각의 초까지 종료 시각과 비교한다: 09:10:45 실행은 09:10:30 종료 뒤이고, 09:10:20에는 아직 남아 있다
        let with_seconds = |end: &str| ending(end).replace("T09:10:00<", "T09:10:45<");
        assert_eq!(state(&with_seconds("2026-12-22T09:10:30"), true), NotDaily);
        let just_before = Local.with_ymd_and_hms(2026, 12, 22, 9, 10, 20).unwrap();
        assert_eq!(
            registration_of(&with_seconds("2026-12-22T09:10:55"), EXE, true, just_before),
            Daily(NaiveTime::from_hms_opt(9, 10, 45).unwrap())
        );
        // 실행 기회가 남지 않은 트리거 뒤의 유효한 매일 트리거가 실제 실행 시각이다
        let later = ending("2026-12-22T09:01:00").replace(
            "</Triggers>",
            "<CalendarTrigger><StartBoundary>2026-10-29T06:45:00</StartBoundary><ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger></Triggers>",
        );
        assert_eq!(state(&later, true), Daily(six_45));
    }

    #[test]
    fn defaults_windows_may_omit_are_read_as_defaults() {
        let without = |element: &str| built().replace(element, "");
        assert!(
            problems(
                &without("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"),
                EXE,
                at()
            )
            .is_empty()
        );
        assert!(
            problems(
                &without("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"),
                EXE,
                at()
            )
            .contains(&"DisallowStartIfOnBatteries=true".to_string())
        );
    }

    #[test]
    fn unsafe_definitions_are_rejected() {
        for (from, to) in [
            (
                "<ExecutionTimeLimit>PT1H</ExecutionTimeLimit>",
                "<ExecutionTimeLimit>PT72H</ExecutionTimeLimit>",
            ),
            ("<StartWhenAvailable>true</StartWhenAvailable>", ""),
            ("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>", ""),
            (
                "<LogonType>InteractiveToken</LogonType>",
                "<LogonType>Password</LogonType>",
            ),
            (
                "<Arguments>--sync --scheduled</Arguments>",
                "<Arguments>--sync</Arguments>",
            ),
            ("T09:10:00", "T07:30:00"),
        ] {
            assert!(
                !problems(&built().replace(from, to), EXE, at()).is_empty(),
                "{from}"
            );
        }
        assert_eq!(problems("<Task", EXE, at()), ["XML"]);
    }

    #[test]
    fn legacy_batch_tasks_are_found() {
        assert!(is_legacy_batch(&task(
            "wscript.exe",
            r#""C:\x\garmin-box\run_garmin_batch_hidden.vbs""#
        )));
        assert!(is_legacy_batch(&task(
            "powershell",
            r"-ExecutionPolicy Bypass -File C:\x\RUN_GARMIN_BATCH.ps1"
        )));
        assert!(!is_legacy_batch(&task("notepad.exe", "")));
    }

    /// 실제 작업 스케줄러를 읽기만 한다
    #[cfg(windows)]
    #[test]
    fn missing_task_is_none() {
        let name = format!("garmin-box-test-{}", std::process::id());
        assert!(
            registration::find_task(&registration::root().unwrap(), &name)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn only_our_executable_counts_as_ours() {
        assert!(is_ours(
            &task(&EXE.to_uppercase(), "--sync --scheduled"),
            EXE
        ));
        assert!(is_ours(&task(&format!("\"{EXE}\""), ""), EXE));
        assert!(!is_ours(&task(r"C:\other\tool.exe", ""), EXE));
        // 환경 변수는 풀어서 비교한다(cargo가 테스트에 CARGO_PKG_NAME을 준다). 없는 이름은 그대로 남는다
        let expanded = r"C:\garmin-box\GarminBox.exe";
        assert!(is_ours(
            &task(r"C:\%CARGO_PKG_NAME%\GarminBox.exe", ""),
            expanded
        ));
        assert!(!is_ours(
            &task(r"C:\%NO_SUCH_GARMIN_BOX_VAR%\GarminBox.exe", ""),
            expanded
        ));
    }
}
