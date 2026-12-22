# garmin-box

[![README: English](https://img.shields.io/badge/README-English-blue)](README.en.md)

Garmin Connect의 운동 기록을 Supabase에 저장하고, 연간·누적 통계를 GitHub 프로필 gist에 표시합니다. Windows에서는 `GarminBox.exe` 하나로 설치, 연결 확인, 첫 동기화, 매일 자동 실행 등록까지 끝냅니다. Mac에서는 같은 화면의 `garmin-box` 앱을 씁니다([Mac에서 쓰기](#mac에서-쓰기)).

> Garmin 다운로드는 일반 가정·사무실 인터넷에서 실행하세요. OCI 같은 클라우드 IP에서는 Garmin이 429로 차단할 수 있습니다.

## 준비물

- Windows 10/11 64비트 PC 또는 Apple Silicon(M1 이상) Mac, 인터넷 연결. Python·Git은 설치하지 않아도 됩니다.
- Garmin Connect 이메일과 비밀번호. 2단계 인증을 쓰면 연결 확인 때 인증 코드를 입력합니다.
- Supabase 데이터베이스 연결 문자열. Supabase의 **Connect** 화면에서 **Session pooler**(포트 5432)를 고르세요. Direct connection은 IPv6 전용이라 접속되지 않을 수 있습니다. URI(`postgresql://...`)와 `host=... password=...` 형식 모두 쓸 수 있습니다. URI 형식에서는 비밀번호의 `@`, `/`, `%`를 `%40`, `%2F`, `%25`로 바꿔야 하고, `host=...` 형식에서는 그대로 씁니다. [연결 문자열 찾기](https://supabase.com/docs/guides/database/connecting-to-postgres)
- gist 권한만 있는 GitHub 토큰([만들기](https://github.com/settings/tokens/new?scopes=gist&description=garmin-box))과 통계를 표시할 gist([새 gist 만들기](https://gist.github.com/)). gist는 URL 또는 ID로 입력합니다.

아래 1~3은 Windows 안내입니다. Mac은 [Mac에서 쓰기](#mac에서-쓰기)를 보세요.

## 1. 설치하기

1. [릴리스](https://github.com/100rootrain/garmin-box/releases/latest)에서 `GarminBox.exe`를 내려받아 실행합니다. 코드 서명이 없어 SmartScreen 경고가 뜨면 **추가 정보 → 실행**을 누릅니다.
2. 프로그램이 `%LOCALAPPDATA%\garmin-box`에 자신과 Python 실행 환경을 설치하고 시작 메뉴에 `garmin-box`를 만듭니다. 관리자 권한은 필요 없습니다.
3. Garmin 이메일·비밀번호, Supabase 연결 문자열, GitHub 토큰, Gist URL 또는 ID, 매일 실행 시각을 입력합니다.
4. **연결 확인**을 누릅니다. Garmin 로그인, Supabase 접속, GitHub 토큰과 gist 소유자를 확인합니다. 이 단계에서는 테이블이나 gist를 바꾸지 않습니다.
5. 갱신할 gist 파일을 고릅니다(기본 `garmin-stats`). 화면에 gist 공개 여부와 갱신할 파일이 표시됩니다.
6. **설정 시작**을 누릅니다. 설정 저장 → Supabase 테이블 생성 → 운동 기록 업로드 → gist 갱신 → 매일 자동 실행 등록 순서로 진행합니다. 기록이 많으면 첫 동기화가 오래 걸립니다. 실패하면 그 단계에서 멈추므로, 원인을 고친 뒤 다시 누르면 됩니다.

> 현재는 사용자 이름에 한글 등 영문이 아닌 문자가 있는 Windows 계정(예: `C:\Users\홍길동`)에서는 설치할 수 없습니다. 프로그램이 시작할 때 이를 알리고 아무것도 설치하지 않습니다.

입력한 비밀번호와 토큰은 `%USERPROFILE%\.GarminDb\GarminConnectConfig.json`과 `%USERPROFILE%\.garmin-box.env`에 평문으로 저장됩니다. 현재 사용자·SYSTEM·Administrators만 읽을 수 있게 권한을 제한하지만 암호화하지는 않습니다.

## 2. 매일 자동 실행

- 작업 스케줄러에 `garmin-box` 작업이 입력한 시각으로 등록됩니다.
- Windows에 로그인되어 있을 때만 실행합니다. Windows 비밀번호는 받지 않습니다.
- PC가 꺼져 있었다면 다음 로그인 후 실행합니다. 배터리로 동작 중이어도 실행하며, 절전·전원 설정은 바꾸지 않습니다.
- 최근 기록을 받은 뒤 빠진 기록이 있으면 전체 수집으로 보충합니다. Garmin의 기록이 모두 모였을 때만 Supabase와 gist를 갱신합니다.

## 3. 다시 열기

시작 메뉴에서 `garmin-box`를 엽니다.

- 저장한 설정과 최근 동기화 결과가 표시됩니다. 저장된 비밀번호·토큰은 보이지 않으며, 칸을 비워 두면 기존 값을 그대로 씁니다.
- 설정을 바꾸려면 값을 고친 뒤 **연결 확인 → 설정 시작**을 누릅니다.
- **지금 동기화**로 바로 동기화할 수 있습니다.
- 실행 시각만 바꾸려면 **매일 실행 시각**을 고친 뒤 **자동 실행 등록**을 누릅니다. **자동 실행 해제**는 예약을 지웁니다. 화면 아래에 지금 등록된 시각이 표시됩니다.
- 최근 결과가 `Garmin 재인증 필요`이면 비밀번호 칸을 비운 채 **연결 확인**을 눌러 다시 로그인합니다. 인증 코드를 요구하면 입력합니다.
- 한 Windows 사용자에서는 한 Garmin 계정만 쓸 수 있습니다. 운동 기록 DB가 있는 PC에서는 다른 Garmin 이메일로 바꿀 수 없습니다.
- Garmin에서 삭제한 활동은 Supabase와 gist 통계에 남을 수 있습니다. 이 경우 동기화 결과에 경고가 표시됩니다.

## 4. 업데이트

- `garmin-box`를 열면 새 버전이 있는지 확인하고 뒤에서 받아 둡니다. **새 버전을 받았습니다**가 보이면 창을 닫으세요. 창이 닫힌 뒤 설치되고, 설정과 자동 실행은 그대로 유지됩니다.
- 동기화가 진행 중이면 끝난 뒤에 바꿉니다.
- 배포 키의 서명이 맞지 않는 파일은 설치하지 않습니다. 받거나 설치하지 못하면 진행 기록에 까닭을 남기고 다음에 열 때 다시 합니다.
- 매일 자동 실행은 새 버전을 확인하지 않습니다. 업데이트하려면 창을 한 번 여세요.
- 0.1.0에는 자동 업데이트가 없습니다. 새 `GarminBox.exe`를 한 번 직접 내려받아 실행하세요.

## Mac에서 쓰기

화면과 버튼은 Windows와 같습니다. Apple Silicon(M1 이상) Mac만 지원합니다.

### 설치

1. [릴리스](https://github.com/100rootrain/garmin-box/releases/latest)에서 `garmin-box_<버전>_aarch64.dmg`를 내려받아 열고, `garmin-box`를 **응용 프로그램** 폴더로 끌어 옮깁니다.
2. 응용 프로그램 폴더에서 `garmin-box`를 엽니다. 애플 개발자 서명이 없어 처음에는 열 수 없다는 안내가 뜹니다. **시스템 설정 → 개인정보 보호 및 보안**에서 **그래도 열기**를 누르고 다시 엽니다. 터미널을 쓴다면 dmg를 열기 전에 `xattr -d com.apple.quarantine ~/Downloads/garmin-box_<버전>_aarch64.dmg`를 실행해 이 과정을 건너뛸 수 있습니다.
3. 앱이 `~/Library/Application Support/garmin-box`에 자신과 Python 실행 환경을 설치합니다. 관리자 권한은 필요 없습니다.
4. 나머지는 Windows와 같습니다: 값을 입력하고 **연결 확인**, gist 파일 고르기, **설정 시작** 순서로 진행합니다([1. 설치하기](#1-설치하기)의 3~6).

입력한 비밀번호와 토큰은 `~/.GarminDb/GarminConnectConfig.json`과 `~/.garmin-box.env`에 평문으로 저장됩니다. 본인 계정만 읽을 수 있게 권한을 제한하지만 암호화하지는 않습니다.

### 매일 자동 실행

- 입력한 시각에 실행합니다. Mac에 로그인되어 있을 때만 실행합니다.
- 잠자기 중이었다면 깨어난 뒤, 꺼져 있었다면 다음 로그인 뒤에 한 번 실행합니다. 전원 설정은 바꾸지 않습니다.
- 등록할 때 macOS가 백그라운드 항목이 추가됐다고 알릴 수 있습니다. **시스템 설정 → 일반 → 로그인 항목**에서 끄면 자동 실행되지 않습니다.

### 다시 열기

응용 프로그램 폴더나 Spotlight에서 `garmin-box`를 엽니다. 쓰는 법은 [3. 다시 열기](#3-다시-열기)와 같습니다.

### 터미널 설치에서 넘어오기

예전에 터미널 명령으로 설치했다면 새 앱을 설치하고 한 번 열면 됩니다. 저장한 설정과 운동 기록은 그대로 씁니다. 앱이 `~/Applications/garmin-box.command`와 예전 수집 코드를 지우고, 자동 실행이 등록돼 있었으면 같은 시각으로 새 앱을 실행하게 다시 등록합니다.

### 업데이트와 삭제

새 버전은 Windows와 같이 창을 열었다 닫으면 설치됩니다([4. 업데이트](#4-업데이트)). dmg에서 바로 연 앱은 바꿀 수 없으니 응용 프로그램 폴더에서 여세요. 직접 바꾸려면 새 dmg의 `garmin-box`로 응용 프로그램 폴더의 앱을 바꾼 뒤 한 번 엽니다. 완전히 지우려면 앱에서 **자동 실행 해제**를 누른 뒤 응용 프로그램 폴더의 `garmin-box`와 `~/Library/Application Support/garmin-box`를 지웁니다. 저장한 비밀번호와 토큰까지 지우려면 `~/.GarminDb`와 `~/.garmin-box.env`도 지웁니다.

## 고급 설정

### 수동 실행

`run_garmin_batch.ps1`과 `run_garmin_batch_hidden.vbs`는 설치된 `%LOCALAPPDATA%\garmin-box\GarminBox.exe --sync`를 실행합니다. 프로그램을 설치하기 전에는 안내만 표시합니다.

```powershell
powershell -ExecutionPolicy Bypass -File .\run_garmin_batch.ps1
```

Mac에서는 `./run_garmin_batch.sh`가 설치된 프로그램으로 바로 동기화합니다.

### 예전 수동 예약 작업 해제

예전 안내대로 `run_garmin_batch_hidden.vbs`나 `run_garmin_batch.ps1`을 작업 스케줄러에 직접 등록했다면, 설정 시작 때 프로그램이 그 작업을 찾아 알려 주고 새 예약을 켜지 않습니다. 작업 스케줄러에서 알려 준 작업을 **사용 안 함**으로 바꾼 뒤 프로그램의 **자동 실행 등록**을 누르세요. 예전 작업은 자동으로 지우지 않습니다.

### Linux / OCI

OCI 같은 클라우드 서버에서는 Garmin 다운로드를 실행하지 마세요. 클라우드 IP가 429로 차단될 수 있습니다. Windows PC나 Mac에서 다운로드한 뒤, `garmin_activities.db`를 서버의 `$HOME/HealthData/DBs/garmin_activities.db`로 복사합니다. 다른 위치를 쓰면 서버의 `$HOME/.garmin-box.env`에 `GARMIN_SQLITE=/실제/경로/garmin_activities.db`를 추가하세요. 서버의 같은 파일에는 `SUPA_DSN`, `GITHUB_TOKEN`, `GIST_ID`도 설정합니다.

```bash
python3 -m venv .venv
.venv/bin/pip install -r requirements.txt
set -a
source "$HOME/.garmin-box.env"
set +a
.venv/bin/python sync_supa.py
.venv/bin/python update_gist.py
```

### 개발

설정 앱(Rust)은 `desktop/`에 있습니다. Windows나 Apple Silicon Mac에서 PowerShell 7.3 이상(`pwsh`)과 [Rust](https://rustup.rs/)가 필요합니다. Rust 버전은 `desktop/rust-toolchain.toml`이 정합니다. Mac 포장에는 `cargo install cargo-packager --locked`도 필요합니다.

```bash
pwsh build/build-runtime.ps1   # 배포용 Python 런타임과 앱에 넣을 묶음(build/out) 생성
cd desktop && cargo test       # 테스트용 Python: GARMIN_BOX_TEST_PYTHON (기본 python3)
pwsh build/release.ps1         # 묶음 검증·전체 테스트 뒤 build/out/publish에 GarminBox.exe 또는 dmg
```

Windows에서 `cargo test`를 실행할 때는 `$env:GARMIN_BOX_TEST_PYTHON = (Resolve-Path build\out\runtime\python\python.exe)`로 배포용 Python을 지정하세요.

Python 테스트는 다음으로 실행합니다.

```bash
python3.13 -m venv .venv
.venv/bin/pip install --no-deps -r build/windows-requirements.lock
.venv/bin/python -m unittest discover -s tests -t . -v
```

통계 내용만 확인하려면 `.venv/bin/python update_gist.py --dry-run`을 실행합니다.

### 릴리스

Windows PC와 Apple Silicon Mac에서 한 번씩 돌립니다. 두 PC 모두 `gh` 로그인과 `cargo install cargo-packager --locked`가 필요합니다.

1. `desktop/Cargo.toml`의 `version`을 올리고 `cargo check`로 `Cargo.lock`을 맞춘 뒤 함께 커밋해 푸시합니다. 깔린 앱은 더 높은 버전만 받습니다.
2. 한 PC에서 `pwsh build/release.ps1 -Publish`를 실행합니다. 빌드와 전체 테스트 뒤 업데이트 파일에 서명하고, `latest.json`과 함께 GitHub 초안에 올립니다. 초안은 깔린 앱에 보이지 않습니다.
3. 초안에서 릴리스 노트를 씁니다. 첫 줄의 `<!-- commit: ... -->`는 두 PC가 같은 소스로 빌드했는지 확인하는 표시이니 지우지 마세요.
4. 다른 PC에서 같은 커밋을 받아 같은 명령을 실행합니다. 두 플랫폼 파일이 모두 맞으면 공개하고 최신으로 표시합니다. 두 PC에서 동시에 돌리지 마세요.

`latest.json`은 스크립트가 만듭니다. 앱은 최신 릴리스의 이 파일에서 버전과 플랫폼별 주소·서명을 읽습니다. 공개한 버전의 파일은 바꾸지 말고 버전을 올려 다시 릴리스하세요.

**서명 키:** 비밀 키는 `~/.garmin-box-release/updater.key`(Windows는 `%USERPROFILE%\.garmin-box-release\updater.key`)에 두며, 다른 PC에도 같은 파일을 옮겨 둡니다. 공개 키는 `desktop/src/update.rs`의 `PUBLIC_KEY`입니다. 키는 `cargo packager signer generate --path ~/.garmin-box-release/updater.key`로 만들었습니다. 키와 비밀번호를 따로 백업하세요. 잃으면 이미 깔린 앱은 자동 업데이트를 받지 못하고, 사용자가 새 앱을 직접 받아야 합니다. 비밀 키는 커밋하지 않습니다.

시크릿, 로그, 토큰 파일은 커밋하지 마세요. 영어 안내는 [README.en.md](README.en.md)를 참고하세요.
