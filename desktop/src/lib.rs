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
pub mod update;

#[cfg(test)]
pub(crate) mod test_support;

/// Windows 메시지 창. 창 없이 실행된 동기화·실행 전 확인 실패·창 중복을 알린다.
#[cfg(windows)]
pub fn message_box(text: &str, error: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::HSTRING;
    let style = if error { MB_OK | MB_ICONERROR } else { MB_OK };
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("garmin-box"),
            style,
        );
    }
}
