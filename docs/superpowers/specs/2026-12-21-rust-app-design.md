# Rust 설정 앱 설계

이슈: [#7](https://github.com/100rootrain/garmin-box/issues/7)

## 목적

Windows 설정 창(C# WinForms)과 Mac 터미널 메뉴(`setup_mac.sh`, `setup_mac.py`)를 Rust(gpui-kit) 앱 하나로 바꿉니다. 두 OS에서 같은 화면을 씁니다.

계기는 테스트 사용자의 반응입니다. Windows 사용자는 설정 창 덕분에 큰 어려움 없이 썼지만, Mac 사용자는 CLI가 불편하다고 했습니다. 이번 작업이 성공하려면 Mac 사용자도 Windows 사용자처럼 앱을 받아 열고, 터미널 없이 첫 동기화와 매일 자동 실행 등록까지 끝낼 수 있어야 합니다.

**실패로 보는 경우:** 화면은 떠도 아래 중 하나라도 해당하면 실패입니다.
- 기존 사용자가 설정을 다시 입력해야 한다.
- 예약 작업이 중복되거나 사라진다.
- 지금 지키는 비밀값 보호 규칙이 하나라도 빠진다.

## 방식

| 안 | 내용 | 결정 |
|---|---|---|
| A. Rust 앱이 화면과 OS 처리를 모두 맡음 | C#의 설정 저장·예약·잠금·권한·설치와 `setup_mac.py`의 Mac 쪽 처리를 Rust로 옮김. Python은 `run_batch.py` 이하 수집 엔진만 맡음 | **선택** |
| B. Rust는 화면만, OS 처리는 Python 도우미 | `setup_mac.py`를 OS 공통 도우미로 넓히고 Rust 화면이 이를 호출 | 제외. Windows 예약 등록(COM)과 ACL을 Python으로 새로 짜야 함. 런타임을 풀기 전에는 Python이 없으므로 설치는 결국 Rust가 맡게 되어 규칙이 두 언어로 나뉨 |
| C. Avalonia로 C# 유지 | C# 화면을 크로스플랫폼 UI로 교체 | 제외. Windows 전용 처리를 Mac용으로 새로 만드는 부담은 같음. suite-desktop-rust에서 이미 운영 중인 Rust 빌드·배포 방식을 쓰지 못함 |

**사용자가 정한 것**
- 앱 기술은 gpui-kit 0.10.0으로, suite-desktop-rust와 같게 맞춥니다.
- Mac은 Apple Silicon만 배포합니다.
- Python 런타임은 앱 안에 넣어 두고 첫 실행 때 풉니다. 두 OS가 같은 방식입니다.
- 자동 업데이트는 [#8](https://github.com/100rootrain/garmin-box/issues/8)에서 나중에 따로 합니다.
- C# 앱과 `setup_mac.sh`/`setup_mac.py`는 이번 작업에서 함께 지웁니다.

## 화면

창 하나에서 한 가지 일만 합니다(gpui-kit 디자인 가이드의 utility window). 입력과 버튼, 문구는 지금 Windows 창과 같고, 설명 문구만 OS에 맞게 바꿉니다.

```
┌ garmin-box ──────────────────────────────────────────────────────┐
│ Garmin 이메일          [                                       ] │
│ Garmin 비밀번호        [저장됨 (바꿀 때만 입력)                ] │
│ Supabase 연결 문자열   [                                       ] │
│                        연결 문자열 찾기 (Supabase 안내)          │
│ GitHub 토큰            [                                       ] │
│                        gist 권한 토큰 만들기 · 새 gist 만들기    │
│ Gist URL 또는 ID       [                                       ] │
│ 갱신할 gist 파일       [garmin-stats                         ▾ ] │
│ 매일 실행 시각         [09:10]  로그인되어 있을 때만 실행합니다… │
│                                                                  │
│ [연결 확인]   ✓ Garmin: 연결됨 (이름) / ✓ Supabase / ✓ GitHub     │
│               me의 공개 gist · 갱신할 파일: garmin-stats  (링크)   │
│ [설정 시작]   설정 저장 → 테이블 생성 → 업로드 → gist 갱신 → 예약 │
│ [지금 동기화] [취소]                                             │
│ 상태 한 줄 (성공·실패·진행 중을 색과 문구로 구분)                │
│ 최근 동기화(2026-12-21 09:10, sync): 성공 · 3건                  │
│ 자동 실행: 매일 09:10            [자동 실행 등록] [자동 실행 해제] │
│ ┌ 진행 기록 ───────────────────────────────────────────────────┐ │
│ │ 09:10:01 Garmin 로그인                                       │ │
│ └──────────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────┘
```

- **입력 칸**
  - 비밀번호, 연결 문자열, 토큰은 가려서 입력받습니다. 저장된 값이 있으면 칸을 비워 두고 "저장됨 (바꿀 때만 입력)"을 보여 줍니다.
  - 갱신할 gist 파일은 연결 확인 뒤 gist의 파일 목록에서 고르거나 새 이름을 직접 씁니다.
  - 시각은 24시간제로 입력받습니다(`TimeField`).
- **바깥 링크:** 바깥 웹페이지는 `Link`로, 앱 안의 동작은 `Button`으로 만듭니다.
- **진행 기록:** 진행 기록 칸만 스크롤됩니다. 창을 줄이면 입력 영역이 먼저 스크롤됩니다.
- **인증 코드:** Garmin이 인증 코드를 요구하면 작은 대화 상자를 띄웁니다. 입력 칸 하나와 `확인`, `취소` 버튼이 있고, Escape를 누르면 취소입니다. 대화 상자가 떠 있어도 본 화면의 `취소`로 작업을 끝낼 수 있어야 합니다(지금 C# 동작).
- **버튼 활성 규칙:** `UpdateButtons`를 그대로 따릅니다. 작업 중에는 `취소`만 켜집니다. `설정 시작`은 연결 확인을 통과한 뒤에만, `지금 동기화`는 설정을 마친 뒤에만 켜집니다.
- **새로 넣는 것 (내 판단):** `자동 실행 등록`과 `자동 실행 해제` 버튼입니다.
  - 지금 Mac 메뉴의 "자동 실행 등록·시각 변경"과 "자동 실행 해제"를 옮긴 것입니다.
  - Windows는 시각만 바꾸려 해도 `설정 시작`(전체 다시 받기)을 거쳐야 했고, 해제 버튼도 없었습니다.
  - 등록은 설정을 마친 뒤에 켜지고, 칸에 적힌 시각을 저장한 다음 등록합니다. 해제는 등록되어 있을 때만 켜집니다.
  - 지금 C#의 `예약 다시 등록` 버튼은 `자동 실행 등록`이 대신합니다.
- **창 닫기:** 작업 중에 창을 닫으면 작업을 취소하고, 하위 프로세스가 모두 끝난 것을 확인한 뒤 닫습니다(지금 C# 동작). Mac은 마지막 창을 닫거나 ⌘Q를 누르면 앱이 끝납니다.

## 실행 방식

실행 파일 하나가 받은 인수에 따라 다르게 동작합니다. 창이 없는 경우에는 GPUI를 아예 시작하지 않습니다. 그래야 Mac Dock에 아이콘이 뜨지 않습니다.

| 인수 | 하는 일 |
|---|---|
| 없음 | 설정 창을 엽니다. 창은 하나만 열립니다 |
| `--sync --scheduled` | 예약 실행입니다. 창과 대화 상자 없이 결과를 `status.json`에 남깁니다 |
| `--sync` | 수동 런처용입니다. Windows는 결과를 메시지 창으로 보여 주고(지금과 같음), Mac은 터미널에 출력합니다 |

- **예약 실행과 잠금:** 잠금이 바쁘면 최대 4분 기다리고, 그래도 바쁘면 시작하지 않습니다([업데이트 설치와 겹칠 때](2026-12-22-auto-update-design.md#동작)).
- **Windows 예약 실행:** 나머지는 `Program.Sync` 규칙을 그대로 따릅니다. 제한 시간은 55분이고, Python이 결과를 남기지 못하고 끝나면 기본 실패를 기록합니다.
- **Mac 예약 실행:** `setup_mac.scheduled` 규칙을 그대로 따릅니다.
  - 그날 실행이 이미 끝났으면 건너뜁니다.
  - 네트워크를 최대 5분 기다립니다.
  - 기다린 뒤에는 잠금 안에서 그날 실행 여부를 다시 확인합니다. 직전 실패가 `kind == "network"`이면 다시 실행합니다.

## 설치와 파일 위치

| | Windows | Mac |
|---|---|---|
| 상태 폴더 | `%LOCALAPPDATA%\garmin-box` (지금과 같음) | `~/Library/Application Support/garmin-box` (지금과 같음) |
| 예약 실행 대상 | `GarminBox.exe` 복사본 (지금과 같음) | `GarminBox` 실행 파일 복사본 |
| Python | `runtime\python\python.exe` | `runtime/python/bin/python3` |
| 수집 코드 | `runtime\app\` (지금과 같음) | `runtime/app/` (지금의 `app/`에서 옮김) |
| 여는 방법 | 시작 메뉴 바로가기 (지금과 같음) | 응용 프로그램 폴더의 `garmin-box.app` |

설정 창을 열면 작업 잠금을 잡고 `Installer.Deploy` 순서대로 준비합니다. 잠금이 바쁘면 다음 작업이 시작될 때로 미룹니다(지금 C# 동작).

1. 앱에 넣어 둔 런타임 묶음의 해시를 `runtime/payload.sha256` 표식과 비교합니다. 다르면 `runtime.new`에 풀고 `runtime`과 맞바꾼 뒤, 표식을 마지막에 씁니다.
2. 실행 파일을 위 표의 위치에 복사합니다. 앱을 옮기거나 dmg에서 바로 열어도 예약이 깨지지 않게 하려는 것입니다.
3. Windows는 시작 메뉴 바로가기를 만듭니다.
4. 지금 Mac 설치에서 넘어오는 경우를 정리합니다(이번에 새로 만드는 부분).
   - `app/` 폴더와 `~/Applications/garmin-box.command`를 지웁니다.
   - LaunchAgent(`garmin-box`)가 등록되어 있으면, 저장된 시각으로 새 실행 파일을 가리키게 다시 등록합니다.
   - 등록되어 있지 않았으면 등록하지 않습니다.

Windows 기존 사용자는 4번에 해당하는 일이 없습니다. 파일 이름과 위치, 예약 인수(`--sync --scheduled`)가 모두 그대로이기 때문입니다.

**런타임 묶음:** 두 OS 모두 tar.gz를 씁니다. Mac 런타임에는 심볼릭 링크와 실행 권한이 있어서 zip으로는 보존되지 않습니다. 압축을 푸는 데 쓸 크레이트는 `tar`와 `flate2`로 정했습니다(내 판단, 이미 의존 트리에 있으면 그 버전을 씁니다). 릴리스 빌드는 `build/out`의 묶음과 해시를 실행 파일에 넣습니다. 묶음 없이 빌드한 개발용 실행 파일은 지금 C#처럼 "이 빌드에는 Python 번들이 없습니다"를 띄우고 멈춥니다.

**업그레이드 중 겹침 방지:** 잠금 이름은 지금과 같게 둡니다. Windows는 `Local\garmin-box`, `Local\garmin-box-window` 뮤텍스이고, Mac은 상태 폴더의 `sync.lock`, `setup.lock` flock입니다. 그러면 업그레이드하는 동안 이전 버전이 예약 실행 중이어도 새 앱이 런타임을 덮어쓰지 않습니다.

## 그대로 옮기는 규칙

새로 정하는 것이 아니라 지금 코드에 있는 규칙입니다. Rust로 옮길 때 빠뜨리면 안 됩니다.

- **`run_batch.py` 실행** (`PythonRunner.cs`, `setup_mac.run`)
  - 실행 형태는 `-I -X utf8 run_batch.py --await-start <mode>`이고, 비밀값은 자식 환경 변수로만 넘깁니다.
  - 하위 프로세스를 모두 묶은 뒤에 `START`를 보냅니다. Windows는 Job(`KILL_ON_JOB_CLOSE`)으로, Mac은 새 프로세스 그룹으로 묶습니다.
  - Mac에서는 잠금 파일을 자식에게 물려줍니다. 앱이 강제 종료돼도 남은 작업이 끝날 때까지 새 동기화가 시작되지 않게 하려는 것입니다.
  - Mac 자식 환경에서는 셸에 export된 비밀값을 지웁니다(`child_env`). `umask`는 077입니다.
  - 제한 시간은 check 10분, setup 6시간, sync 55분입니다. 제한 시간이 지나거나 취소하면 프로세스 묶음 전체를 끝내고, 끝난 것을 확인한 뒤 잠금을 풉니다.
  - stdout의 JSON 이벤트(`progress`, `text`, `warning`, `mfa_required`, `check_result`, `done`, `failed`)와 종료 코드(0, 1, 3, 4)는 지금과 같습니다.
- **연결 확인** (`MainForm.OnCheck`, `setup_mac.configure`)
  - 이메일을 새로 입력하거나 바꿀 때는 비밀번호가 필요합니다.
  - 입력이 바뀌거나 창을 닫으면 확인 결과와 확인용 토큰을 버립니다.
  - 확인하는 동안 입력이 바뀌면 결과를 버립니다.
  - 이 창에서 Garmin 확인을 통과한 뒤 이메일과 비밀번호가 그대로면 `--skip-garmin`을 넘깁니다. 지금 Mac에만 있는 규칙인데(요청 제한 회피), 두 OS에 적용합니다.
- **설정 저장** (`ConfigFiles.SaveAll`)
  - 다른 Garmin 계정의 DB가 있으면 계정을 바꾸지 못하게 막고 확인용 토큰을 지웁니다.
  - 계정이 바뀌면 이전 토큰부터 지웁니다.
  - 저장 순서: `config_complete=false`, 폴더 보호, Garmin 설정, `.env`, 확인용 토큰을 운영 토큰으로 옮기기, `config_complete=true`.
  - Garmin 설정은 기존 파일의 다른 값을 보존하고, 깨진 파일은 덮어쓰지 않습니다.
  - 비밀값 파일은 권한을 제한한 임시 파일에 먼저 쓰고, 다 쓴 뒤 교체합니다(`.bak` 하나 보관).
  - 권한은 Windows에서 `SecretAcl` 규칙(현재 사용자, SYSTEM, Administrators만 허용)을, Mac에서 파일 600·폴더 700을 씁니다.
- **상태 기록** (`RecordUnreportedFailure`, `WriteFailureStatus`): Python이 결과를 남기지 못한 경우에만 앱이 기본 실패를 남깁니다. Python이 남긴 reauth와 실패 원인은 덮어쓰지 않습니다.
- **Windows 예약** (`Scheduler.cs`)
  - XML 설정: 현재 사용자, 로그인 상태에서만 실행, 놓친 실행 보충, 1시간 제한, 중복 실행 무시.
  - 등록한 뒤 다시 읽어서 설정이 맞는지 확인합니다.
  - 켜져 있는 예전 수동 작업(`run_garmin_batch*`)이 있거나, 같은 이름의 남의 작업이 있으면 등록을 멈춥니다.
  - 오늘 실행 시각이 이미 지났으면 내일부터 시작합니다.
  - COM(`windows` 크레이트)으로 등록합니다. 지금 C#과 같은 방식입니다.
- **Mac 예약** (`setup_mac.register`)
  - plist 위치는 `~/Library/LaunchAgents/garmin-box.plist`, 이름은 `garmin-box`입니다.
  - `StartCalendarInterval`과 `RunAtLoad`를 쓰고, 인수는 `--sync --scheduled`입니다.
  - bootout 뒤 bootstrap을 최대 10번 다시 시도합니다. 실패하면 plist를 지웁니다.
- **실행 전 확인** (`Paths.Preflight`)
  - Windows: 10/11 64비트인지, 비 ASCII 설치 경로가 아닌지, 설치 폴더에 쓸 수 있는지 확인합니다.
  - Mac: 설치 폴더에 쓸 수 있는지 확인합니다.

## 지우는 것과 바꾸는 것

- **지움:** `src/GarminBox/`, `src/GarminBox.Tests/`, `GarminBox.slnx`, `setup_mac.sh`, `setup_mac.py`, `tests/test_setup_mac.py`, `.gitignore`의 payload 줄
- **새로 만듦:** `desktop/` Rust 크레이트입니다.
  - 들어 있는 것: `Cargo.toml`, `rust-toolchain.toml`(1.100.0), `src/`, `tests/`
  - 저장소 최상위에 두지 않은 이유(내 판단): 최상위 `tests/`는 Python 테스트가 쓰고 있어서입니다.
  - 실행 파일 이름은 두 OS 모두 `GarminBox`입니다. Windows 예약 작업이 가리키는 이름이 바뀌지 않게 하려는 것입니다.
- **바꿈**
  - `build/release.ps1`: pwsh 7.3 이상으로 두 OS에서 돕니다. 순서는 런타임, 묶음과 해시, 묶음 검증, Python 테스트, `cargo test`, 포장입니다.
  - 결과물: Windows는 `GarminBox.exe` 하나, Mac은 `garmin-box_<버전>_aarch64.dmg`(cargo-packager, ad-hoc 서명)입니다.
  - `build/build-runtime.ps1`: OS에 맞는 python-build-standalone을 받습니다. Mac aarch64 해시는 지금 `setup_mac.sh`에 있는 값을 씁니다.
  - `tools/verify_windows_bundle.py`를 `tools/verify_bundle.py`로 바꿉니다. CLI 경로만 `sysconfig`로 고르면 Mac 묶음도 검증할 수 있습니다.
  - `build/windows-requirements.lock`: 파일 이름은 그대로 두고, 두 OS가 같이 쓴다는 주석만 고칩니다.
  - `run_garmin_batch.sh`: 설치된 `GarminBox --sync`를 실행합니다.
  - `run_batch.py`: 첫 줄 설명만 바꿉니다.
  - `tests/test_docs_and_launcher.py`
  - `README.md`, `README.en.md`
    - Mac 절을 다시 씁니다: dmg 받기, "그래도 열기"와 `xattr` 안내, 기존 터미널 설치에서 넘어오는 법.
    - 개발 절의 `dotnet test`를 `cargo test`로 바꿉니다.
  - 릴리스 파일은 지금처럼 GitHub Releases에 손으로 올립니다.

## 검증

- **Rust 단위 테스트**
  - C# 테스트와 `tests/test_setup_mac.py`가 확인하던 규칙을 옮깁니다: `.env` 읽기·쓰기, Garmin 설정 합치기, 저장 순서와 계정 변경 차단, 상태 기록, 그날 실행 여부, plist와 작업 XML, 런타임 풀기와 표식.
  - 실행 규칙은 가짜 Python 스크립트로 확인합니다: 이벤트, 인증 코드 입력, 제한 시간, 취소, 하위 프로세스 정리.
- **UI 통합 테스트(gpui-kit test):** 버튼 활성 규칙, 입력이 바뀌면 확인 결과를 버리는지, 인증 코드 창의 확인·취소·Escape, 작업 중 창 닫기를 확인합니다.
- **Python 테스트:** 지금처럼 모두 통과해야 합니다.
- **실제 확인**
  - 설정 이력이 없는 Mac과 Windows에서 첫 동기화와 gist 갱신까지 진행합니다.
  - 이 Mac(지금 터미널 설치)과 Windows PC(지금 C# 앱)에서 새 앱으로 업그레이드합니다.
  - 등록한 시각에 예약 실행이 도는지 봅니다.
  - Mac에서 받은 dmg를 처음 열 때 Gatekeeper 안내대로 열리는지 봅니다.

## 먼저 확인할 위험

계획의 첫 작업으로 아래 두 가지를 확인합니다. 결과에 따라 설계를 바꿀 수 있습니다.

- **Mac 보안 검사:** ad-hoc 서명한 앱이 직접 푼 Python 런타임으로 `psycopg`, `garmindb`, `certifi`를 쓸 때 Gatekeeper가 막지 않는지 확인합니다. launchd가 복사본 실행 파일을 실행할 때도 마찬가지입니다.
- **잠금 호환:** Rust `File::try_lock`이 Mac에서 `flock`을 써서 Python `fcntl.flock`과 서로를 막는지 확인합니다. 막지 못하면 `libc::flock`을 직접 씁니다.

**확인 결과 (2026-12-21, Apple Silicon, macOS 27.3)**

- **잠금 호환: 통과.** Rust `File::try_lock`과 Python `fcntl.flock`이 양쪽 방향으로 서로를 막습니다(`app_lock.rs` 테스트).
  - Mac에서 다른 스레드가 자식 프로세스를 띄우는 순간에는 자식이 잠금 파일을 잠시 물려받습니다. 그래서 방금 푼 잠금이 바로 다시 잡히지 않을 수 있습니다.
  - 테스트는 차례로 돌려서 피합니다. 실제 앱에서는 창 잠금이 자식에게 잠시 넘어갈 수 있지만, 창 잠금은 창이 열려 있는 동안 계속 잡혀 있으므로 영향이 없습니다.
- **ad-hoc 서명한 앱이 푼 Python: 통과 (격리 표시 없이 실행).** 포장한 `garmin-box.app`의 실행 파일로 임시 홈에 묶음을 풀었습니다.
  - `import ssl, certifi, psycopg, garmindb`가 성공했습니다.
  - 풀린 파일에는 격리 표시(`com.apple.quarantine`)가 없었습니다.
- **launchd가 복사본 실행: 통과.** 상태 폴더에 복사한 `GarminBox`를 임시 LaunchAgent로 실행했고 종료 코드는 0이었습니다.
  - 복사본은 번들 밖이라 `codesign -v`가 "invalid Info.plist"를 보고합니다.
  - 격리 표시가 없는 파일은 실행할 때 이 검사를 하지 않아 문제가 되지 않습니다.
- **브라우저로 받은 dmg를 Finder에서 처음 열기: 사용자 확인 대기.** 격리 표시를 붙인 `~/Downloads/garmin-box-확인용_0.2.0_aarch64.dmg`를 만들어 두었습니다.

## 빌더에게 맡기는 것

- 모듈 나누기: 기능별로 나눕니다(설치, 설정 파일, 실행, 잠금, 예약, 화면). 작은 앱이라 크레이트는 하나입니다.
- 갱신할 gist 파일 칸에서 `Combobox`가 목록에 없는 새 이름을 받지 못하면, `Input`과 고르기 목록을 함께 씁니다.
- 창 크기와 진행 기록 칸의 최소 높이
- 한글 글꼴, 테마, Mac 앱 메뉴(⌘Q), 앱 아이콘은 suite-desktop-rust에서 이미 해결한 방식을 따릅니다

## 제외

- Python 수집 엔진 변경
- Linux, Intel Mac
- 유료 코드 서명과 공증
- 자동 업데이트(#8)
- CI
