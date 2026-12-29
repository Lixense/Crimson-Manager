"""Private stdio transport for one manager and account. Python 3.11+."""

import asyncio
from contextlib import ExitStack
from functools import cache
from importlib.metadata import version
import json
import os
from pathlib import Path
import re
import stat
import sys
from threading import Thread
from uuid import UUID


MAX_LINE = 4096
OPS = {"version", "browser_info", "sdk_status", "install", "launch", "stop", "close"}
PURPOSES = {"install": "download", "launch": "run"}


class Error(Exception):
    """Only fixed, caller-safe error codes may cross the pipe."""


def parse_request(line):
    request = json.loads(line.decode("utf-8"))
    if not isinstance(request, dict):
        raise Error("invalid_request")
    op = request.get("op")
    if not isinstance(op, str) or op not in OPS:
        raise Error("invalid_request")
    if "id" in request and (type(request["id"]) is not int or not 0 <= request["id"] < 2**53):
        raise Error("invalid_request")
    allowed = {"id", "op"}
    if op in ("launch", "stop"):
        allowed.add("session")
        if type(request.get("session")) is not int or not 0 < request["session"] < 2**53:
            raise Error("invalid_request")
    if op == "launch":
        allowed.update(("profile_id", "locale", "headless"))
        ident = request.get("profile_id")
        if not isinstance(ident, str) or str(UUID(ident)) != ident:
            raise Error("invalid_request")
        if type(request.get("headless", True)) is not bool:
            raise Error("invalid_request")
        locale = request.get("locale")
        if locale is not None and (
            not isinstance(locale, str)
            or not re.fullmatch(r"[A-Za-z]{2,3}(?:-[A-Za-z]{4})?(?:-[A-Za-z]{2}|-[0-9]{3})?", locale)
        ):
            raise Error("invalid_request")
    if request.keys() - allowed:
        raise Error("invalid_request")
    return request


def managed_directory(root, profile_id):
    if not root.is_absolute() or root == root.parent or ".." in root.parts:
        raise Error("profile_unavailable")
    directory = root / profile_id
    try:
        for path in (root, directory, directory / "user_data"):
            if path.resolve() != path:
                raise Error("profile_unavailable")
            path.mkdir(mode=0o700, exist_ok=True)
            info = path.lstat()
            if (not stat.S_ISDIR(info.st_mode)
                    or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                    or path.resolve(strict=True) != path):
                raise Error("profile_unavailable")
    except (OSError, RuntimeError):
        raise Error("profile_unavailable") from None
    return directory


@cache
def load_sdk():
    try:
        import crimsonbrowser as sdk
        from crimson import pkgman

        sdk_version = version("crimsonbrowser")
        if not re.fullmatch(r"[0-9][A-Za-z0-9.+-]{0,63}", sdk_version):
            raise Error("sdk_unavailable")
        return sdk, pkgman, sdk_version
    except Exception:
        raise Error("sdk_unavailable") from None


def installed_version(pkgman):
    try:
        directory = pkgman.crimson_path(download_if_missing=False)
        pkgman.launch_path(directory)
        value = pkgman.installed_verstr()
    except (FileNotFoundError, pkgman.UnsupportedVersion):
        return None
    if not re.fullmatch(r"[0-9][A-Za-z0-9.+-]{0,79}", value):
        raise Error("browser_info_failed")
    return value


def paired_version():
    from crimson.browser_pin import load_pin

    pin = load_pin()
    if pin is None:
        return None
    spec = pin.spec
    if (not isinstance(spec, str) or len(spec) > 80
            or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)+-[A-Za-z0-9][A-Za-z0-9.+-]*", spec)):
        raise Error("sdk_status_failed")
    return spec


def install(approval):
    from crimsonbrowser.__main__ import cli

    # Only the SDK's download command needs the approval in its environment.
    os.environ["CRIMSON_LICENSE_KEY"] = approval
    try:
        cli.main(args=["download"], prog_name="crimsonbrowser", standalone_mode=False)
    except SystemExit:
        raise Error("install_failed") from None
    finally:
        os.environ.pop("CRIMSON_LICENSE_KEY", None)


def service_error(exc):
    # Older SDKs wrap every HTTP 429 as SeatLimitError. Prefer the server code.
    details = getattr(exc, "details", None)
    code = details.get("error") if isinstance(details, dict) else getattr(exc, "code", None)
    if code in ("seat_limit_reached", "seat_churn_limit_reached", "rate_limited",
                "license_revoked", "license_expired", "license_suspended", "device_limit_reached",
                "network_error", "account_inactive", "subscription_expired"):
        return code
    return None


class Sessions:
    def __init__(self, output, queue, purpose, approval):
        self.output = output
        self.queue = queue
        self.purpose = purpose
        self.approval = approval
        self.driver = None
        self.last = 0
        self.live = {}
        self.stopping = set()
        self.uncertain = None

    def send(self, message):
        self.output.write(json.dumps(message).encode("ascii") + b"\n")
        self.output.flush()

    def finished(self, serial):
        entry = self.live.pop(serial, None)
        if entry is None:
            return
        entry[2].close()
        if serial not in self.stopping:
            self.send({"closed": serial})
            if not self.live and self.queue.empty():
                self.queue.put_nowait(None)

    async def launch(self, sdk, root, request):
        from crimson.licensing import DEFAULT_LICENSE_URL
        from playwright.async_api import async_playwright

        serial, profile = request["session"], request["profile_id"]
        if serial <= self.last:
            raise Error("invalid_request")
        self.last = serial
        if any(item[0] == profile for item in self.live.values()):
            raise Error("already_running")
        if len(self.live) >= 16:
            raise Error("local_session_limit")
        directory = managed_directory(root, profile)
        with ExitStack() as guard:
            try:
                guard.enter_context(sdk.ProfileLock(profile, directory / "profile.lock"))
            except sdk.ProfileLockedError:
                raise Error("profile_busy") from None
            if self.driver is None:
                self.driver = await async_playwright().start()
            # Each call acquires its own lease and attaches its own SDK refresher.
            try:
                context = await sdk.AsyncNewBrowser(
                    self.driver,
                    persistent_context=True,
                    user_data_dir=str(directory / "user_data"),
                    headless=request.get("headless", True),
                    locale=request.get("locale"),
                    license_key=self.approval,
                    license_url=DEFAULT_LICENSE_URL,
                )
            except Exception as exc:
                if service_error(exc) is None:
                    # A failure after spawn can leave a browser without a handle.
                    # Retain ownership until the entire driver has stopped.
                    self.uncertain = guard.pop_all()
                raise
            self.live[serial] = (profile, context, guard.pop_all())
            try:
                context.on("close", lambda *_: self.finished(serial))
                if context.is_closed():
                    self.live.pop(serial)[2].close()
                    raise Error("launch_failed")
            except Error:
                raise
            except Exception:
                self.uncertain = self.live.pop(serial)[2]
                raise

    async def stop(self, serial):
        entry = self.live.get(serial)
        if entry is None:
            return
        self.stopping.add(serial)
        try:
            await entry[1].close()
            if not entry[1].is_closed():
                raise Error("close_failed")
            self.finished(serial)
        except Exception:
            if serial in self.live:
                raise Error("close_failed") from None
        finally:
            self.stopping.discard(serial)

    async def shutdown(self):
        if self.driver is None:
            return
        results = await asyncio.gather(*(self.stop(s) for s in list(self.live)), return_exceptions=True)
        await self.driver.stop()
        self.driver = None
        for _, _, guard in self.live.values():
            guard.close()
        self.live.clear()
        if self.uncertain:
            self.uncertain.close()
        if any(isinstance(result, BaseException) for result in results):
            raise Error("close_failed")

    async def execute(self, root, request):
        op = request["op"]
        if op == "close":
            await self.shutdown()
            return {"running": False}
        if op == "stop":
            await self.stop(request["session"])
            return {"running": False}
        if op in PURPOSES and (not self.approval or self.purpose != PURPOSES[op]):
            raise Error("license_mismatch")
        sdk, pkgman, sdk_version = load_sdk()
        details = {"protocol": 2, "sdk_version": sdk_version}
        if op == "version":
            return details
        if op == "sdk_status":
            details["paired_browser_version"] = paired_version()
        if op == "install":
            install(self.approval)
        current = installed_version(pkgman)
        if op == "launch":
            if not current:
                raise Error("browser_not_installed")
            await self.launch(sdk, root, request)
            return {"running": True}
        if op == "install" and not current:
            raise Error("install_failed")
        return {"installed": bool(current), "browser_version": current, "running": bool(self.live),
                **(details if op == "sdk_status" else {})}


async def serve(root, source, output, purpose, approval):
    loop = asyncio.get_running_loop()
    queue = asyncio.Queue(maxsize=1)
    sessions = Sessions(output, queue, purpose, approval)

    # A blocking stdin read must not keep the process alive after the last window closes.
    def read_commands():
        while True:
            try:
                line = source.readline(MAX_LINE + 1)
            except OSError:
                line = b""
            asyncio.run_coroutine_threadsafe(queue.put(line), loop).result()
            if not line or len(line) > MAX_LINE:
                return

    Thread(target=read_commands, daemon=True).start()
    try:
        while True:
            line = await queue.get()
            if line is None and sessions.live:
                continue  # A launch completed while the previous last window was closing.
            if not line:
                break
            request = {}
            op = "invalid"
            try:
                if len(line) > MAX_LINE or not line.endswith(b"\n"):
                    raise Error("invalid_request")
                request = parse_request(line)
                op = request["op"]
                response = {"ok": True, **await sessions.execute(root, request)}
            except Error as exc:
                response = {"ok": False, "error": str(exc)}
            except Exception as exc:
                fallback = "invalid_request" if op == "invalid" else op + "_failed"
                response = {"ok": False, "error": service_error(exc) or fallback}
            if "id" in request:
                response["id"] = request["id"]
            sessions.send(response)
            if op == "close" or len(line) > MAX_LINE or sessions.uncertain is not None:
                break
            if op in ("launch", "stop") and not sessions.live:
                break
            del line, request
    finally:
        await sessions.shutdown()


def main():
    if len(sys.argv) not in (3, 6) or sys.argv[1] != "--profiles-dir":
        return 2
    purpose = os.environ.pop("CRIMSON_MANAGER_OPERATION", None)
    approval = os.environ.pop("CRIMSON_LICENSE_KEY", None)
    if purpose not in PURPOSES.values() or not approval or approval.isspace():
        purpose = approval = None
    for name in list(os.environ):
        if name.startswith("CRIMSON_"):
            os.environ.pop(name)
    os.environ["CRIMSON_NONINTERACTIVE"] = "1"
    # Only the paired_client download fixture passes a local catalog.
    if len(sys.argv) == 6:
        flag, origin, public_key = sys.argv[3:]
        if (flag != "--test-catalog" or purpose != "download"
                or not re.fullmatch(r"http://127\.0\.0\.1:[1-9][0-9]{0,4}", origin)
                or not re.fullmatch(r"[0-9a-f]{64}", public_key)):
            return 2
        os.environ.update(CRIMSON_DOWNLOAD_URL=origin + "/v1/releases", CRIMSON_LICENSE_URL=origin,
                          CRIMSON_MANIFEST_PUBKEY=public_key, NO_PROXY="127.0.0.1")
    # Keep SDK output, native diagnostics, and prompts off the manager's private pipes.
    source = os.fdopen(os.dup(0), "rb", buffering=0)
    with os.fdopen(os.dup(1), "wb") as output, open(os.devnull, "r+b") as null:
        for fd in (0, 1, 2):
            os.dup2(null.fileno(), fd)
        # Rich renders progress even with redirected descriptors. Legacy Windows
        # encodings cannot represent its spinner, which would abort installation.
        for stream in (sys.stdout, sys.stderr):
            stream.reconfigure(encoding="utf-8", errors="replace")
        asyncio.run(serve(Path(sys.argv[2]), source, output, purpose, approval))
    return 0


if __name__ == "__main__":
    sys.exit(main())
