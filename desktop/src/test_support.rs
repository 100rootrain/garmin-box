use std::process::Command;
use std::sync::{Mutex, MutexGuard};

/// 테스트에서 가짜 스크립트를 실행할 Python. release.ps1은 묶음의 Python을 넘긴다.
pub fn python() -> Command {
    Command::new(
        std::env::var("GARMIN_BOX_TEST_PYTHON")
            .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into()),
    )
}

static SERIAL: Mutex<()> = Mutex::new(());

/// 자식 프로세스를 띄우는 테스트와 잠금 해제를 확인하는 테스트를 차례로 돌린다. Mac에서 다른 스레드가 자식을 띄우는
/// 순간에는 자식이 잠금 파일을 잠시 물려받아, 방금 푼 잠금이 바로 다시 잡히지 않는다(실험으로 확인).
pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
