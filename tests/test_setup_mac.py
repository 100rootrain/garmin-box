"""setup_mac.py 검사. 홈 폴더는 임시 폴더로, 외부 서비스와 launchd는 대역으로 대신한다."""
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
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


if __name__ == "__main__":
    unittest.main()
