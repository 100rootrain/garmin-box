#!/usr/bin/env python3
"""Mac에서 GarminBox.exe의 역할(설정 입력·저장, 동기화, 매일 자동 실행)을 터미널과 launchd로 한다.

setup_mac.sh가 설치하고 실행한다. 수집은 run_batch.py를 하위 프로세스로 실행한다.
인자: 없음(첫 설정 또는 메뉴) / --sync(수동 동기화) / --scheduled(launchd) / --install <소스 폴더>(setup_mac.sh 전용)
"""
import fcntl
import json
import os
import sysconfig
from contextlib import contextmanager
from pathlib import Path

import run_batch
from run_batch import Failure

STATE = run_batch.state_directory()
AGENT = Path.home() / "Library" / "LaunchAgents" / "garmin-box.plist"
LAUNCHER = Path.home() / "Applications" / "garmin-box.command"


@contextmanager
def lock(name="sync.lock", message="다른 작업(동기화 또는 설정)이 진행 중입니다. 끝난 뒤 다시 시도하세요."):
    """설정 저장·동기화·예약 실행·파일 배치를 직렬화한다. 프로세스가 죽으면 OS가 푼다."""
    STATE.mkdir(parents=True, exist_ok=True)
    with open(STATE / name, "w") as file:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Failure("busy", message) from None
        yield file.fileno()


def write_private(path, text):
    """내용을 쓰기 전에 본인만 읽을 수 있는 임시 파일을 만들고, 완성한 뒤 교체한다."""
    temp = path.with_name(path.name + ".tmp")
    temp.unlink(missing_ok=True)
    with open(os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w", encoding="utf-8") as file:
        file.write(text)
    os.replace(temp, path)


def protect_garmin_dir():
    run_batch.GARMINDB_DIR.mkdir(parents=True, exist_ok=True)
    run_batch.GARMINDB_DIR.chmod(0o700)
    for path in run_batch.GARMINDB_DIR.iterdir():
        if path.is_file():
            path.chmod(0o600)


def read_json(path):
    """없거나 깨졌으면 빈 dict."""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def load_settings():
    return {"schedule_time": "09:10", "config_complete": False, **read_json(STATE / "settings.json")}


def save_settings(**changes):
    STATE.mkdir(parents=True, exist_ok=True)
    write_private(STATE / "settings.json", json.dumps({**load_settings(), **changes}, indent=2))


def garmin_example():
    path = Path(sysconfig.get_path("purelib")) / "garmindb" / "GarminConnectConfig.json.example"
    return path.read_text(encoding="utf-8")


def merge_garmin_config(email, password):
    """기존 파일의 다른 설정은 보존하고, 깨진 파일은 덮어쓰지 않는다. 비밀번호가 비면 기존 값을 쓴다."""
    path = run_batch.GARMIN_CONFIG
    try:
        data = json.loads(path.read_text(encoding="utf-8") if path.exists() else garmin_example())
        credentials = data.setdefault("credentials", {})
        credentials["user"] = email
        if password:
            credentials.update(password=password, secure_password=False, password_file=None)
    except (ValueError, TypeError, AttributeError):
        raise Failure("config", f"Garmin 설정 파일을 읽지 못해 저장하지 않았습니다: {path}") from None
    return json.dumps(data, indent=4, ensure_ascii=False)


def save_all(entered, gist_id):
    """잠금을 잡은 상태에서 호출한다. 순서와 이유는 ConfigFiles.SaveAll과 같다: 중간에 실패하면 미완료로 남아 동기화가 막힌다."""
    email = entered["GARMIN_EMAIL"]
    garmin = merge_garmin_config(email, entered["GARMIN_PASSWORD"])
    run_batch.refuse_account_change(email)   # 연결 확인 뒤 다른 동기화가 DB를 만들었을 수 있어 다시 확인한다
    env = run_batch.read_env_file(run_batch.ENV_FILE)
    env.update({key: entered[key] for key in ("SUPA_DSN", "GITHUB_TOKEN") if entered[key]},
               GIST_ID=gist_id, GIST_FILENAME=entered["GIST_FILENAME"])
    if (run_batch.saved_email() or "").lower() != email.lower():
        run_batch.TOKEN_FILE.unlink(missing_ok=True)   # 새 이메일을 쓰기 전에 이전 계정 토큰부터 지운다
    save_settings(schedule_time=entered["schedule_time"], config_complete=False)
    protect_garmin_dir()
    write_private(run_batch.GARMIN_CONFIG, garmin)
    write_private(run_batch.ENV_FILE, "".join(f"{key}={value}\n" for key, value in env.items()))
    if run_batch.CHECK_TOKEN.exists():
        os.replace(run_batch.CHECK_TOKEN, run_batch.TOKEN_FILE)
    save_settings(config_complete=True)
