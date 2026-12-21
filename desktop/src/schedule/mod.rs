//! 매일 자동 실행 등록. Windows는 작업 스케줄러, Mac은 LaunchAgent.
use chrono::{NaiveDateTime, NaiveTime};

use crate::paths::Paths;

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
use mac as os;
// XML 규칙은 Mac에서도 테스트한다. 등록은 Windows에서만 쓴다
#[cfg_attr(not(windows), allow(dead_code))]
pub mod windows;
#[cfg(windows)]
use self::windows as os;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleOutcome {
    pub registered: bool,
    pub message: String,
    pub next_run: Option<NaiveDateTime>,
}

pub fn register(paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String> {
    os::register(paths, at)
}

pub fn unregister(paths: &Paths) -> Result<(), String> {
    os::unregister(paths)
}

/// 켜져 있는 이 앱의 예약이 실제로 도는 시각. 없거나 꺼져 있으면 None
pub fn registered_at(paths: &Paths) -> Option<NaiveTime> {
    os::registered_at(paths)
}

/// 오늘 시각이 지났으면 내일
pub(crate) fn next_run(at: NaiveTime, now: NaiveDateTime) -> NaiveDateTime {
    let today = now.date().and_time(at);
    if today > now {
        today
    } else {
        today + chrono::Duration::days(1)
    }
}

/// settings.json의 "HH:MM". 깨졌으면 기본 시각
pub fn parse_time(text: &str) -> NaiveTime {
    NaiveTime::parse_from_str(text, "%H:%M").unwrap_or(NaiveTime::from_hms_opt(9, 10, 0).unwrap())
}
