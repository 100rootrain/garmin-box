//! 화면이 부르는 OS 처리. 테스트는 가짜로 바꿔 실제 설치·예약을 건드리지 않는다.
use chrono::NaiveTime;

use crate::paths::Paths;
use crate::schedule::{Registration, ScheduleOutcome};
use crate::update::{self, Downloaded};

pub trait Machine: Send + Sync + 'static {
    fn deploy(&self, paths: &Paths) -> Result<(), String>;
    fn register(&self, paths: &Paths, at: NaiveTime) -> Result<ScheduleOutcome, String>;
    fn unregister(&self, paths: &Paths) -> Result<(), String>;
    fn registration(&self, paths: &Paths) -> Registration;
    /// 새 버전이 있으면 받아 둔다. 막히는 함수다
    fn fetch_update(&self, paths: &Paths) -> Result<Option<Downloaded>, String>;
    /// 창이 닫힌 뒤 설치되게 한다
    fn install_update(&self, paths: &Paths, update: &Downloaded);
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

    fn registration(&self, paths: &Paths) -> Registration {
        crate::schedule::registration(paths)
    }

    fn fetch_update(&self, paths: &Paths) -> Result<Option<Downloaded>, String> {
        update::check(paths)
    }

    fn install_update(&self, paths: &Paths, update: &Downloaded) {
        update::start_install(paths, update)
    }
}
