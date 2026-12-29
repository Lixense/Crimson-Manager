"""Exercise a trusted setup candidate on a clean Windows x64 QA account."""

import argparse
from pathlib import Path
import subprocess
import tempfile
import time
import uuid
import winreg
from zipfile import ZipFile

import win32com.client.dynamic
from win32com.shell import shell, shellcon
import win32con
import win32event
import win32process
import win32service


KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CrimsonManager"
SHORTCUT = Path(shell.SHGetFolderPath(0, shellcon.CSIDL_PROGRAMS, None, 0)) / "Crimson Manager.lnk"


def registered(name):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as key:
        return winreg.QueryValueEx(key, name)[0]


def present():
    try:
        winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY).Close()
        return True
    except FileNotFoundError:
        return False


def quiet(desktop, executable, options):
    startup = win32process.STARTUPINFO()
    startup.lpDesktop = desktop
    startup.dwFlags = win32con.STARTF_USESHOWWINDOW
    startup.wShowWindow = win32con.SW_HIDE
    command = subprocess.list2cmdline([str(executable)]) + " /S" + options
    process, thread, _, _ = win32process.CreateProcess(
        str(executable), command, None, None, False, 0, None, str(executable.parent), startup)
    try:
        if win32event.WaitForSingleObject(process, 90000) != win32event.WAIT_OBJECT_0:
            win32process.TerminateProcess(process, 1)
            win32event.WaitForSingleObject(process, 5000)
            raise TimeoutError("Setup failed to exit")
        if win32process.GetExitCodeProcess(process):
            raise RuntimeError("Setup returned an error")
    finally:
        thread.Close()
        process.Close()


def exercise(archive, folder, desktop):
    setup = archive.with_name(archive.stem + "-setup.exe")
    sentinel = folder / "unrelated.txt"
    uninstaller = folder / "Uninstall.exe"
    with ZipFile(archive) as z:
        expected = {item.filename.removeprefix(archive.stem + "/"): z.read(item) for item in z.infolist()}
    try:
        for attempt in ("Clean install", "Reinstall"):
            quiet(desktop, setup, " /D=" + str(folder))
            assert Path(registered("InstallLocation")) == folder
            assert registered("DisplayVersion") == archive.stem[len("crimson-manager-"):-len("-windows-x64")]
            assert registered("QuietUninstallString") == f'"{uninstaller}" /S'
            assert SHORTCUT.is_file()
            link = win32com.client.dynamic.Dispatch("WScript.Shell").CreateShortcut(str(SHORTCUT))
            assert Path(link.TargetPath) == folder / "crimson-desktop.exe"
            installed = {p.relative_to(folder).as_posix(): p.read_bytes()
                         for p in folder.rglob("*") if p.is_file() and p not in (sentinel, uninstaller)}
            assert installed == expected
            print(f"{attempt} verified {len(installed)} files, Start menu and app registration")
            if attempt == "Clean install":
                sentinel.write_text("preserve", encoding="ascii")
    finally:
        if present() and Path(registered("InstallLocation")) == folder:
            quiet(desktop, uninstaller, "")
            # NSIS starts a child to remove the uninstaller. Keep the private desktop alive.
            deadline = time.monotonic() + 60
            while present() or SHORTCUT.exists() or uninstaller.exists():
                if time.monotonic() >= deadline:
                    raise TimeoutError("Uninstaller did not finish")
                time.sleep(0.1)
    assert list(folder.iterdir()) == [sentinel] and sentinel.read_text(encoding="ascii") == "preserve"
    print("Uninstalled and preserved the unrelated file")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    args = parser.parse_args()
    if not __debug__ or present() or SHORTCUT.exists():
        parser.error("Use a clean Windows QA account with Python assertions enabled")
    name = "CrimsonSetup" + uuid.uuid4().hex
    desk = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    try:
        with tempfile.TemporaryDirectory(prefix="crimson-setup-check-") as tmp:
            exercise(args.archive.resolve(strict=True), Path(tmp) / "Crimson Manager", name)
    finally:
        desk.CloseDesktop()
