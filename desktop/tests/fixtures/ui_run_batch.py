"""설정 창 UI 테스트용 run_batch.py 대역.

<상태>/runtime/app/run_batch.py로 복사해 쓴다. 같은 폴더의 plan.json(모드 → 동작)을 따르고, 부를 때마다 인수와
받은 비밀값을 calls.jsonl에 남긴다. 임시 홈은 <루트>/home이다(실제 홈에 쓰지 않는다).
"""
import json
import os
import sys
import time
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
STATE = HERE.parents[1]
HOME = STATE.parent / "home"


def emit(event, **fields):
    print(json.dumps({"event": event, **fields}, ensure_ascii=False), flush=True)


def status(mode, result, message, **extra):
    (STATE / "status.json").write_text(json.dumps({
        "finished_at": datetime.now().astimezone().isoformat(timespec="seconds"),
        "mode": mode, "result": result, "message": message, "warnings": [], **extra}, ensure_ascii=False))


if "--await-start" in sys.argv and sys.stdin.readline() != "START\n":
    sys.exit(3)
mode = next(arg for arg in sys.argv[1:] if arg in ("check", "setup", "sync"))
keys = ("GARMIN_EMAIL", "GARMIN_PASSWORD", "SUPA_DSN", "GITHUB_TOKEN", "GIST_ID")
with open(HERE / "calls.jsonl", "a", encoding="utf-8") as calls:
    calls.write(json.dumps({"argv": sys.argv[1:], "env": {k: os.environ[k] for k in keys if k in os.environ}}) + "\n")
behavior = json.loads((HERE / "plan.json").read_text()).get(mode, "ok")

if mode == "check":
    if behavior == "slow":
        time.sleep(1)
    skip = "--skip-garmin" in sys.argv
    garmin_fails = behavior == "garmin-fails"
    if not skip and not garmin_fails:
        (HOME / ".GarminDb").mkdir(parents=True, exist_ok=True)
        (HOME / ".GarminDb" / "garmin_tokens.check.json").write_text("{}")
    github = ({"ok": False, "message": "토큰 오류"} if behavior == "github-fails" else
              {"ok": True, "login": "me", "public": True, "files": ["other.json"], "gist_id": "abcdef1",
               "url": "https://gist.github.com/me/abcdef1"})
    garmin = ({"ok": True} if skip else {"ok": False, "message": "로그인 실패"} if garmin_fails else
              {"ok": True, "name": "Me", "db_path": str(HOME / "HealthData/DBs/garmin_activities.db")})
    emit("check_result", garmin=garmin, postgres={"ok": True}, github=github)
elif behavior in ("mfa", "mfa-hang"):
    emit("mfa_required")
    if behavior == "mfa-hang":  # 인증 코드 창이 떠 있는 동안 끝나지 않는다(취소·창 닫기 테스트)
        time.sleep(60)
    (HERE / "mfa.txt").write_text(sys.stdin.readline(), newline="")  # Windows가 \n을 \r\n으로 바꾸지 않게
    status(mode, "success", "동기화 완료", activities=3)
    emit("done", activities=3)
elif behavior == "reauth":
    status(mode, "reauth", "재인증 필요", kind="reauth")
    emit("failed", kind="reauth", message="재인증 필요")
    sys.exit(4)
else:
    emit("progress", message="수집 중")
    count = 12 if mode == "setup" else 3
    status(mode, "success", "동기화 완료", activities=count)
    emit("done", activities=count, gist_url="https://gist.github.com/me/abcdef1")
