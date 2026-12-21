"""run_batch.py 대역. 환경 변수 FAKE_BEHAVIOR에 따라 이벤트를 출력한다 (desktop 테스트 전용)."""
import json
import os
import subprocess
import sys
import time


def emit(event, **fields):
    print(json.dumps({"event": event, **fields}, ensure_ascii=False), flush=True)


if "--await-start" in sys.argv and sys.stdin.readline() != "START\n":
    sys.exit(3)
behavior = os.environ.get("FAKE_BEHAVIOR", "")
if behavior == "args":
    emit("progress", message=" ".join(sys.argv[1:]))
    print("plain text line", flush=True)
    emit("warning", message="조심")
    emit("done", activities=3)
elif behavior == "mfa":
    emit("mfa_required")
    emit("progress", message="code=" + sys.stdin.readline().rstrip("\n"))
elif behavior == "die-before-mfa":
    emit("mfa_required")
    sys.exit(1)
elif behavior == "mfa-wait":
    emit("mfa_required")
    time.sleep(60)
elif behavior == "grandchild":
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
    emit("progress", message=f"pid={child.pid}")
    time.sleep(60)
elif behavior == "chatty":
    while True:
        print("still working", flush=True)
        time.sleep(0.01)
elif behavior == "close-stdout":
    os.close(1)
    time.sleep(15)
elif behavior == "exit-without-status":
    sys.exit(2)
elif behavior == "reauth":
    with open(os.environ["FAKE_STATUS"], "w", encoding="utf-8") as file:
        json.dump({"result": "reauth", "message": "재인증"}, file)
    emit("failed", kind="reauth", message="재인증")
    sys.exit(4)
elif behavior == "report-lock-fd":
    try:
        os.fstat(int(os.environ["FAKE_LOCK_FD"]))
        emit("progress", message="lock-open")
    except OSError:
        emit("progress", message="lock-closed")
elif behavior == "check":
    emit("check_result", garmin={"ok": True, "name": "Me", "db_path": "/no/db"}, postgres={"ok": True},
         github={"ok": True, "login": "me", "public": True, "files": ["garmin-stats"], "gist_id": "abcdef1", "url": "https://gist.github.com/me/abcdef1"})
    sys.exit(0)
