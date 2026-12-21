//! garmin-box 설정 앱. 화면·설치·설정 저장·잠금·예약은 이 크레이트가, 수집은 run_batch.py가 맡는다.
pub mod app_lock;
pub mod config_files;
pub mod headless;
pub mod install;
pub mod paths;
pub mod runner;
pub mod schedule;
pub mod secret;
pub mod ui;

#[cfg(test)]
pub(crate) mod test_support;
