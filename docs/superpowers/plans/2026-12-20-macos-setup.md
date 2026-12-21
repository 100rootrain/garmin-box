# macOS 설정 스크립트 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Mac 터미널에서 환경 준비부터 매일 자동 실행 등록까지 끝낸다.

**Architecture:** `setup_mac.sh`가 고정 버전 Python을 `runtime.new`에 준비하고, `setup_mac.py --install`이 잠금 안에서 교체한 뒤 설치된 자신을 다시 실행한다. `setup_mac.py`는 `GarminBox.exe`의 역할(입력·저장·잠금·제한 시간·예약)을 맡고 수집은 `run_batch.py`를 하위 프로세스로 실행한다.

**Tech Stack:** bash, Python 3.13 표준 라이브러리(`fcntl`, `getpass`, `plistlib`, `signal`), launchd. 새 의존성 없음.

**Spec:** `docs/superpowers/specs/2026-12-20-macos-setup-design.md`

## Global Constraints

- 설치 위치: `~/Library/Application Support/garmin-box` (`runtime/`, `app/`, `settings.json`, `status.json`, `logs/`)
- Python: `cpython-3.13.18+20261026-{aarch64,x86_64}-apple-darwin-install_only_stripped.tar.gz`
  - aarch64 SHA-256 `8392b6ea51d94391befb2c31ebe75463f045d0b69dfcf5e1bb3234e1f5fa3405`
  - x86_64 SHA-256 `7412c19d896c99431b74a18a5643e110449a7f9590fbab179c3e5ab27b9aa9e3`
- 패키지는 기존 `build/windows-requirements.lock`을 함께 쓴다.
- 제한 시간: check 10분, setup 6시간, sync 55분. 기본 실행 시각 `09:10`, 기본 gist 파일 `garmin-stats`.
- 비밀값 파일 `600`, `~/.GarminDb` `700`. 비밀값은 인자로 넘기지 않고 자식 환경으로만 넘긴다.
- Windows 동작은 바꾸지 않는다. `build/release.ps1`이 Windows에서 `tests/` 전체를 돌리므로 Mac 전용 테스트는 거기서 건너뛰어야 한다.

## Review Focus

1. 셸에 `GITHUB_TOKEN` 등이 export돼 있음 → 저장한 값이 쓰여야 한다 (Task 3).
2. 잠자기에서 깨어나거나 로그인한 직후라 네트워크가 아직 없음 → 잠시 기다렸다 실행한다 (Task 4).
3. 동기화 중 Control+C, 터미널 닫기, 로그아웃 → 하위 프로세스까지 끝나고 실패 상태가 남는다 (Task 3).
4. 설정 메뉴를 창 두 개에서 열기 → 두 번째는 시작하지 않는다. 확인용 토큰이 섞이면 다른 계정의 토큰이 저장된다 (Task 5).
5. 시계가 잘못된 동안 기록된 미래 시각의 상태 → 이후 예약 실행이 계속 건너뛰어지면 안 된다 (Task 4).

### Task 1: run_batch.py 경로

**Files:** Modify `run_batch.py`, Test `tests/test_run_batch.py`

**Interfaces:** Produces `run_batch.state_directory() -> Path`. `LOCALAPPDATA`가 있으면 그 아래, 없으면 `~/Library/Application Support` 아래의 `garmin-box`.

- [x] 실패하는 테스트: `LOCALAPPDATA` 없이 `state_directory()`가 Mac 경로를, 있으면 그 아래를 돌려준다. `sync`가 실행하는 CLI 경로는 `Path(sysconfig.get_path("scripts")) / "garmindb_cli.py"`다.
- [x] 구현 후 `python -m unittest discover -s tests -t .` 통과, 커밋

### Task 2: 설정 저장과 잠금

**Files:** Create `setup_mac.py`, `tests/test_setup_mac.py`

**Interfaces:** Produces
- `STATE: Path`
- `lock(name="sync.lock", message=BUSY)` 컨텍스트 매니저 → 잠금 fd. 사용 중이면 `Failure("busy", message)`
- `write_private(path, text)`, `protect_garmin_dir()`
- `load_settings() -> dict` (`schedule_time`, `config_complete`), `save_settings(**changes)`
- `merge_garmin_config(existing: str | None, example: str, email, password: str | None) -> str`
- `save_all(entered: dict, gist_id: str)`; `entered` 키는 `GARMIN_EMAIL`, `GARMIN_PASSWORD`, `SUPA_DSN`, `GITHUB_TOKEN`, `GIST_ID`, `GIST_FILENAME`, `schedule_time`

- [x] 실패하는 테스트
  - 파일 권한 `600`, 폴더 `700`, 이미 있던 `644` 토큰도 `600`
  - 알 수 없는 Garmin 설정과 `.env` 키 보존, 비밀번호를 비우면 기존 값 유지, 깨진 설정은 덮어쓰지 않음
  - 같은 계정은 운영 토큰 유지, 계정이 바뀌면 삭제, 확인용 토큰은 운영 토큰으로 이동
  - 다른 계정 + 기존 DB면 `Failure("account")`이고 파일은 그대로
  - 중간에 실패하면 `config_complete`가 `false`
  - 잠금을 잡은 동안 두 번째 획득은 `Failure("busy")`
- [x] 구현, 통과, 커밋

### Task 3: run_batch.py 실행

**Files:** Modify `setup_mac.py`, `tests/test_setup_mac.py`

**Interfaces:** Produces `run(mode, lock_fd, env={}, prompt=True, timeout=None) -> tuple[int, dict]`. dict는 이벤트 이름(`check_result`, `done`, `failed`)별 마지막 이벤트. 시간 초과는 `Failure("timeout")`.

- 새 세션으로 실행하고 `SIGALRM`으로 제한 시간을 건다(인증 코드 입력을 기다리는 중에도 끊긴다). 예외로 빠져나가면 프로세스 그룹 전체를 끝낸다.
- 잠금 fd를 자식에게 넘겨, 부모가 강제 종료돼도 자식이 끝날 때까지 잠금이 유지된다.

- [x] 실패하는 테스트 (대역 스크립트를 실제 하위 프로세스로 실행)
  - 이벤트 수집, 인증 코드 전달
  - 부모 환경의 `GITHUB_TOKEN`은 전달되지 않고 `env`로 준 값만 전달
  - 시간 초과와 `KeyboardInterrupt` 때 손자 프로세스까지 종료하고 실패 상태 기록
  - 상태를 남기지 못한 오류 종료는 실패 상태 기록, `run_batch.py`가 남긴 상태는 덮어쓰지 않음
- [x] 구현, 통과, 커밋

### Task 4: 예약

**Files:** Modify `setup_mac.py`, `tests/test_setup_mac.py`

**Interfaces:** Produces `already_ran(at: str, now: datetime) -> bool`(now는 시간대 없는 현지 시각), `agent_plist(at: str) -> dict`, `register(at)`, `unregister()`, `registered() -> bool`, `scheduled() -> int`

- [x] 실패하는 테스트
  - 09:10 예약: 오늘 09:12 기록이면 10:00에 건너뜀, 어제 09:12 기록이면 10:00에 실행·08:00에 건너뜀, 실패 기록도 실행한 것으로 봄, 기록 없음·깨짐·미래 시각은 실행
  - plist: `Label=garmin-box`, `StartCalendarInterval={"Hour": 9, "Minute": 10}`, `RunAtLoad=True`, 인자 끝이 `--scheduled`
  - `scheduled()`는 건너뛸 때 네트워크 대기와 실행을 하지 않고, 실행할 때 `prompt=False`
- [x] 구현, 통과. 이 Mac에서 실제 `register` → `registered` → 다시 `register` → `unregister` 확인, 커밋

### Task 5: 설치와 화면

**Files:** Modify `setup_mac.py`, `tests/test_setup_mac.py`, `run_garmin_batch.sh`; Create `setup_mac.sh`

**Interfaces:** `setup_mac.py` 인자: 없음(첫 설정 또는 메뉴), `--sync`, `--scheduled`, `--install <소스 폴더>`

- [x] 실패하는 테스트 (`input`/`getpass`/`run` 대역)
  - 첫 설정: 확인 실패 → 빈 입력으로 방금 값 재사용 → 확인 성공 → 저장 → setup → 예약 등록
  - 새 이메일인데 비밀번호가 비면 다시 묻고, `[Y/n]`에서 `n`이면 저장하지 않고 확인용 토큰 삭제
  - 첫 동기화가 실패하면 예약하지 않음, 예약 실패는 동기화 성공과 구분
  - `setup.lock`이 잡혀 있으면 메뉴를 열지 않음
- [x] 구현. `setup_mac.sh`는 런타임 표식(배포본 SHA-256 + lock 파일 SHA-256)이 같으면 내려받기를 건너뛴다.
- [x] 임시 `HOME`에서 `setup_mac.sh`를 두 번 실행해 설치와 재사용을 확인하고, Intel용 wheel이 모두 있는지 `pip download --platform`으로 확인, 커밋

### Task 6: 안내

**Files:** Modify `README.md`, `README.en.md`, `build/windows-requirements.lock`(주석), `tests/test_docs_and_launcher.py`

- [x] 실패하는 테스트: 한·영 README에 `setup_mac.sh`, `garmin-box.command`가 있고 `run_garmin_batch.sh`가 설치된 `setup_mac.py --sync`를 부른다.
- [x] Mac 설치, 자동 실행, 재인증, 해제·삭제 방법 작성, 전체 테스트 통과, 커밋
- [x] 푸시 후 이슈 #5를 연결한 PR 생성
