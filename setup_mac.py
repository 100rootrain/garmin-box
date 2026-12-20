#!/usr/bin/env python3
"""Mac에서 GarminBox.exe의 역할(설정 입력·저장, 동기화, 매일 자동 실행)을 터미널과 launchd로 한다.

setup_mac.sh가 설치하고 실행한다. 수집은 run_batch.py를 하위 프로세스로 실행한다.
인자: 없음(첫 설정 또는 메뉴) / --sync(수동 동기화) / --scheduled(launchd) / --install <소스 폴더> [새 런타임](setup_mac.sh 전용)
"""
import argparse
import fcntl
import getpass
import json
import os
import plistlib
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import sysconfig
import time
from contextlib import contextmanager, suppress
from datetime import datetime, timedelta
from pathlib import Path

import run_batch
from run_batch import Failure

HERE = Path(__file__).resolve().parent
RUN_BATCH = HERE / "run_batch.py"
STATE = run_batch.state_directory()
AGENT = Path.home() / "Library" / "LaunchAgents" / "garmin-box.plist"
LAUNCHER = Path.home() / "Applications" / "garmin-box.command"
REAUTH = "Garmin 재인증이 필요합니다. garmin-box를 열어 '2) 설정 변경·재인증'을 고르고 비밀번호는 비워 두세요."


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


TIMEOUT = {"check": 10 * 60, "setup": 6 * 60 * 60, "sync": 55 * 60}


def child_env(entered):
    """셸에 export된 GITHUB_TOKEN 등이 저장한 값을 덮어쓰지 않게 지우고, 방금 입력한 값만 넘긴다."""
    mine = (*run_batch.ENV_KEYS, "GARMIN_EMAIL", "GARMIN_PASSWORD", "GARMINTOKENS")
    return {**{key: value for key, value in os.environ.items() if key not in mine}, **entered}


def on_alarm(*_):
    raise TimeoutError


def show_event(event, result, stdin):
    name = event.get("event")
    if name in ("check_result", "done", "failed"):
        result[name] = event
    elif name == "progress":
        print(event["message"], flush=True)
    elif name == "warning":
        print(f"경고: {event['message']}", flush=True)
    elif name == "mfa_required":
        code = input("Garmin이 보낸 인증 코드: ")
        with suppress(BrokenPipeError):   # 버퍼를 거치지 않아야 자식이 먼저 끝났을 때 닫으면서 다시 실패하지 않는다
            os.write(stdin.fileno(), (code.strip() + "\n").encode())


def run(mode, lock_fd, env={}, prompt=True, skip_garmin=False, timeout=None):
    """잠금을 잡은 상태에서 run_batch.py를 실행해 (종료 코드, 이벤트 이름별 마지막 이벤트)를 돌려준다.

    새 세션으로 실행해, 시간 초과·Control+C·터미널 닫기 때 GarminDB CLI 같은 손자 프로세스까지 한 번에 끝낸다.
    잠금 fd를 물려줘서 이 프로세스가 강제 종료돼도 남은 작업이 끝날 때까지 새 동기화가 시작되지 않는다.
    """
    status = STATE / "status.json"
    before = status.stat().st_mtime_ns if status.exists() else None
    result = {}
    args = [sys.executable, "-I", "-X", "utf8", str(RUN_BATCH), mode,
            *([] if prompt else ["--no-prompt"]), *(["--skip-garmin"] if skip_garmin else [])]
    with subprocess.Popen(args, env=child_env(env), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8",
                          errors="replace", start_new_session=True, pass_fds=(lock_fd,)) as process:
        signal.signal(signal.SIGALRM, on_alarm)   # 인증 코드 입력을 기다리는 중에도 끊긴다
        signal.alarm(timeout or TIMEOUT[mode])
        try:
            for line in process.stdout:
                try:
                    event = json.loads(line)
                except ValueError:
                    event = None
                if isinstance(event, dict):
                    show_event(event, result, process.stdin)
                else:
                    print(line, end="", flush=True)
            code = process.wait()
        except BaseException as error:
            with suppress(ProcessLookupError, PermissionError):   # 이미 끝난 그룹이면 macOS는 EPERM도 낸다
                os.killpg(process.pid, signal.SIGKILL)
            message = "제한 시간 안에 끝나지 않아 중단했습니다." if isinstance(error, TimeoutError) else "작업이 도중에 중단됐습니다."
            if mode != "check":
                run_batch.write_status(STATE, mode, "failed", message)
            if isinstance(error, TimeoutError):
                raise Failure("timeout", message) from None
            raise
        finally:
            signal.alarm(0)
    if code != 0 and mode != "check" and (status.stat().st_mtime_ns if status.exists() else None) == before:
        run_batch.write_status(STATE, mode, "failed", f"결과를 남기지 못하고 종료됐습니다(종료 코드 {code}). 다시 시도하세요.")
    return code, result


# 시스템·사용자 Python 설정의 영향은 막되(-E -s), 같은 폴더의 run_batch.py는 import할 수 있게 -I는 쓰지 않는다
COMMAND = [sys.executable, "-E", "-s", "-X", "utf8", str(HERE / "setup_mac.py")]
LABEL = "garmin-box"


def already_ran(at, now):
    """가장 최근 예정 시각 뒤에 끝난 실행(성공·실패 무관)이 있는지. now는 시간대 없는 현지 시각이다."""
    hour, minute = map(int, at.split(":"))
    due = now.replace(hour=hour, minute=minute, second=0, microsecond=0)
    if due > now:
        due -= timedelta(days=1)
    try:
        finished = datetime.fromisoformat(read_json(STATE / "status.json")["finished_at"]).astimezone().replace(tzinfo=None)
    except (KeyError, TypeError, ValueError):
        return False
    return due <= finished <= now


def wait_for_network():
    """잠자기에서 깨어나거나 로그인한 직후에는 Wi-Fi가 아직 없다. 최대 5분 기다리고, 그래도 없으면 실행해 실패를 기록한다."""
    until = time.monotonic() + 5 * 60
    while time.monotonic() < until:
        try:
            socket.create_connection(("api.github.com", 443), timeout=5).close()
            return
        except OSError:
            time.sleep(5)


def scheduled():
    """launchd가 정해진 시각과 로그인 때 실행한다. 꺼져 있어 놓친 실행만 로그인 때 보충한다."""
    if already_ran(load_settings()["schedule_time"], datetime.now()):
        return 0
    wait_for_network()
    with lock() as held:
        # 기다리는 동안 수동 동기화가 성공했으면 끝낸다. 실패했으면(Wi-Fi 없음 등) 그날 실행을 빠뜨리지 않게 이어서 실행한다
        if read_json(STATE / "status.json").get("result") == "success" and already_ran(load_settings()["schedule_time"], datetime.now()):
            return 0
        return run("sync", held, prompt=False)[0]


def agent_plist(at):
    hour, minute = map(int, at.split(":"))
    return {"Label": LABEL, "ProgramArguments": [*COMMAND, "--scheduled"],
            "StartCalendarInterval": {"Hour": hour, "Minute": minute}, "RunAtLoad": True}


def launchctl(*args):
    return subprocess.run(["/bin/launchctl", *args], capture_output=True, text=True)


def registered():
    return launchctl("print", f"gui/{os.getuid()}/{LABEL}").returncode == 0


def unregister():
    launchctl("bootout", f"gui/{os.getuid()}/{LABEL}")   # 등록돼 있지 않으면 실패하지만 괜찮다
    AGENT.unlink(missing_ok=True)


def register(at):
    unregister()   # 이미 등록된 이름은 bootstrap이 거부한다
    AGENT.parent.mkdir(parents=True, exist_ok=True)
    AGENT.write_bytes(plistlib.dumps(agent_plist(at)))
    for _ in range(10):   # bootout이 끝나기 전이면 잠시 실패한다
        done = launchctl("bootstrap", f"gui/{os.getuid()}", str(AGENT))
        if done.returncode == 0:
            return
        time.sleep(0.5)
    AGENT.unlink(missing_ok=True)   # 실패로 알렸는데 다음 로그인 때 등록되지 않게
    raise Failure("schedule", f"자동 실행을 등록하지 못했습니다: {done.stderr.strip()}")


def ask(label, default=""):
    while True:
        if answer := input(f"{label} [{default}]: " if default else f"{label}: ").strip() or default:
            return answer


def ask_secret(label, hint=""):
    """hint가 있으면 비워 둘 수 있다(빈 문자열을 돌려준다)."""
    while True:
        answer = getpass.getpass(f"{label} (표시 안 됨{', ' + hint if hint else ''}): ")
        if answer.strip() or hint:
            return answer


def ask_time(default):
    while True:
        try:
            return datetime.strptime(ask("매일 실행 시각 (24시간제)", default), "%H:%M").strftime("%H:%M")
        except ValueError:
            print("09:10처럼 입력하세요.")


def collect(entered):
    """entered를 채운다. 다시 물을 때 비우면 방금 입력한 값을, 처음부터 비우면 저장된 값을 쓴다(빈 문자열로 남긴다)."""
    saved = run_batch.read_env_file(run_batch.ENV_FILE)
    saved_email = run_batch.saved_email() or ""
    entered["GARMIN_EMAIL"] = ask("Garmin 이메일", entered.get("GARMIN_EMAIL") or saved_email)
    same_account = entered["GARMIN_EMAIL"].lower() == saved_email.lower()   # 새 이메일이면 비밀번호도 있어야 한다
    for key, label, is_saved in (("GARMIN_PASSWORD", "Garmin 비밀번호", same_account),
                                 ("SUPA_DSN", "Supabase 연결 문자열", saved.get("SUPA_DSN")),
                                 ("GITHUB_TOKEN", "GitHub 토큰", saved.get("GITHUB_TOKEN"))):
        before = entered.get(key, "")
        answer = ask_secret(label, "비우면 방금 입력한 값" if before else "비우면 저장된 값" if is_saved else "")
        entered[key] = (answer if key == "GARMIN_PASSWORD" else answer.strip()) or before
    entered["GIST_ID"] = ask("Gist URL 또는 ID", entered.get("GIST_ID") or saved.get("GIST_ID", ""))
    entered["schedule_time"] = ask_time(entered.get("schedule_time") or load_settings()["schedule_time"])


def show_check(result):
    """연결 확인 결과를 보여 주고, 모두 통과했으면 GitHub 결과를 돌려준다."""
    found = result.get("check_result")
    if not found:
        print(f"✗ {result.get('failed', {}).get('message', '연결 확인을 마치지 못했습니다.')}")
        return None
    for key, label in (("garmin", "Garmin"), ("postgres", "Supabase"), ("github", "GitHub")):
        item = found[key]
        print(f"✓ {label}: 연결됨" if item["ok"] else f"✗ {label}: {item['message']}")
    return found["github"] if all(found[key]["ok"] for key in ("garmin", "postgres", "github")) else None


def report(code, result):
    if code == run_batch.EXIT_OK:
        done = result.get("done", {})
        print(f"✓ 동기화 완료 · {done.get('activities')}건 · {done.get('gist_url')}")
    elif code == run_batch.EXIT_REAUTH:
        print(f"✗ {REAUTH}")
    else:
        print(f"✗ {result.get('failed', {}).get('message', f'작업이 실패했습니다(종료 코드 {code}).')}")
    return code


def configure():
    """입력 → 연결 확인 → 저장 → 첫 동기화 → 예약. 연결 확인을 통과하기 전에는 설정을 저장하지 않는다."""
    entered = {}
    verified = None   # Garmin 로그인을 통과한 이메일·비밀번호. 다른 항목만 고칠 때 다시 로그인하지 않는다(요청 제한)
    try:
        while True:
            collect(entered)
            login = entered["GARMIN_EMAIL"], entered["GARMIN_PASSWORD"]
            print("\n연결을 확인하는 중입니다.")
            with lock() as held:
                protect_garmin_dir()   # 확인 중 받는 토큰도 보호
                keys = ("GARMIN_EMAIL", "GARMIN_PASSWORD", "SUPA_DSN", "GITHUB_TOKEN", "GIST_ID")
                _, result = run("check", held, env={key: entered[key] for key in keys if entered[key]}, skip_garmin=login == verified)
            verified = login if result.get("check_result", {}).get("garmin", {}).get("ok") else None
            if github := show_check(result):
                break
            print("\n실패한 항목을 고쳐 다시 입력하세요. 그만두려면 Control+C를 누르세요.")
        saved_file = run_batch.read_env_file(run_batch.ENV_FILE).get("GIST_FILENAME")
        print(f"\n{github['login']}의 {'공개' if github['public'] else '비공개'} gist · 현재 파일: {', '.join(github['files'])}")
        entered["GIST_FILENAME"] = ask("갱신할 gist 파일", saved_file or "garmin-stats")
        if input("설정을 저장하고 첫 동기화를 시작할까요? [Y/n]: ").strip().lower() in ("n", "no"):
            print("저장하지 않았습니다.")
            return 1
        with lock() as held:
            save_all(entered, github["gist_id"])
            print("\n첫 동기화를 시작합니다. 기록이 많으면 오래 걸릴 수 있습니다.")
            code = report(*run("setup", held))
    finally:
        run_batch.CHECK_TOKEN.unlink(missing_ok=True)   # 저장하지 않은 확인 결과는 버린다
    if code != run_batch.EXIT_OK:
        print("설정은 저장했습니다. 원인을 고친 뒤 garmin-box를 다시 열어 '2) 설정 변경·재인증'을 진행하세요.")
        return code
    return enable_schedule()


def enable_schedule():
    at = load_settings()["schedule_time"]
    try:
        register(at)
    except (Failure, OSError) as error:
        print(f"✗ {error}\n동기화 설정은 그대로입니다. garmin-box를 다시 열어 '3) 자동 실행 등록'을 고르세요.")
        return 1
    print(f"✓ 매일 {at} 자동 실행 등록 (로그인되어 있을 때 실행)")
    return 0


def sync_now(prompt=True):
    with lock() as held:
        return report(*run("sync", held, prompt=prompt))


def show_summary():
    print("\ngarmin-box")
    status = read_json(STATE / "status.json")
    if status:
        label = {"success": "성공", "reauth": "재인증 필요"}.get(status.get("result"), "실패")
        count = f" · {status['activities']}건" if "activities" in status else ""
        print(f"최근 동기화({status.get('finished_at')}): {label}{count}")
        if label != "성공":
            print(f"  {REAUTH if status.get('result') == 'reauth' else status.get('message')}")
        for warning in status.get("warnings", []):
            print(f"  경고: {warning}")
    print(f"자동 실행: {'매일 ' + load_settings()['schedule_time'] if registered() else '등록되어 있지 않음'}")


def menu():
    if not load_settings()["config_complete"]:
        return configure()
    while True:
        show_summary()
        print("\n1) 지금 동기화\n2) 설정 변경·재인증\n3) 자동 실행 등록·시각 변경\n4) 자동 실행 해제")
        choice = input("번호 (종료하려면 Enter): ").strip()
        try:
            if not choice:
                return 0
            elif choice == "1":
                sync_now()
            elif choice == "2":
                configure()
            elif choice == "3":
                save_settings(schedule_time=ask_time(load_settings()["schedule_time"]))
                enable_schedule()
            elif choice == "4":
                unregister()
                print("✓ 자동 실행을 해제했습니다.")
        except (Failure, OSError) as error:
            print(f"✗ {error}")


def install(source, new=None):
    """setup_mac.sh가 준비한 새 런타임(있으면)과 앱 파일을 배치하고, 설치된 위치에서 다시 실행한다."""
    runtime, old, app = (STATE / name for name in ("runtime", "runtime.old", "app"))
    try:
        with lock():   # 동기화 중인 파일을 바꾸지 않는다
            if new:
                shutil.rmtree(old, ignore_errors=True)
                if runtime.exists():
                    runtime.rename(old)
                new.rename(runtime)
                shutil.rmtree(old, ignore_errors=True)
            app.mkdir(exist_ok=True)
            for name in ("setup_mac.py", "run_batch.py", "sync_supa.py", "update_gist.py", "schema.sql"):
                shutil.copy(source / name, app / name)
            command = [str(runtime / "python" / "bin" / "python3"), *COMMAND[1:-1], str(app / "setup_mac.py")]
            LAUNCHER.parent.mkdir(parents=True, exist_ok=True)
            write_private(LAUNCHER, f"#!/bin/bash\nexec {shlex.join(command)}\n")
            LAUNCHER.chmod(0o700)
    finally:
        if new:
            shutil.rmtree(new, ignore_errors=True)   # 배치하지 못한 런타임을 남기지 않는다. 배치했으면 이 경로는 이미 없다
    os.execv(command[0], command)


def main(argv=None):
    parser = argparse.ArgumentParser()
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--sync", action="store_true")
    modes.add_argument("--scheduled", action="store_true")
    modes.add_argument("--install", type=Path, nargs="+")
    args = parser.parse_args(argv)
    os.umask(0o077)   # GarminDB가 새로 쓰는 토큰·기록·로그도 본인만 읽는다
    for number in (signal.SIGTERM, signal.SIGHUP):   # 로그아웃·터미널 닫기: run()이 하위 프로세스를 정리하고 끝낸다
        signal.signal(number, lambda received, _: sys.exit(128 + received))
    try:
        if args.install:
            return install(*args.install)
        if args.scheduled:
            return scheduled()
        if args.sync:
            return sync_now(prompt=False)
        # 창마다 확인한 토큰이 같은 확인용 파일을 덮어쓰지 않게 설정 화면은 하나만 연다
        with lock("setup.lock", "garmin-box 설정이 다른 창에서 이미 열려 있습니다."):
            return menu()
    except (Failure, OSError) as error:
        print(f"✗ {error}", file=sys.stderr)
        return 1
    except (KeyboardInterrupt, EOFError):
        print("\n중단했습니다.")
        return 130


if __name__ == "__main__":
    sys.exit(main())
