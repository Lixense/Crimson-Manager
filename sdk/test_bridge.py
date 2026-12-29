"""Exercise the embedded companion in a child, with an offline SDK stand-in."""

from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

import bridge


# Keep stdin open during a simulated manual browser close. Test both Python
# writes and native output so SDK diagnostics can never become protocol lines.
FIXTURE = r"""
import atexit, asyncio, builtins, contextlib, importlib.metadata, os, pathlib, sys, types
profiles = pathlib.Path(sys.argv[2])
expected = os.environ.get("CRIMSON_LICENSE_KEY")
original_import = builtins.__import__

def checked_import(name, *args, **kwargs):
    if name.split('.')[0] in ('crimson', 'crimsonbrowser', 'playwright'):
        assert not os.environ.get("FIXTURE_REJECT_IMPORT")
        assert "CRIMSON_LICENSE_KEY" not in os.environ
        assert "CRIMSON_MANAGER_OPERATION" not in os.environ
    return original_import(name, *args, **kwargs)

builtins.__import__ = checked_import
sys.stdout.reconfigure(encoding="cp1252", errors="strict")
locked = set()
windows = set()
driver = None
starts = 0

@contextlib.contextmanager
def lock(profile_id, path):
    assert path == profiles / profile_id / 'profile.lock'
    if profile_id in locked:
        raise FileExistsError
    locked.add(profile_id)
    try:
        yield
    finally:
        assert profile_id not in windows
        locked.remove(profile_id)

class Driver:
    async def start(self):
        global driver, starts
        starts += 1
        assert driver is None and starts == 1
        driver = self
        return self

    async def stop(self):
        global driver
        assert driver is self
        windows.clear()
        driver = None

sys.modules['playwright.async_api'] = types.SimpleNamespace(async_playwright=Driver)

class Context:
    def __init__(self, *, user_data_dir, persistent_context, headless, locale, license_key, license_url):
        assert expected and license_key == expected and license_url == 'https://example.invalid'
        directory = pathlib.Path(user_data_dir)
        assert directory.is_dir() and directory.parent.parent == profiles
        assert directory.name == 'user_data' and persistent_context is True
        assert headless is (locale != 'de-DE')
        self.locale = locale

        self.profile = directory.parent.name
        self.closed = False
        self.handlers = []

    async def open(self):
        assert self.profile in locked and self.profile not in windows
        print('private SDK output')
        os.write(1, b'private native output')
        os.write(2, b'private diagnostics')
        if self.locale == 'it-IT':
            raise RuntimeError('private exception')
        if self.locale in ('es-ES','en-GB'):
            e=RuntimeError('private response')
            e.code='seat_limit_reached'
            e.details={'error': 'seat_churn_limit_reached' if self.locale=='es-ES' else 'seat_limit_reached',
                       'private':'must not be returned'}
            raise e
        windows.add(self.profile)
        if self.locale == 'nl-NL':
            await self.close()
        return self

    def is_closed(self):
        return self.closed

    async def close(self):
        if self.closed:
            return
        assert self.profile in locked
        if self.locale == 'sv-SE':
            raise RuntimeError('private close diagnostic')
        await asyncio.sleep(0)
        windows.remove(self.profile)
        self.closed = True
        for handler in self.handlers:
            handler(self)
            handler(self)

    def on(self, event, handler):
        assert event == 'close'
        self.handlers.append(handler)
        if self.locale == 'fr-FR':
            asyncio.create_task(self.close())

async def new_browser(owner, **kwargs):
    assert owner is driver
    assert 'CRIMSON_LICENSE_KEY' not in os.environ
    return await Context(**kwargs).open()

@atexit.register
def verify_cleanup():
    if (locked or windows or driver or 'CRIMSON_LICENSE_KEY' in os.environ
            or 'CRIMSON_MANAGER_OPERATION' in os.environ):
        os._exit(9)

def local(*, download_if_missing):
    assert download_if_missing is False
    assert "CRIMSON_LICENSE_KEY" not in os.environ
    return profiles

def install(*, args, prog_name, standalone_mode):
    print(chr(0x280b))
    assert args == ['download'] and prog_name == 'crimsonbrowser' and not standalone_mode
    assert expected and os.environ['CRIMSON_LICENSE_KEY'] == expected
    assert 'CRIMSON_MANAGER_OPERATION' not in os.environ
    if '--test-catalog' in sys.argv:
        assert os.environ['CRIMSON_DOWNLOAD_URL'] == sys.argv[4] + '/v1/releases'
        assert os.environ['CRIMSON_LICENSE_URL'] == sys.argv[4]
        assert os.environ['CRIMSON_MANIFEST_PUBKEY'] == sys.argv[5]
    else:
        assert not {'CRIMSON_DOWNLOAD_URL', 'CRIMSON_LICENSE_URL', 'CRIMSON_MANIFEST_PUBKEY'} & os.environ.keys()
    if os.environ.get("FIXTURE_REJECT_DOWNLOAD") == "1":
        raise ValueError("private signature verification diagnostic")

importlib.metadata.version = lambda name: '0.2.0' if name == 'crimsonbrowser' else None
sys.modules['crimsonbrowser.__main__'] = types.SimpleNamespace(cli=types.SimpleNamespace(main=install))
pin = os.environ.get("FIXTURE_BROWSER_PIN", "159.0.8154.112-alpha.5")
sys.modules['crimson.browser_pin'] = types.SimpleNamespace(
    load_pin=lambda: types.SimpleNamespace(spec=pin) if pin else None)
sys.modules['crimson.licensing'] = types.SimpleNamespace(DEFAULT_LICENSE_URL='https://example.invalid')
sys.modules['crimsonbrowser'] = types.SimpleNamespace(
    ProfileLock=lock, AsyncNewBrowser=new_browser, ProfileLockedError=FileExistsError)
sys.modules['crimson'] = types.SimpleNamespace(pkgman=types.SimpleNamespace(
    crimson_path=local, launch_path=lambda directory: None,
    installed_verstr=lambda: '159.0.8154.112-alpha.2', UnsupportedVersion=ValueError))
"""


class CompanionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="manager-bridge-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / str(uuid4())
        self.approval = str(uuid4())
        self.launch = {"op": "launch", "session": 1, "profile_id": str(uuid4())}
        self.args = [
            sys.executable, "-I", "-B", "-u", "-c",
            FIXTURE + Path(bridge.__file__).read_text(encoding="utf-8"),
            "--profiles-dir", str(self.root),
        ]
        self.environment = {k:v for k,v in os.environ.items() if not k.startswith(("CRIMSON_", "FIXTURE_"))}

    def worker_environment(self, operation):
        return dict(self.environment, CRIMSON_LICENSE_KEY=self.approval, CRIMSON_MANAGER_OPERATION=operation)

    def exchange(self, *requests, operation=None, extra_args=()):
        data = b"".join(json.dumps(req).encode() + b"\n" for req in requests)
        self.assertNotIn(self.approval.encode(), data)
        env = self.worker_environment(operation) if operation else self.environment
        proc = subprocess.run([*self.args, *extra_args], input=data, capture_output=True, timeout=10, check=True, env=env)
        self.assertEqual(proc.stderr, b"")
        self.assertNotIn(b"private", proc.stdout)
        self.assertNotIn(self.approval.encode(), proc.stdout)
        self.assertNotIn(self.root.name.encode(), proc.stdout)
        return [json.loads(line) for line in proc.stdout.splitlines()]

    def sessions(self, *requests):
        return self.exchange(*requests, operation="run")

    def test_install_progress_survives_non_unicode_console(self):
        result, = self.exchange({"op": "install"}, operation="download")
        self.assertTrue(result["ok"], result)
        self.assertTrue(result["installed"])

    def test_wrong_operation_rejected_before_import_or_profile_creation(self):
        self.environment["FIXTURE_REJECT_IMPORT"] = "1"
        denied = [{"ok": False, "error": "license_mismatch"}]
        self.assertEqual(self.exchange(self.launch, operation="download"), denied)
        self.assertEqual(self.exchange({"op":"install"}, operation="run"), denied)
        self.assertFalse(self.root.exists())

    def test_approval_cannot_be_replaced_by_another_request(self):
        other = dict(self.launch, profile_id=str(uuid4()), session=2)
        replies = self.sessions(self.launch, dict(other, operation="download"), other, {"op":"close"})
        self.assertEqual(replies, [{"ok":True,"running":True}, {"ok":False,"error":"invalid_request"},
                                   {"ok":True,"running":True}, {"ok":True,"running":False}])

    def test_lifecycle_and_minimal_replies(self):
        version, started, duplicate, refused, info, closed = self.sessions(
            {"op": "version", "id": 1}, self.launch, dict(self.launch, session=2),
            {"op": "install"}, {"op": "browser_info"}, {"op": "close"},
        )
        self.assertEqual(version, {"id": 1, "ok": True, "protocol": 2, "sdk_version": "0.2.0"})
        self.assertEqual(started, {"ok": True, "running": True})
        self.assertEqual(duplicate, {"ok": False, "error": "already_running"})
        self.assertEqual(refused, {"ok": False, "error": "license_mismatch"})
        self.assertEqual(info, {"ok": True, "running": True, "installed": True,
                                "browser_version": "159.0.8154.112-alpha.2"})
        self.assertEqual(closed, {"ok": True, "running": False})
        self.assertTrue((self.root / self.launch["profile_id"] / "user_data").is_dir())

    def test_status_needs_no_driver_or_credential(self):
        self.assertEqual(self.exchange({"op":"sdk_status"}), [{
            "ok": True, "protocol": 2, "sdk_version": "0.2.0", "running": False,
            "installed": True, "browser_version": "159.0.8154.112-alpha.2",
            "paired_browser_version": "159.0.8154.112-alpha.5",
        }])
        self.assertFalse(self.root.exists())

    def test_status_distinguishes_unpinned_sdk_from_invalid_pin(self):
        self.environment["FIXTURE_BROWSER_PIN"] = ""
        status, = self.exchange({"op":"sdk_status"})
        self.assertIsNone(status["paired_browser_version"])
        for value in ("private", "159.0.8154.112-alpha.5\nprivate", "1." + "2"*80):
            self.environment["FIXTURE_BROWSER_PIN"] = value
            self.assertEqual(self.exchange({"op":"sdk_status"}), [{"ok":False,"error":"sdk_status_failed"}])

    def test_siblings_keep_their_own_locks_after_rejection_close_and_reopen(self):
        second = dict(self.launch, session=2, profile_id=str(uuid4()))
        third = dict(self.launch, session=3, profile_id=str(uuid4()))
        running = {"ok": True, "running": True}
        stopped = {"ok": True, "running": False}
        replies = self.sessions(
            self.launch, second, third,
            dict(second, session=4, profile_id=str(uuid4()), approval=None),
            dict(second, session=5, profile_id=str(uuid4()), locale="es-ES"),
            {"op":"stop", "session":2}, dict(second, session=6), {"op":"stop", "session":2},
            dict(third, session=7), {"op":"stop", "session":1}, {"op":"close"},
        )
        self.assertEqual(replies, [
            running, running, running, {"ok":False,"error":"invalid_request"},
            {"ok":False,"error":"seat_churn_limit_reached"}, stopped, running, stopped,
            {"ok":False,"error":"already_running"}, stopped, stopped,
        ])

    def test_close_failure_retains_lock_until_driver_shutdown(self):
        replies = self.sessions(dict(self.launch, locale="sv-SE"), {"op":"stop", "session":1},
                                dict(self.launch, session=2), {"op":"close"})
        self.assertEqual(replies, [{"ok":True,"running":True}, {"ok":False,"error":"close_failed"},
                                   {"ok":False,"error":"already_running"}, {"ok":False,"error":"close_failed"}])

    def test_user_close_keeps_sibling_alive_and_eof_stops_rest(self):
        other = dict(self.launch, profile_id=str(uuid4()), session=2, locale="fr-FR")
        data = self.sessions(self.launch, other, {"op": "browser_info"}, {"op": "browser_info"})
        self.assertEqual(data.count({"closed": 2}), 1)
        normal = [reply for reply in data if "closed" not in reply]
        self.assertEqual(len(normal), 4)
        self.assertTrue(all(item["ok"] and item["running"] for item in normal))

    def test_generation_reuse_and_capacity_are_rejected(self):
        requests = [dict(self.launch, profile_id=str(uuid4()), session=i) for i in range(1, 18)]
        replies = self.sessions(*requests, requests[0])
        self.assertEqual(replies[:16], [{"ok":True,"running":True}] * 16)
        self.assertEqual(replies[16:], [{"ok":False,"error":"local_session_limit"},
                                        {"ok":False,"error":"invalid_request"}])

    def test_early_disconnect_has_no_live_handle(self):
        self.assertEqual(self.sessions(dict(self.launch,locale="nl-NL")),
                         [{"ok":False,"error":"launch_failed"}])

    def test_no_unapproved_options_or_paths(self):
        cases = [
            {"op": "evaluate"}, {"op": "install", "url": "https://example.invalid"},
            {"op": "install", "approval": None}, {"op": "install", "operation": "run"},
            {"op": "version", "id": "private"}, {"op": "close", "id": True},
            *[dict(self.launch, **extra) for extra in [
                {"profile_id": "../other"}, {"profile_id": "CON"}, {"locale": "--flag"},
                {"headless": "false"}, {"args": []}, {"user_data_dir": ".."},
                {"license_key": None}, {"script": "private"},
                {"session": True}, {"session": -1}, {"session": 2**53},
            ]],
        ]
        self.assertEqual(self.exchange(*cases), [{"ok": False, "error": "invalid_request"}] * len(cases))
        self.assertFalse(self.root.exists())

    def test_server_start_limit_is_distinct_from_concurrent_capacity(self):
        for locale, code in (("es-ES","seat_churn_limit_reached"),("en-GB","seat_limit_reached")):
            self.assertEqual(self.sessions(dict(self.launch, locale=locale)), [{"ok":False,"error":code}])

    def test_sdk_failures_are_private_and_unlock_profile(self):
        self.assertEqual(self.sessions(dict(self.launch, locale="it-IT")),
                         [{"ok": False, "error": "launch_failed"}])

    def test_eof_and_user_window_close_release_context(self):
        self.assertEqual(self.sessions(dict(self.launch, locale="de-DE", headless=False)),
                         [{"ok": True, "running": True}])
        with subprocess.Popen(self.args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env=self.worker_environment("run")) as child:
            try:
                child.stdin.write(json.dumps(dict(self.launch, locale="fr-FR")).encode() + b"\n")
                child.stdin.flush()
                self.assertEqual(child.wait(timeout=10), 0)
                self.assertEqual([json.loads(x) for x in child.stdout.readlines()],
                                 [{"ok": True, "running": True}, {"closed":1}])
                self.assertEqual(child.stderr.read(), b"")
            finally:
                if child.poll() is None:
                    child.kill()

    def test_rejects_directory_redirection(self):
        with self.assertRaisesRegex(bridge.Error, "profile_unavailable"):
            bridge.managed_directory(self.root / "..", self.launch["profile_id"])
        with patch.object(Path, "resolve", return_value=self.root.parent):
            with self.assertRaisesRegex(bridge.Error, "profile_unavailable"):
                bridge.managed_directory(self.root, self.launch["profile_id"])

    def test_install_uses_only_official_noninteractive_cli(self):
        self.environment.update(CRIMSON_DOWNLOAD_URL="https://example.invalid", CRIMSON_LICENSE_URL="https://example.invalid",
                                CRIMSON_MANIFEST_PUBKEY="ignored")
        response, = self.exchange({"op": "install"}, operation="download")
        self.assertTrue(response["ok"] and response["installed"])

    def test_rejected_sdk_download_cannot_report_the_previous_install_as_success(self):
        self.environment["FIXTURE_REJECT_DOWNLOAD"] = "1"
        response, = self.exchange({"op": "install"}, operation="download")
        self.assertEqual(response, {"ok":False,"error":"install_failed"})

    def test_missing_or_incomplete_approval_fails_before_launch_or_install(self):
        self.environment["FIXTURE_REJECT_IMPORT"] = "1"
        for env in ({}, {"CRIMSON_LICENSE_KEY": self.approval}, {"CRIMSON_MANAGER_OPERATION": "run"},
                    {"CRIMSON_MANAGER_OPERATION":"download", "CRIMSON_LICENSE_KEY":" "},
                    {"CRIMSON_MANAGER_OPERATION":"other", "CRIMSON_LICENSE_KEY":self.approval}):
            with patch.dict(self.environment, env):
                self.assertEqual(self.exchange({"op":"install"}, self.launch),
                                 [{"ok":False,"error":"license_mismatch"}] * 2)
        self.assertFalse(self.root.exists())

    def test_catalog_fixture_is_confined_to_approved_local_downloads(self):
        origin = "http://127.0.0.1:8123"
        fixture = ("--test-catalog", origin, "a" * 64)
        result, = self.exchange({"op":"install"}, operation="download", extra_args=fixture)
        self.assertTrue(result["ok"] and result["installed"])
        for operation, args in ((None, fixture), ("run", fixture),
                                ("download", ("--test-catalog", "https://example.invalid", "a" * 64)),
                                ("download", ("--test-catalog", origin, "invalid"))):
            env = self.worker_environment(operation) if operation else self.environment
            result = subprocess.run([*self.args, *args], input=b"", capture_output=True, timeout=10, env=env)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b"", b""))


if __name__ == "__main__":
    unittest.main()
