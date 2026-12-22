//! 인수가 없으면 설정 창, `--sync [--scheduled]`이면 창 없이 동기화한다. `--install`은 업데이트로 받은 새 버전이 자신을 설치한다.
// 릴리스는 Windows GUI 프로그램: 탐색기·예약 실행에서 검은 콘솔 창이 같이 뜨지 않는다
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::process::ExitCode;

use garmin_box::{headless, paths, ui, update};

fn main() -> ExitCode {
    // GarminDB가 새로 쓰는 토큰·기록·로그도 본인만 읽는다
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scheduled = args.iter().any(|arg| arg == "--scheduled");
    let paths = match paths::Paths::from_env() {
        Ok(paths) => paths,
        Err(problem) => return fail(scheduled, &problem),
    };
    if args.iter().any(|arg| arg == "--sync") {
        if let Some(problem) = paths::preflight(&paths) {
            return fail(scheduled, &problem);
        }
        return ExitCode::from(headless::sync_command(&paths, scheduled).clamp(0, 255) as u8);
    }
    if args.iter().any(|arg| arg == "--install") {
        // 실패는 기록해 두고 다음에 여는 창이 알린다
        return update::install_command(&paths).map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
    }
    // 설치 폴더 문제(preflight)는 창이 상태 줄로 알린다
    match ui::run_app(paths) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => fail(false, &problem),
    }
}

/// 예약 실행은 알릴 곳이 없다: 실패 코드만 남긴다. Windows는 콘솔이 없으므로 메시지 창으로 알린다
fn fail(scheduled: bool, problem: &str) -> ExitCode {
    if !scheduled {
        #[cfg(windows)]
        garmin_box::message_box(problem, true);
        #[cfg(not(windows))]
        eprintln!("{problem}");
    }
    ExitCode::FAILURE
}
