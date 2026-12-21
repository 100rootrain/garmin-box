//! 파일 배치·설정 저장·지금 동기화·예약 실행을 직렬화하는 작업 잠금과, 설정 창을 하나만 열게 하는 창 잠금.
//! 이름은 이전 버전(C# 앱의 뮤텍스, setup_mac.py의 flock 파일)과 같다: 업그레이드 중 이전 버전이 돌고 있어도 서로 막는다.
use std::io;

use crate::paths::Paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockName {
    Work,
    Window,
}

/// Windows 뮤텍스 이름. 실제 상태 폴더는 이전 C# 앱과 같은 이름이라 업그레이드 중에도 서로 막는다.
/// 다른 상태 폴더(테스트의 임시 폴더)는 폴더마다 따로 잡혀, 동시에 도는 테스트끼리나 실행 중인 앱과 겹치지 않는다.
#[cfg_attr(not(windows), allow(dead_code))]
fn mutex_name(paths: &Paths, name: LockName) -> String {
    use sha2::Digest;
    let base = match name {
        LockName::Work => r"Local\garmin-box",
        LockName::Window => r"Local\garmin-box-window",
    };
    match Paths::from_env() {
        Ok(real) if real.state() == paths.state() => base.to_string(),
        _ => {
            let digest = sha2::Sha256::digest(paths.state().to_string_lossy().as_bytes());
            format!("{base}-{:x}", digest)
        }
    }
}

pub struct AppLock {
    #[cfg(unix)]
    file: std::fs::File,
    #[cfg(windows)]
    mutex: windows::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    name: String,
    #[cfg(windows)]
    abandoned: bool,
}

// Win32 뮤텍스는 소유 스레드가 다시 기다리면 재진입으로 성공한다. 화면 스레드의 두 번째 작업을 막으려고
// 이 스레드가 잡은 이름을 따로 기억한다. 다른 스레드·프로세스는 뮤텍스가 막는다 (AppLock.cs와 같다).
#[cfg(windows)]
thread_local! {
    static MINE: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

/// 자식 프로세스에 물려줄 잠금. Mac에서는 fd: 앱이 강제 종료돼도 자식이 끝날 때까지 잠금이 남는다.
/// Windows는 물려주지 않는다: 앱이 죽으면 Job(KILL_ON_JOB_CLOSE)이 자식을 모두 끝낸다.
#[derive(Clone, Copy, Debug)]
pub struct InheritedLock {
    #[cfg(unix)]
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

    /// 이미 잡혀 있으면 `Ok(None)`. 이 스레드가 이미 잡았어도 `Ok(None)`. 잡은 스레드에서 놓아야 한다.
    #[cfg(windows)]
    pub fn try_acquire(paths: &Paths, name: LockName) -> io::Result<Option<AppLock>> {
        AppLock::acquire_named(&mutex_name(paths, name))
    }

    #[cfg(windows)]
    fn acquire_named(name: &str) -> io::Result<Option<AppLock>> {
        use windows::Win32::Foundation::{
            CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        };
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        if MINE.with_borrow(|mine| mine.contains(name)) {
            return Ok(None);
        }
        let mutex = unsafe { CreateMutexW(None, false, &windows::core::HSTRING::from(name)) }?;
        let abandoned = match unsafe { WaitForSingleObject(mutex, 0) } {
            WAIT_OBJECT_0 => false,
            // 소유권은 얻었다. 이전 실행이 성공했다는 뜻은 아니며, 모든 작업이 설정 완료 표식·런타임 표식을 매번 다시 확인한다
            WAIT_ABANDONED => true,
            other => {
                let error = (other != WAIT_TIMEOUT).then(io::Error::last_os_error);
                unsafe {
                    let _ = CloseHandle(mutex);
                }
                return error.map_or(Ok(None), Err);
            }
        };
        MINE.with_borrow_mut(|mine| mine.insert(name.to_string()));
        Ok(Some(AppLock {
            mutex,
            name: name.to_string(),
            abandoned,
        }))
    }

    /// 이전 실행이 잠금을 잡은 채 비정상 종료됐는지. flock은 OS가 풀어 주므로 Mac에서는 늘 false다.
    pub fn was_abandoned(&self) -> bool {
        #[cfg(windows)]
        return self.abandoned;
        #[cfg(unix)]
        false
    }

    pub fn inheritable(&self) -> InheritedLock {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            InheritedLock {
                fd: self.file.as_raw_fd(),
            }
        }
        #[cfg(windows)]
        InheritedLock {}
    }
}

#[cfg(windows)]
impl Drop for AppLock {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        unsafe {
            let _ = ReleaseMutex(self.mutex);
            let _ = CloseHandle(self.mutex);
        }
        MINE.with_borrow_mut(|mine| mine.remove(&self.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use std::io::{BufRead, BufReader, Write};
    #[cfg(target_os = "macos")]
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

    #[test]
    fn real_state_keeps_legacy_mutex_names_and_other_folders_get_their_own() {
        let real = Paths::from_env().unwrap();
        assert_eq!(mutex_name(&real, LockName::Work), r"Local\garmin-box");
        assert_eq!(
            mutex_name(&real, LockName::Window),
            r"Local\garmin-box-window"
        );
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let work = mutex_name(&paths(&a), LockName::Work);
        assert!(work.starts_with(r"Local\garmin-box-"), "{work}");
        assert_eq!(work, mutex_name(&paths(&a), LockName::Work));
        assert_ne!(work, mutex_name(&paths(&b), LockName::Work));
        assert_ne!(work, mutex_name(&paths(&a), LockName::Window));
    }

    /// 실행 중인 garmin-box와 겹치지 않게 테스트마다 다른 이름을 쓴다
    #[cfg(windows)]
    fn test_name() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        format!(
            r"Local\garmin-box-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        )
    }

    #[cfg(windows)]
    #[test]
    fn second_holder_is_refused() {
        let name = test_name();
        let first = AppLock::acquire_named(&name).unwrap();
        let other = name.clone();
        let second = std::thread::spawn(move || AppLock::acquire_named(&other).unwrap().is_some())
            .join()
            .unwrap();
        assert!(first.is_some());
        assert!(!second);
    }

    #[cfg(windows)]
    #[test]
    fn same_thread_cannot_acquire_twice_until_released() {
        let name = test_name();
        let first = AppLock::acquire_named(&name).unwrap();
        assert!(first.is_some());
        // 뮤텍스만으로는 같은 스레드 재진입이 성공한다
        assert!(AppLock::acquire_named(&name).unwrap().is_none());
        drop(first);
        assert!(AppLock::acquire_named(&name).unwrap().is_some());
    }

    #[cfg(windows)]
    #[test]
    fn abandoned_lock_is_owned_reported_and_released() {
        let name = test_name();
        let other = name.clone();
        // 놓지 않고 스레드가 끝남 = 비정상 종료한 이전 실행
        std::thread::spawn(move || std::mem::forget(AppLock::acquire_named(&other).unwrap()))
            .join()
            .unwrap();
        let recovered = AppLock::acquire_named(&name).unwrap().unwrap();
        assert!(recovered.was_abandoned());
        drop(recovered);
        assert!(
            !AppLock::acquire_named(&name)
                .unwrap()
                .unwrap()
                .was_abandoned()
        );
    }
}
