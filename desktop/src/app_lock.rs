//! 파일 배치·설정 저장·지금 동기화·예약 실행을 직렬화하는 작업 잠금과, 설정 창을 하나만 열게 하는 창 잠금.
//! 이름은 지금 앱(C# 뮤텍스, setup_mac.py의 flock 파일)과 같다: 업그레이드 중 이전 버전이 돌고 있어도 서로 막는다.
use std::io;

use crate::paths::Paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockName {
    Work,
    Window,
}

pub struct AppLock {
    #[cfg(unix)]
    file: std::fs::File,
}

/// 자식 프로세스에 물려줄 잠금. Mac에서는 fd: 앱이 강제 종료돼도 자식이 끝날 때까지 잠금이 남는다.
#[derive(Clone, Copy, Debug)]
pub struct InheritedLock {
    #[cfg(unix)]
    #[expect(dead_code, reason = "runner.rs가 자식에게 물려줄 때 읽는다")]
    pub(crate) fd: std::os::fd::RawFd,
}

impl AppLock {
    /// 이미 잡혀 있으면 `Ok(None)`. 프로세스가 죽으면 OS가 푼다.
    #[cfg(unix)]
    pub fn try_acquire(paths: &Paths, name: LockName) -> io::Result<Option<AppLock>> {
        let state = paths.state();
        std::fs::create_dir_all(&state)?;
        let file_name = match name {
            LockName::Work => "sync.lock",
            LockName::Window => "setup.lock",
        };
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.join(file_name))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(AppLock { file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }

    /// 이전 실행이 잠금을 잡은 채 비정상 종료됐는지. flock은 OS가 풀어 주므로 Mac에서는 늘 false다.
    pub fn was_abandoned(&self) -> bool {
        false
    }

    pub fn inheritable(&self) -> InheritedLock {
        use std::os::fd::AsRawFd;
        InheritedLock {
            fd: self.file.as_raw_fd(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    fn paths(root: &tempfile::TempDir) -> Paths {
        Paths::under(root.path(), &root.path().join("state"))
    }

    #[test]
    fn second_holder_is_refused_until_released() {
        let _serial = crate::test_support::serial();
        let root = tempfile::tempdir().unwrap();
        let paths = paths(&root);
        let held = AppLock::try_acquire(&paths, LockName::Work)
            .unwrap()
            .expect("처음에는 잡힌다");
        assert!(!held.was_abandoned());
        assert!(
            AppLock::try_acquire(&paths, LockName::Work)
                .unwrap()
                .is_none()
        );
        assert!(
            AppLock::try_acquire(&paths, LockName::Window)
                .unwrap()
                .is_some()
        ); // 이름이 다르면 별개
        drop(held);
        assert!(
            AppLock::try_acquire(&paths, LockName::Work)
                .unwrap()
                .is_some()
        );
    }

    /// setup_mac.py(fcntl.flock)와 이 앱이 서로를 막아야 업그레이드 중 겹치지 않는다
    #[cfg(target_os = "macos")]
    #[test]
    fn python_flock_and_rust_lock_exclude_each_other() {
        let _serial = crate::test_support::serial();
        let root = tempfile::tempdir().unwrap();
        let paths = paths(&root);
        let file = paths.state().join("sync.lock");
        let held = AppLock::try_acquire(&paths, LockName::Work)
            .unwrap()
            .unwrap();
        let probe = crate::test_support::python()
            .args(["-c", "import fcntl,sys\ntry: fcntl.flock(open(sys.argv[1],'w'), fcntl.LOCK_EX|fcntl.LOCK_NB)\nexcept BlockingIOError: sys.exit(7)", file.to_str().unwrap()])
            .status()
            .unwrap();
        assert_eq!(probe.code(), Some(7), "Python이 막혀야 한다");
        drop(held);

        let mut holder = crate::test_support::python()
            .args(["-c", "import fcntl,sys\nf=open(sys.argv[1],'w'); fcntl.flock(f, fcntl.LOCK_EX); print('locked', flush=True); sys.stdin.read()", file.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(holder.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "locked");
        assert!(
            AppLock::try_acquire(&paths, LockName::Work)
                .unwrap()
                .is_none(),
            "Rust가 막혀야 한다"
        );
        holder.stdin.take().unwrap().write_all(b"").unwrap();
        holder.wait().unwrap();
        assert!(
            AppLock::try_acquire(&paths, LockName::Work)
                .unwrap()
                .is_some()
        );
    }
}
