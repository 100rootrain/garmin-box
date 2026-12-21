# garmin-box

[![README: English](https://img.shields.io/badge/README-English-blue)](README.en.md)

Garmin Connect의 운동 기록을 Supabase에 저장하고, 연간·누적 통계를 GitHub 프로필 gist에 표시합니다. Windows에서는 `GarminBox.exe` 하나로 설치, 연결 확인, 첫 동기화, 매일 자동 실행 등록까지 끝냅니다. Mac에서는 터미널에서 같은 과정을 진행합니다([Mac에서 쓰기](#mac에서-쓰기)).

> Garmin 다운로드는 일반 가정·사무실 인터넷에서 실행하세요. OCI 같은 클라우드 IP에서는 Garmin이 429로 차단할 수 있습니다.

## 준비물

- Windows 10/11 64비트 PC 또는 macOS 11 이상 Mac, 인터넷 연결. Python·Git은 설치하지 않아도 됩니다.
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
- 최근 결과가 `Garmin 재인증 필요`이면 비밀번호 칸을 비운 채 **연결 확인**을 눌러 다시 로그인합니다. 인증 코드를 요구하면 입력합니다.
- 한 Windows 사용자에서는 한 Garmin 계정만 쓸 수 있습니다. 운동 기록 DB가 있는 PC에서는 다른 Garmin 이메일로 바꿀 수 없습니다.
- Garmin에서 삭제한 활동은 Supabase와 gist 통계에 남을 수 있습니다. 이 경우 동기화 결과에 경고가 표시됩니다.

## Mac에서 쓰기

### 설치

터미널을 열고 다음을 실행합니다.

```bash
curl -fsSL https://github.com/100rootrain/garmin-box/archive/refs/heads/master.tar.gz | tar xz
./garmin-box-master/setup_mac.sh
```

1. Python 실행 환경을 `~/Library/Application Support/garmin-box`에 설치합니다. 관리자 권한은 필요 없고, 끝나면 내려받은 `garmin-box-master` 폴더는 지워도 됩니다.
2. Garmin 이메일·비밀번호, Supabase 연결 문자열, GitHub 토큰, Gist URL 또는 ID, 매일 실행 시각을 입력합니다. 비밀번호·연결 문자열·토큰은 입력해도 화면에 나타나지 않습니다.
3. 연결을 확인하고, 실패한 항목이 있으면 다시 묻습니다. 이 단계에서는 설정을 저장하거나 테이블·gist를 바꾸지 않습니다.
4. 갱신할 gist 파일을 고르고 시작하면 설정 저장 → 첫 동기화 → 매일 자동 실행 등록 순서로 진행합니다.

입력한 비밀번호와 토큰은 `~/.GarminDb/GarminConnectConfig.json`과 `~/.garmin-box.env`에 평문으로 저장됩니다. 본인 계정만 읽을 수 있게 권한을 제한하지만 암호화하지는 않습니다.

### 매일 자동 실행

- 입력한 시각에 실행합니다. Mac에 로그인되어 있을 때만 실행합니다.
- 잠자기 중이었다면 깨어난 뒤, 꺼져 있었다면 다음 로그인 뒤에 한 번 실행합니다. 전원 설정은 바꾸지 않습니다.
- 등록할 때 macOS가 백그라운드 항목이 추가됐다고 알릴 수 있습니다. **시스템 설정 → 일반 → 로그인 항목**에서 끄면 자동 실행되지 않습니다.

### 다시 열기

Finder에서 `~/Applications/garmin-box.command`를 더블클릭하면 최근 동기화 결과와 메뉴가 나옵니다.

- **1) 지금 동기화**
- **2) 설정 변경·재인증:** 비밀번호·연결 문자열·토큰을 비우면 저장된 값을 그대로 씁니다. `재인증 필요`가 표시되면 비밀번호를 비운 채 진행하고, 인증 코드를 요구하면 입력합니다.
- **3) 자동 실행 등록·시각 변경**
- **4) 자동 실행 해제**

새 버전으로 바꾸려면 설치 명령을 다시 실행합니다. 설정은 유지됩니다. 완전히 지우려면 **4) 자동 실행 해제** 뒤에 `~/Library/Application Support/garmin-box`와 `~/Applications/garmin-box.command`를 지웁니다. 저장한 비밀번호와 토큰까지 지우려면 `~/.GarminDb`와 `~/.garmin-box.env`도 지웁니다.

## 고급 설정

### 수동 실행

`run_garmin_batch.ps1`과 `run_garmin_batch_hidden.vbs`는 설치된 `%LOCALAPPDATA%\garmin-box\GarminBox.exe --sync`를 실행합니다. 프로그램을 설치하기 전에는 안내만 표시합니다.

```powershell
powershell -ExecutionPolicy Bypass -File .\run_garmin_batch.ps1
```

Mac에서는 `./run_garmin_batch.sh`가 설치된 프로그램으로 바로 동기화합니다.

### 예전 수동 예약 작업 해제

예전 안내대로 `run_garmin_batch_hidden.vbs`나 `run_garmin_batch.ps1`을 작업 스케줄러에 직접 등록했다면, 설정 시작 때 프로그램이 그 작업을 찾아 알려 주고 새 예약을 켜지 않습니다. 작업 스케줄러에서 알려 준 작업을 **사용 안 함**으로 바꾼 뒤 프로그램의 **예약 다시 등록**을 누르세요. 예전 작업은 자동으로 지우지 않습니다.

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

Windows에서는 배포와 같은 Python 런타임으로 테스트합니다. C# 테스트에는 .NET 10 SDK가 필요합니다.

```powershell
powershell -ExecutionPolicy Bypass -File build\build-runtime.ps1   # build\out\runtime 생성
$PY = (Resolve-Path build\out\runtime\python\python.exe)
& $PY -I -X utf8 -m unittest discover -s tests -t . -v
dotnet test GarminBox.slnx
powershell -ExecutionPolicy Bypass -File build\release.ps1         # 번들 검증 후 build\out\publish\GarminBox.exe
```

Mac에서는 다음으로 Python 테스트를 실행합니다. C# 테스트는 Windows에서만 실행됩니다.

```bash
python3.13 -m venv .venv
.venv/bin/pip install --no-deps -r build/windows-requirements.lock
.venv/bin/python -m unittest discover -s tests -t . -v
```

통계 내용만 확인하려면 `.venv/bin/python update_gist.py --dry-run`을 실행합니다.

시크릿, 로그, 토큰 파일은 커밋하지 마세요. 영어 안내는 [README.en.md](README.en.md)를 참고하세요.
