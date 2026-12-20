"""setup_mac.py 검사. 홈 폴더는 임시 폴더로, 외부 서비스와 launchd는 대역으로 대신한다."""
import io
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime
from pathlib import Path
from unittest import mock

if sys.platform == "win32":
    raise unittest.SkipTest("Mac 전용")

import run_batch
import setup_mac
from run_batch import Failure

EXAMPLE = json.dumps({"credentials": {"user": "", "password": ""}, "data": {"download_all_activities": 1000}})


def mode(path):
    return path.stat().st_mode & 0o777


class HomeTestCase(unittest.TestCase):
    """모든 경로를 임시 홈으로 돌린다."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        garmin = self.home / ".GarminDb"
        for module, name, value in (
                (run_batch, "GARMINDB_DIR", garmin), (run_batch, "GARMIN_CONFIG", garmin / "GarminConnectConfig.json"),
                (run_batch, "TOKEN_FILE", garmin / "garmin_tokens.json"), (run_batch, "CHECK_TOKEN", garmin / "garmin_tokens.check.json"),
                (run_batch, "ENV_FILE", self.home / ".garmin-box.env"),
                (setup_mac, "STATE", self.home / "state"), (setup_mac, "AGENT", self.home / "agents" / "garmin-box.plist"),
                (setup_mac, "LAUNCHER", self.home / "apps" / "garmin-box.command"), (setup_mac, "garmin_example", lambda: EXAMPLE)):
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        # 로컬 DB 위치는 실제 홈이 아니라 임시 홈에서 찾는다
        self.db = self.home / "HealthData" / "DBs" / "garmin_activities.db"
        patch = mock.patch.object(run_batch, "configured_db_path", lambda: self.db)
        patch.start()
        self.addCleanup(patch.stop)

    def status(self):
        return json.loads((setup_mac.STATE / "status.json").read_text(encoding="utf-8"))


def entered(**changes):
    return {"GARMIN_EMAIL": "me@example.com", "GARMIN_PASSWORD": "pw", "SUPA_DSN": "host=db password=x user=postgres",
            "GITHUB_TOKEN": "ghp_x", "GIST_ID": "https://gist.github.com/me/abcdef1", "GIST_FILENAME": "garmin-stats",
            "schedule_time": "07:30", **changes}


class SaveTests(HomeTestCase):
    def save(self, **changes):
        setup_mac.save_all(entered(**changes), "abcdef1")

    def config(self):
        return json.loads(run_batch.GARMIN_CONFIG.read_text(encoding="utf-8"))

    def test_first_save_writes_private_files_and_completes(self):
        run_batch.GARMINDB_DIR.mkdir(mode=0o755)
        run_batch.CHECK_TOKEN.write_text("new token")
        run_batch.CHECK_TOKEN.chmod(0o644)
        self.save()
        self.assertEqual(mode(run_batch.GARMINDB_DIR), 0o700)
        for path in (run_batch.GARMIN_CONFIG, run_batch.ENV_FILE, run_batch.TOKEN_FILE):
            self.assertEqual(mode(path), 0o600, path)
        self.assertEqual(run_batch.TOKEN_FILE.read_text(), "new token")
        self.assertFalse(run_batch.CHECK_TOKEN.exists())
        self.assertEqual(self.config()["credentials"]["user"], "me@example.com")
        self.assertEqual(run_batch.read_env_file(run_batch.ENV_FILE), {
            "SUPA_DSN": "host=db password=x user=postgres", "GITHUB_TOKEN": "ghp_x", "GIST_ID": "abcdef1", "GIST_FILENAME": "garmin-stats"})
        self.assertEqual(setup_mac.load_settings(), {"schedule_time": "07:30", "config_complete": True})
        run_batch.require_config_complete(setup_mac.STATE)   # run_batch.py가 보는 표시와 같다

    def test_blank_secrets_keep_saved_values_and_unknown_settings(self):
        self.save()
        run_batch.TOKEN_FILE.write_text("token")
        data = self.config()
        data["directories"] = {"base_dir": "Custom"}
        run_batch.GARMIN_CONFIG.write_text(json.dumps(data), encoding="utf-8")
        with open(run_batch.ENV_FILE, "a", encoding="utf-8") as env:
            env.write("OTHER=1\n")
        self.save(GARMIN_EMAIL="ME@example.com", GARMIN_PASSWORD="", SUPA_DSN="", GITHUB_TOKEN="")
        self.assertEqual(self.config()["directories"], {"base_dir": "Custom"})
        self.assertEqual(self.config()["credentials"]["password"], "pw")
        env = run_batch.read_env_file(run_batch.ENV_FILE)
        self.assertEqual((env["GITHUB_TOKEN"], env["OTHER"]), ("ghp_x", "1"))
        self.assertEqual(run_batch.TOKEN_FILE.read_text(), "token")   # 같은 계정이면 운영 토큰 유지

    def test_account_change_drops_old_token(self):
        self.save()
        run_batch.TOKEN_FILE.write_text("old account")
        self.save(GARMIN_EMAIL="other@example.com")
        self.assertFalse(run_batch.TOKEN_FILE.exists())

    def test_account_change_with_local_db_is_refused_without_changes(self):
        self.save()
        self.db.parent.mkdir(parents=True)
        self.db.touch()
        before = run_batch.GARMIN_CONFIG.read_bytes()
        with self.assertRaises(Failure) as caught:
            self.save(GARMIN_EMAIL="other@example.com")
        self.assertEqual(caught.exception.kind, "account")
        self.assertEqual(run_batch.GARMIN_CONFIG.read_bytes(), before)
        self.assertTrue(setup_mac.load_settings()["config_complete"])

    def test_broken_garmin_config_is_not_overwritten(self):
        run_batch.GARMINDB_DIR.mkdir()
        run_batch.GARMIN_CONFIG.write_text("{broken")
        with self.assertRaises(Failure) as caught:
            self.save()
        self.assertEqual(caught.exception.kind, "config")
        self.assertEqual(run_batch.GARMIN_CONFIG.read_text(), "{broken")

    def test_failure_midway_leaves_setup_incomplete(self):
        self.save()
        real = setup_mac.write_private

        def fail_on_env(path, text):
            if path == run_batch.ENV_FILE:
                raise OSError("disk full")
            real(path, text)
        with mock.patch.object(setup_mac, "write_private", fail_on_env), self.assertRaises(OSError):
            self.save()
        self.assertFalse(setup_mac.load_settings()["config_complete"])


class LockTests(HomeTestCase):
    def test_second_holder_is_refused_until_released(self):
        with setup_mac.lock():
            with self.assertRaises(Failure) as caught, setup_mac.lock():
                pass
            self.assertEqual(caught.exception.kind, "busy")
            with setup_mac.lock("setup.lock"):   # 이름이 다르면 별개
                pass
        with setup_mac.lock():
            pass


class RunTests(HomeTestCase):
    """run_batch.py 대역 스크립트를 실제 하위 프로세스로 실행한다."""

    def setUp(self):
        super().setUp()
        self.script = self.home / "fake_batch.py"
        patch = mock.patch.object(setup_mac, "RUN_BATCH", self.script)
        patch.start()
        self.addCleanup(patch.stop)

    def run_fake(self, code, mode="sync", **kwargs):
        self.script.write_text("import json, os, subprocess, sys, time\n"
                               "emit = lambda event, **data: print(json.dumps({'event': event, **data}), flush=True)\n" + code, encoding="utf-8")
        self.out = io.StringIO()
        with setup_mac.lock() as self.held, redirect_stdout(self.out):
            return setup_mac.run(mode, self.held, **kwargs)

    def test_collects_events_and_passes_mode(self):
        code, events = self.run_fake("print('plain')\nprint(123)\nemit('progress', message='진행')\nemit('done', args=sys.argv[1:])")
        self.assertEqual((code, events["done"]["args"]), (0, ["sync"]))
        for text in ("plain", "123", "진행"):
            self.assertIn(text, self.out.getvalue())
        _, events = self.run_fake("emit('done', args=sys.argv[1:])", prompt=False)
        self.assertEqual(events["done"]["args"], ["sync", "--no-prompt"])
        _, events = self.run_fake("emit('done', args=sys.argv[1:])", mode="check", skip_garmin=True)
        self.assertEqual(events["done"]["args"], ["check", "--skip-garmin"])

    def test_mfa_code_reaches_child(self):
        with mock.patch("builtins.input", return_value="123456"):
            _, events = self.run_fake("emit('mfa_required')\nemit('done', code=sys.stdin.readline())", mode="check")
        self.assertEqual(events["done"]["code"], "123456\n")

    def test_child_dying_before_mfa_answer_is_a_plain_failure(self):
        def answer(_):
            time.sleep(0.5)   # 그사이 자식이 끝난다
            return "123456"
        with mock.patch("builtins.input", side_effect=answer):
            code, _ = self.run_fake("emit('mfa_required')\nsys.exit(1)", mode="check")
        self.assertEqual(code, 1)

    def test_shell_secrets_do_not_override_saved_settings(self):
        shell = {"GITHUB_TOKEN": "shell", "SUPA_DSN": "shell", "GARMIN_PASSWORD": "shell"}
        with mock.patch.dict(os.environ, shell):
            _, events = self.run_fake("emit('done', env={k: os.environ.get(k) for k in ('GITHUB_TOKEN', 'SUPA_DSN', 'GARMIN_PASSWORD')})",
                                      env={"SUPA_DSN": "entered"})
        self.assertEqual(events["done"]["env"], {"GITHUB_TOKEN": None, "SUPA_DSN": "entered", "GARMIN_PASSWORD": None})

    GRANDCHILD = ("child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
                  "open(os.path.join(os.path.dirname(__file__), 'pid'), 'w').write(str(child.pid))\n")

    def assert_grandchild_gone(self):
        pid = int((self.home / "pid").read_text())
        for _ in range(50):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return
            time.sleep(0.1)
        os.kill(pid, signal.SIGKILL)
        self.fail("손자 프로세스가 남아 있습니다")

    def test_timeout_kills_whole_tree_and_records_failure(self):
        with self.assertRaises(Failure) as caught:
            self.run_fake(self.GRANDCHILD + "time.sleep(60)", timeout=1)
        self.assertEqual(caught.exception.kind, "timeout")
        self.assert_grandchild_gone()
        self.assertEqual(self.status()["result"], "failed")

    def test_timeout_interrupts_mfa_prompt(self):
        with mock.patch("builtins.input", side_effect=lambda *_: time.sleep(30)), self.assertRaises(Failure) as caught:
            self.run_fake("emit('mfa_required')\nsys.stdin.readline()", mode="check", timeout=1)
        self.assertEqual(caught.exception.kind, "timeout")
        self.assertFalse((setup_mac.STATE / "status.json").exists())   # 연결 확인은 최근 결과가 아니다

    def test_interrupt_kills_whole_tree_and_records_failure(self):
        with mock.patch("builtins.input", side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            self.run_fake(self.GRANDCHILD + "emit('mfa_required')\ntime.sleep(60)", mode="setup")
        self.assert_grandchild_gone()
        self.assertEqual((self.status()["result"], self.status()["mode"]), ("failed", "setup"))

    def test_unreported_error_exit_is_recorded_but_reported_one_is_kept(self):
        run_batch.write_status(setup_mac.STATE, "sync", "success", "이전 성공")
        code, _ = self.run_fake("sys.exit(1)")
        self.assertEqual((code, self.status()["result"]), (1, "failed"))
        path = str(setup_mac.STATE / "status.json")
        code, _ = self.run_fake(f"open({path!r}, 'w').write(json.dumps({{'result': 'reauth'}}))\nsys.exit(4)")
        self.assertEqual((code, self.status()["result"]), (4, "reauth"))

    def test_child_keeps_lock_if_parent_dies(self):
        """부모가 강제 종료돼도 남은 동기화가 끝날 때까지 새 동기화를 시작하지 않는다."""
        _, events = self.run_fake("emit('done', fds=os.listdir('/dev/fd'))")
        self.assertIn(str(self.held), events["done"]["fds"])


class ScheduleTests(HomeTestCase):
    def ran(self, now, finished=None, result="success"):
        if finished:
            status = setup_mac.STATE / "status.json"
            status.parent.mkdir(exist_ok=True)
            status.write_text(json.dumps({"finished_at": datetime.fromisoformat(finished).astimezone().isoformat(), "result": result}))
        return setup_mac.already_ran("09:10", datetime.fromisoformat(now))

    def test_runs_only_when_latest_due_time_was_missed(self):
        self.assertFalse(self.ran("2026-12-20T10:00"))                         # 기록 없음
        self.assertTrue(self.ran("2026-12-20T10:00", "2026-12-20T09:12"))
        self.assertTrue(self.ran("2026-12-20T10:00", "2026-12-20T09:12", "failed"))   # 로그인할 때마다 재시도하지 않는다
        self.assertFalse(self.ran("2026-12-20T10:00", "2026-12-19T09:12"))     # 꺼져 있어 놓침
        self.assertTrue(self.ran("2026-12-20T08:00", "2026-12-19T09:12"))      # 아직 예정 시각 전
        self.assertFalse(self.ran("2026-12-20T09:10", "2026-12-20T09:05"))     # 예정 시각 직전의 수동 동기화

    def test_future_or_broken_record_does_not_block_runs(self):
        self.assertFalse(self.ran("2026-12-20T10:00", "2027-12-20T09:12"))
        for text in ("{broken", "{}", '{"finished_at": "?"}', '{"finished_at": 1}'):
            (setup_mac.STATE / "status.json").write_text(text)
            self.assertFalse(self.ran("2026-12-20T10:00"), text)

    def test_plist_runs_installed_script_daily_and_at_login(self):
        plist = setup_mac.agent_plist("09:10")
        self.assertEqual((plist["Label"], plist["StartCalendarInterval"], plist["RunAtLoad"]),
                         ("garmin-box", {"Hour": 9, "Minute": 10}, True))
        self.assertEqual(plist["ProgramArguments"][0], sys.executable)
        self.assertEqual(plist["ProgramArguments"][-2:], [str(setup_mac.HERE / "setup_mac.py"), "--scheduled"])

    def test_scheduled_run_waits_for_network_and_never_prompts(self):
        with mock.patch.object(setup_mac, "wait_for_network") as wait, mock.patch.object(setup_mac, "run", return_value=(4, {})) as run:
            self.assertEqual(setup_mac.scheduled(), 4)
        wait.assert_called_once()
        self.assertEqual((run.call_args.args[0], run.call_args.kwargs["prompt"]), ("sync", False))

    def test_scheduled_run_does_nothing_when_already_ran(self):
        with mock.patch.object(setup_mac, "already_ran", return_value=True), \
                mock.patch.object(setup_mac, "wait_for_network") as wait, mock.patch.object(setup_mac, "run") as run:
            self.assertEqual(setup_mac.scheduled(), 0)
        wait.assert_not_called()
        run.assert_not_called()

    def test_manual_sync_during_network_wait_replaces_the_scheduled_run_unless_it_had_no_network(self):
        for result, extra, runs in (("success", {}, 0), ("reauth", {"kind": "reauth"}, 0), ("failed", {"kind": "rate_limit"}, 0),
                                    ("failed", {"kind": "network"}, 1)):   # Wi-Fi가 없어 실패한 수동 동기화 때문에 그날 실행을 빠뜨리지 않는다
            (setup_mac.STATE / "status.json").unlink(missing_ok=True)
            with mock.patch.object(setup_mac, "wait_for_network", lambda: run_batch.write_status(setup_mac.STATE, "sync", result, "", **extra)), \
                    mock.patch.object(setup_mac, "run", return_value=(0, {})) as run:
                self.assertEqual(setup_mac.scheduled(), 0)
            self.assertEqual(run.call_count, runs, (result, extra))

    def test_register_failure_is_reported(self):
        failed = mock.Mock(returncode=5, stderr="Bootstrap failed: 5")
        with mock.patch.object(setup_mac, "launchctl", return_value=failed), mock.patch("time.sleep"), \
                self.assertRaises(Failure) as caught:
            setup_mac.register("09:10")
        self.assertIn("Bootstrap failed", str(caught.exception))


GITHUB = {"ok": True, "login": "me", "gist_id": "abcdef1", "public": True, "files": ["garmin-stats", "other"], "url": "https://gist.github.com/me/abcdef1"}
CHECK_OK = {"check_result": {"garmin": {"ok": True, "name": "Me"}, "postgres": {"ok": True}, "github": GITHUB}}
CHECK_BAD = {"check_result": {**CHECK_OK["check_result"], "postgres": {"ok": False, "message": "연결 실패"}}}
DONE = {"done": {"activities": 3, "gist_url": "https://gist.github.com/abcdef1"}}


class ScreenTests(HomeTestCase):
    def drive(self, answers, secrets, results, register=None, argv=()):
        """입력과 run() 결과를 차례로 돌려주고 (종료 코드, 출력)을 받는다. 남은 입력이 있으면 실패한다."""
        answers, secrets, results = iter(answers), iter(secrets), iter(results)
        self.calls, self.skips = [], []

        def run(mode, held, env={}, prompt=True, skip_garmin=False):
            self.calls.append((mode, env, prompt))
            self.skips.append(skip_garmin)
            if mode == "check" and not skip_garmin:
                run_batch.CHECK_TOKEN.write_text("checked")
            return next(results)
        out = io.StringIO()
        with mock.patch("builtins.input", side_effect=lambda *_: next(answers)), \
                mock.patch("getpass.getpass", side_effect=lambda *_: next(secrets)), \
                mock.patch.object(setup_mac, "run", run), mock.patch.object(setup_mac, "registered", return_value=False), \
                mock.patch.object(setup_mac, "register", side_effect=register) as self.register, \
                redirect_stdout(out), redirect_stderr(out):
            code = setup_mac.main(list(argv))
        self.assertEqual([*answers, *secrets, *results], [])
        return code, out.getvalue()

    FIRST = ["me@example.com", "abcdef1", "7:30"]

    def test_first_setup_retries_failed_check_then_saves_syncs_and_schedules(self):
        code, out = self.drive([*self.FIRST, "", "", "", "", ""], ["pw ", "dsn", "token", "", " new dsn ", ""],
                               [(1, CHECK_BAD), (0, CHECK_OK), (0, DONE)])
        self.assertEqual(code, 0)
        self.assertIn("연결 실패", out)
        self.assertEqual([call[0] for call in self.calls], ["check", "check", "setup"])
        # 비운 값은 방금 입력한 값, 비밀번호의 공백은 그대로 둔다
        self.assertEqual(self.calls[1][1], {"GARMIN_EMAIL": "me@example.com", "GARMIN_PASSWORD": "pw ", "SUPA_DSN": "new dsn",
                                            "GITHUB_TOKEN": "token", "GIST_ID": "abcdef1"})
        self.assertEqual(self.calls[2][1], {})   # setup은 저장한 값을 읽는다
        self.assertEqual(run_batch.read_env_file(run_batch.ENV_FILE)["GIST_FILENAME"], "garmin-stats")
        self.assertEqual(run_batch.TOKEN_FILE.read_text(), "checked")
        self.register.assert_called_once_with("07:30")
        self.assertIn("3건", out)

    def test_passed_garmin_login_is_not_repeated_unless_its_inputs_change(self):
        garmin_bad = {"check_result": {**CHECK_OK["check_result"], "garmin": {"ok": False, "message": "로그인 실패"}}}
        blank = [""] * 3
        self.drive([*self.FIRST, *blank, *blank, *blank, *blank, "", "n"],
                   ["pw", "dsn", "token", *blank, *blank, "new pw", "", "", "pw", "", ""],
                   [(1, garmin_bad), (1, CHECK_BAD), (1, CHECK_BAD), (1, garmin_bad), (0, CHECK_OK)])
        # 실패한 로그인은 다시, 통과한 로그인은 건너뛴다. 비밀번호를 바꾸면 다시 확인하고,
        # 그 확인이 실패하면 토큰도 지워졌으므로 원래 비밀번호로 되돌려도 다시 로그인한다
        self.assertEqual(self.skips, [False, False, True, False, False])

    def test_declining_saves_nothing_and_drops_checked_token(self):
        self.drive([*self.FIRST, "", "n"], ["pw", "dsn", "token"], [(0, CHECK_OK)])
        self.assertFalse(run_batch.CHECK_TOKEN.exists() or run_batch.GARMIN_CONFIG.exists() or run_batch.ENV_FILE.exists())
        self.register.assert_not_called()

    def test_required_and_invalid_inputs_are_asked_again(self):
        self.drive(["", "me@example.com", "abcdef1", "25:00", "아홉시", "09:10", "", "n"], ["", "pw", "", "dsn", "token"], [(0, CHECK_OK)])

    def test_failed_first_sync_is_not_scheduled(self):
        code, out = self.drive([*self.FIRST, "", ""], ["pw", "dsn", "token"],
                               [(0, CHECK_OK), (1, {"failed": {"kind": "rate_limit", "message": "요청 제한"}})])
        self.assertEqual(code, 1)
        self.assertIn("요청 제한", out)
        self.register.assert_not_called()

    def test_schedule_failure_is_separate_from_sync_success(self):
        code, out = self.drive([*self.FIRST, "", ""], ["pw", "dsn", "token"], [(0, CHECK_OK), (0, DONE)],
                               register=Failure("schedule", "launchd 오류"))
        self.assertEqual(code, 1)
        self.assertIn("3건", out)
        self.assertIn("launchd 오류", out)

    def configured(self):
        run_batch.GARMINDB_DIR.mkdir(exist_ok=True)
        setup_mac.save_all(entered(), "abcdef1")

    def test_reauth_with_blank_password_uses_saved_account(self):
        self.configured()
        run_batch.write_status(setup_mac.STATE, "sync", "reauth", run_batch.REAUTH_MESSAGE)
        code, out = self.drive(["2", "", "", "", "", "", ""], ["", "", ""], [(0, CHECK_OK), (0, DONE)])
        self.assertIn("재인증", out)
        self.assertEqual(self.calls[0][1], {"GARMIN_EMAIL": "me@example.com", "GIST_ID": "abcdef1"})
        self.assertEqual(run_batch.read_env_file(run_batch.ENV_FILE)["GITHUB_TOKEN"], "ghp_x")

    def test_new_email_requires_password(self):
        self.configured()
        self.drive(["2", "other@example.com", "", "", "", "n", ""], ["", "new pw", "", ""], [(0, CHECK_OK)])
        self.assertEqual(self.calls[0][1]["GARMIN_PASSWORD"], "new pw")

    def test_menu_syncs_and_changes_schedule(self):
        self.configured()
        code, out = self.drive(["1", "3", "21:05", "9", ""], [], [(0, DONE)])
        self.assertEqual((code, self.calls), (0, [("sync", {}, True)]))
        self.register.assert_called_once_with("21:05")
        self.assertEqual(setup_mac.load_settings(), {"schedule_time": "21:05", "config_complete": True})

    def test_sync_argument_never_prompts(self):
        self.configured()
        code, out = self.drive([], [], [(4, {})], argv=["--sync"])
        self.assertEqual((code, self.calls), (4, [("sync", {}, False)]))
        self.assertIn("재인증", out)

    def test_second_window_is_refused(self):
        with setup_mac.lock("setup.lock"):
            code, out = self.drive([], [], [])
        self.assertEqual(code, 1)
        self.assertIn("열려", out)

    def test_closed_input_stops_without_traceback(self):
        with mock.patch("builtins.input", side_effect=EOFError), redirect_stdout(io.StringIO()):
            self.assertEqual(setup_mac.main([]), 130)


# curl·shasum·내려받은 Python의 대역. 첫 번째 설치는 패키지 설치 중에 두 번째 설치가 끝날 때까지 기다린다.
FAKE_CURL = """#!/bin/bash
while [[ $1 != -o ]]; do shift; done
tar -czf "$2" -C "$HOME/package" python
"""
FAKE_PYTHON = """#!/bin/bash
if [[ $* == *" install "* ]] && mkdir "$HOME/first" 2>/dev/null; then
    until [[ -e $HOME/second-done ]]; do sleep 0.05; done
fi
[[ $* != *--install* ]] || echo "${@: -1}" >> "$HOME/installed"
"""


class InstallTests(HomeTestCase):
    def test_concurrent_installs_do_not_delete_each_other(self):
        python = self.home / "package" / "python" / "bin" / "python3"
        for path, text in ((self.home / "bin" / "curl", FAKE_CURL), (self.home / "bin" / "shasum", "#!/bin/bash\necho x\n"), (python, FAKE_PYTHON)):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
            path.chmod(0o700)
        command = ["/bin/bash", str(setup_mac.HERE / "setup_mac.sh")]
        env = {"HOME": str(self.home), "PATH": f"{self.home / 'bin'}:/usr/bin:/bin:/usr/sbin:/sbin"}
        with subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True) as first:
            until = time.monotonic() + 10
            while not (self.home / "first").exists() and time.monotonic() < until:
                time.sleep(0.05)
            second = subprocess.run(command, env=env, capture_output=True, text=True, timeout=20)
            (self.home / "second-done").touch()
            error = first.communicate(timeout=20)[1]
        self.assertEqual((first.returncode, second.returncode), (0, 0), error + second.stderr)
        runtimes = (self.home / "installed").read_text().splitlines()
        self.assertEqual(len(set(runtimes)), 2)
        for runtime in runtimes:
            self.assertEqual(sorted(p.name for p in Path(runtime).iterdir()), ["marker", "python"])

    def test_install_swaps_runtime_copies_app_and_restarts_from_there(self):
        for name, text in (("runtime", "old"), ("runtime.new.abc", "new")):
            (setup_mac.STATE / name).mkdir(parents=True)
            (setup_mac.STATE / name / "marker").write_text(text)
        with mock.patch("os.execv") as execv:
            setup_mac.main(["--install", str(setup_mac.HERE), str(setup_mac.STATE / "runtime.new.abc")])
        self.assertEqual((setup_mac.STATE / "runtime" / "marker").read_text(), "new")
        self.assertEqual(sorted(p.name for p in setup_mac.STATE.iterdir()), ["app", "runtime", "sync.lock"])
        self.assertEqual(sorted(p.name for p in (setup_mac.STATE / "app").iterdir()),
                         ["run_batch.py", "schema.sql", "setup_mac.py", "sync_supa.py", "update_gist.py"])
        python = str(setup_mac.STATE / "runtime" / "python" / "bin" / "python3")
        self.assertEqual((execv.call_args.args[0], execv.call_args.args[1][-1]), (python, str(setup_mac.STATE / "app" / "setup_mac.py")))
        self.assertEqual(mode(setup_mac.LAUNCHER), 0o700)
        self.assertIn(python, setup_mac.LAUNCHER.read_text())

    def test_install_is_refused_during_sync_and_discards_its_runtime(self):
        new = setup_mac.STATE / "runtime.new.abc"
        new.mkdir(parents=True)
        with setup_mac.lock(), mock.patch("os.execv") as execv, redirect_stderr(io.StringIO()):
            self.assertEqual(setup_mac.main(["--install", str(setup_mac.HERE), str(new)]), 1)
        execv.assert_not_called()
        self.assertFalse(new.exists())


if __name__ == "__main__":
    unittest.main()
