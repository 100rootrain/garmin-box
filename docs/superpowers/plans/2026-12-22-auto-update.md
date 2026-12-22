# 자동 업데이트 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 설정 창을 열면 새 릴리스를 받아 서명을 확인하고, 창을 닫으면 실행 파일·Python·Mac 앱 번들을 함께 새 버전으로 바꾼다.

**Architecture:** `desktop/src/update.rs`가 확인·받기·서명 확인·설치 시작·설치 대기를 맡는다. 화면은 `Machine`을 거쳐 부르고, 설치는 받은 새 실행 파일이 `--install`로 떠서 작업 잠금을 잡고 기존 `install::deploy`를 부른다. 릴리스는 `build/release.ps1 -Publish`가 한다.

**Tech Stack:** Rust 1.100.0, gpui-kit 0.10.0, ureq 3(native-tls), minisign-verify 0.2.5, base64 0.22.1, PowerShell 7.3, gh, cargo-packager 0.11.8

**Spec:** `docs/superpowers/specs/2026-12-22-auto-update-design.md`

## Global Constraints

- 업데이트 주소: `https://github.com/100rootrain/garmin-box/releases/latest/download/latest.json`
- 서명 속 파일 이름: Windows `garmin-box_<버전>_x64.exe`, Mac `garmin-box_<버전>_aarch64.app.tar.gz`
- `latest.json` 칸: `windows-x86_64`/`exe`, `macos-aarch64`/`app`
- 받는 위치는 설치 폴더의 `update/<버전>/`, 실패 기록은 `update-error.txt`
- 설치 대기 최대 1시간. 설치 실패는 1초 간격으로 10번까지 다시 한다
- 화면 문구: `새 버전(<버전>)을 받았습니다. 창을 닫으면 설치됩니다.`
- 비밀 키와 비밀번호는 저장소·로그·명령 인수에 남기지 않는다
- `cargo clippy --all-targets -- -D warnings`를 Mac과 `--target x86_64-pc-windows-msvc`에서 통과한다

## Review Focus

- 받다가 끊긴 파일이나 바뀐 파일이 `update/<버전>/`에 남아 있음 → 쓰지 않고 다시 받는다 (Task 1)
- 예전 버전의 서명을 새 버전이라고 올린 `latest.json` → 거절한다 (Task 1)
- 동기화가 진행 중일 때 창을 닫음 → 끝날 때까지 바꾸지 않는다 (Task 2)
- 깨진 압축이나 앱이 없는 압축 → 지금 앱이 그대로 남는다 (Task 2)
- 작업 중에 창을 닫음 → 작업이 끝난 뒤 한 번만 설치를 시작한다 (Task 3)

---

### Task 1: 새 버전 확인·받기·서명 확인

**Files:**
- Create: `desktop/src/update.rs`, `desktop/tests/fixtures/update/{payload.bin,windows.sig,mac.sig,test.key.pub}`
- Modify: `desktop/Cargo.toml`, `desktop/Cargo.lock`, `desktop/src/lib.rs`, `desktop/src/paths.rs`

**Interfaces:**
- Produces:
  - `Paths::update_dir() -> PathBuf`, `Paths::update_error() -> PathBuf`
  - `struct Version(pub u64, pub u64, pub u64)` (`parse`, `Display`, `Ord`)
  - `struct Downloaded { pub version: Version, pub file: PathBuf }`
  - `struct Source { latest_url: String, public_key: String, current: Version, dir: PathBuf, target: &'static Target }`
  - `fn fetch(source: &Source, can_replace: &dyn Fn() -> Result<(), String>) -> Result<Option<Downloaded>, String>`

- [ ] **Step 1: 테스트 작성** (`update.rs`의 `tests`). 고정 파일은 시험용 키로 서명한 9.9.9 버전이다. 로컬 `TcpListener` 서버가 `latest.json`과 파일을 준다.
  - `versions_compare_by_number`: `0.1.10 > 0.1.9`, `"0.1"`·`"0.1.0-beta"`는 `None`
  - `each_platform_reads_its_own_entry`: 두 칸이 있는 `latest.json`에서 제 칸만 읽고, `format`이 다르거나 칸이 없으면 오류
  - `signature_covers_content_version_and_platform`: 원본은 통과, 한 바이트 바꾸기·버전 9.9.8·다른 플랫폼은 오류
  - `release_public_key_is_readable`: `PUBLIC_KEY`가 minisign 공개 키로 읽힌다
  - `release_script_signs_the_names_this_app_expects`: `build/release.ps1`에 두 이름의 버전 뒤 부분이 있다
  - `fetch_downloads_verified_file_once`: 받은 파일 내용이 같고, 두 번째 `fetch`는 파일을 다시 받지 않는다
  - `fetch_replaces_broken_leftover`: 깨진 파일이 있으면 다시 받는다
  - `fetch_keeps_nothing_when_signature_is_wrong`: 서명이 다르면 오류이고 `update/9.9.9`에 파일이 없다
  - `same_or_older_release_is_ignored_and_cleans_up`: `current`가 9.9.9면 `None`이고 `update/`가 지워진다
  - `unreplaceable_app_is_not_downloaded`: `can_replace`가 오류면 그 오류를 돌려주고 파일을 받지 않는다
- [ ] **Step 2:** `cargo test --lib update` → 컴파일 오류로 실패
- [ ] **Step 3: 구현.** `ureq` 연결 제한 30초, 본문 30분, 크기 한도 300MB. 파일은 `.part`에 쓰고 이름을 바꾼다.
- [ ] **Step 4:** `cargo test --lib update` → 통과 (`release_script_…`는 Task 4에서 통과)
- [ ] **Step 5:** 커밋

### Task 2: 창을 닫은 뒤 설치

**Files:**
- Modify: `desktop/src/update.rs`, `desktop/src/install.rs`(순서), `desktop/src/main.rs`(`--install`)

**Interfaces:**
- Consumes: Task 1의 `Downloaded`, `Source`, `fetch`; `install::deploy(&Paths)`, `AppLock::try_acquire`
- Produces:
  - `fn check(paths: &Paths) -> Result<Option<Downloaded>, String>`
  - `fn start_install(paths: &Paths, update: &Downloaded)`: 실패는 `update-error.txt`에 남긴다
  - `fn install_command(paths: &Paths) -> Result<(), String>`
  - `fn take_error(paths: &Paths) -> Option<String>`: 읽고 지운다

- [ ] **Step 1: 테스트 작성**
  - `install_waits_for_window_and_sync`: 창 잠금과 작업 잠금을 차례로 쥐고 있는 동안 `deploy`가 불리지 않고, 놓으면 한 번 불린다
  - `install_retries_then_reports`: `deploy`가 두 번 실패하고 세 번째에 성공하면 `Ok`, 계속 실패하면 마지막 오류
  - `install_gives_up_quietly_while_still_busy`: 기다리는 시간이 지나면 `deploy` 없이 `Ok` (다음에 창을 열 때 다시 한다)
  - `install_error_is_shown_once`: `take_error`는 한 번만 돌려준다
  - (Mac) `bundle_is_swapped_whole`, `broken_archive_keeps_the_current_app`: 바꾼 뒤 번들 옆에 임시 폴더가 없다
  - `install.rs`의 `blocked_executable_leaves_runtime_untouched`: 실행 파일 자리를 바꿀 수 없으면 런타임이 예전 그대로다
- [ ] **Step 2:** `cargo test --lib` → 실패 확인
- [ ] **Step 3: 구현.** `deploy_with`는 `copy_self`를 먼저 부른다. Mac은 번들 옆 임시 폴더에 `/usr/bin/tar -xzpf`로 풀고(앱의 umask 077이 번들 권한에 묻지 않게 `-p`) `RENAME_SWAP`으로 맞바꾼 뒤 `process_group(0)`으로 띄운다.
- [ ] **Step 4:** `cargo test --lib` → 통과
- [ ] **Step 5:** 커밋

### Task 3: 화면

**Files:**
- Modify: `desktop/src/ui/machine.rs`, `desktop/src/ui/setup_window.rs`, `desktop/tests/ui_setup_window.rs`

**Interfaces:**
- Consumes: Task 2의 `check`, `start_install`, `take_error`
- Produces: `Machine::fetch_update(&self, &Paths) -> Result<Option<Downloaded>, String>`, `Machine::install_update(&self, &Paths, &Downloaded)`

- [ ] **Step 1: 테스트 작성**
  - `downloaded_update_is_announced_and_installed_on_close`: `update` 줄의 문구가 맞고, 닫기 전에는 설치하지 않으며, 닫으면 `install 9.9.9`가 한 번 불린다
  - `closing_during_work_installs_after_it_ends`: 작업 중 닫으면 설치하지 않고, 작업이 끝나 닫힐 때 한 번 설치한다
  - `update_failure_only_reaches_progress`: `status` 줄은 그대로이고 진행 기록에 까닭이 남으며, 닫을 때 설치하지 않는다
  - `failed_install_is_reported_next_time`: `update-error.txt` 내용이 진행 기록에 보인다
- [ ] **Step 2:** `cargo test --test ui_setup_window` → 실패 확인
- [ ] **Step 3:** 구현. 설치 시작은 `close_requested`가 `true`를 돌려주기 직전이다(Windows를 끌 때는 이 함수를 거치지 않아 설치하지 않는다).
- [ ] **Step 4:** `cargo test` 전체와 두 플랫폼 clippy 통과
- [ ] **Step 5:** 커밋

### Task 4: 릴리스 스크립트와 README

**Files:**
- Modify: `build/release.ps1`, `README.md`, `README.en.md`, `tests/test_docs_and_launcher.py`

- [ ] **Step 1:** `test_docs_and_launcher.py`에 `test_release_guide_covers_updates` 추가: 두 README에 `release.ps1 -Publish`, `latest.json`, `.garmin-box-release/updater.key`가 있다
- [ ] **Step 2:** `release.ps1 -Publish` 구현
  - 빌드 전: 커밋하지 않은 변경, 이미 공개된 태그, 다른 커밋의 초안이면 멈춘다. 키 비밀번호를 묻는다
  - 빌드 뒤: 서명하고, 서명한 키가 `PUBLIC_KEY`와 같은지와 서명 속 파일 이름을 확인한다
  - 초안의 `latest.json`에서 이 PC의 칸만 바꿔 올리고, 두 플랫폼이 모두 맞을 때만 공개한다
- [ ] **Step 3:** 가짜 `gh`와 시험용 키로 첫 PC(초안), 둘째 PC(공개), 다른 커밋, 다른 키를 확인한다
- [ ] **Step 4:** README 두 개에 사용자 안내와 릴리스 절차(키 관리, `latest.json`)를 쓴다
- [ ] **Step 5:** Python 테스트 통과, 커밋

### Task 5: 실제 앱으로 확인 (Mac)

- [ ] 주소와 공개 키만 로컬 서버·시험용 키로 바꾼 0.2.0과 9.9.9를 임시 폴더에 빌드한다
- [ ] 임시 홈에서 0.2.0을 열고 닫아 앱 번들, 설치 폴더 실행 파일, 런타임이 모두 9.9.9가 되는지 본다
- [ ] 작업 잠금을 쥔 동안에는 바뀌지 않고, 놓으면 바뀌는지 본다
- [ ] 결과를 설계 문서에 적고 PR을 올린다
