//! 인수가 없으면 설정 창, `--sync [--scheduled]`이면 창 없이 동기화한다.
use std::process::ExitCode;

use garmin_box::{headless, paths};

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
    if let Some(problem) = paths::preflight(&paths) {
        return fail(scheduled, &problem);
    }
    if args.iter().any(|arg| arg == "--sync") {
        return ExitCode::from(headless::sync_command(&paths, scheduled).clamp(0, 255) as u8);
    }
    // 설정 창은 화면 작업에서 붙인다
    ExitCode::SUCCESS
}

/// 예약 실행은 알릴 곳이 없다: 실패 코드만 남긴다
fn fail(scheduled: bool, problem: &str) -> ExitCode {
    if !scheduled {
        eprintln!("{problem}");
    }
    ExitCode::FAILURE
}
