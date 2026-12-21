//! 화면이 부르는 OS 처리. 테스트는 가짜로 바꿔 실제 설치·예약을 건드리지 않는다.
use chrono::NaiveTime;

use crate::paths::Paths;
use crate::schedule::ScheduleOutcome;

pub trait Machine: Send + Sync + 'static {
    fn deploy(&self, paths: &Paths) -> Result<(), String>;
    fn register(&self, paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String>;
    fn unregister(&self, paths: &Paths) -> Result<(), String>;
    fn is_registered(&self, paths: &Paths) -> bool;
}

pub struct RealMachine;

impl Machine for RealMachine {
    fn deploy(&self, paths: &Paths) -> Result<(), String> {
        crate::install::deploy(paths)
    }

    fn register(&self, paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String> {
        crate::schedule::register(paths, at)
    }

    fn unregister(&self, paths: &Paths) -> Result<(), String> {
        crate::schedule::unregister(paths)
    }

    fn is_registered(&self, paths: &Paths) -> bool {
        crate::schedule::is_registered(paths)
    }
}
