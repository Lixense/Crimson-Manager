"""Create per-user Windows setup from a reviewed Manager release ZIP."""

import argparse
import ctypes
from hashlib import sha256
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import struct
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile

import release


def unpack(archive, work):
    match = re.fullmatch(r"crimson-manager-(\d+\.\d+\.\d+(?:-[a-z]+\.\d+)?)-windows-x64\.zip", archive.name)
    if not match:
        raise ValueError("expected the Windows x64 portable ZIP")
    checksum = archive.with_suffix(".zip.sha256").read_text(encoding="ascii").rstrip("\n")
    executables = {name + ".exe" for name in release.CRATES}
    with archive.open("rb") as stream:
        if checksum != f"{sha256(stream.read()).hexdigest()}  {archive.name}":
            raise ValueError("review archive digest mismatch")
        stream.seek(0)
        with ZipFile(stream) as z:
            members = {}
            total = 0
            for item in z.infolist():
                root, _, name = item.filename.partition("/")
                parts = name.split("/")
                total += item.file_size
                notice = name.startswith("third-party/") and (
                    name == "third-party/packages.txt" or
                    re.fullmatch(r"(?i)(?:license|licence|copying|notice|unlicense|copyright)[a-z0-9_-]*(?:\.(?:txt|md|[0-9.]+))?", parts[-1]))
                if (root != archive.stem or item.orig_filename != item.filename
                        or not (name in release.DOCS or name in executables or notice)
                        or name.lower() in members or total > 128 * 1024 * 1024
                        or any(not re.fullmatch(r"[A-Za-z0-9_.+-]+", part) or part.endswith(".")
                               or PureWindowsPath(part).is_reserved() for part in parts)):
                    raise ValueError(f"unexpected archive member {name!r}")
                members[name.lower()] = (name, item)
            required = executables | {"README.md", "LICENSE", "NOTICE", "third-party/packages.txt"}
            if required - {name for name, _ in members.values()}:
                raise ValueError("missing Manager files")
            for name, item in members.values():
                data = z.read(item)
                if name in executables:
                    pe = int.from_bytes(data[60:64], "little")
                    if data[:2] != b"MZ" or data[pe:pe + 6] != b"PE\0\0\x64\x86":
                        raise ValueError("expected Windows x64 programs")
                target = work / "payload" / name
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as f:
                    f.write(data)
    return match[1], [name for name, _ in members.values()], total


def removals(names):
    files = [PureWindowsPath(name) for name in names]
    directories = {parent for file in files for parent in file.parents if parent.parts}
    lines = [f'Delete "$INSTDIR\\{file}"' for file in files]
    lines.extend(f'RMDir "$INSTDIR\\{folder}"' for folder in sorted(directories, reverse=True))
    return "\n".join(lines) + "\n"


def desktop_icon(exe):
    # Read the desktop's multi-resolution Camellia resources as data, without starting the app.
    api = ctypes.WinDLL("kernel32", use_last_error=True)
    for function in (api.LoadLibraryExW, api.FindResourceW, api.LoadResource, api.LockResource):
        function.restype = ctypes.c_void_p
    module = ctypes.c_void_p(api.LoadLibraryExW(str(exe), None, 0x40))
    if not module:
        raise ctypes.WinError(ctypes.get_last_error())

    def resource(kind, number):
        entry = ctypes.c_void_p(api.FindResourceW(module, number, kind))
        size = api.SizeofResource(module, entry)
        blob = ctypes.c_void_p(api.LoadResource(module, entry))
        data = api.LockResource(blob)
        if not data or size <= 0:
            raise ValueError("missing desktop icon resource")
        return ctypes.string_at(data, size)

    try:
        group = resource(14, 1)
        count = int.from_bytes(group[4:6], "little")
        headers, images = bytearray(group[:6]), bytearray()
        for index in range(count):
            fields, number = struct.unpack_from("<12sH", group, 6 + index * 14)
            headers.extend(fields + struct.pack("<I", 6 + 16 * count + len(images)))
            images.extend(resource(3, number))
        return headers + images
    finally:
        api.FreeLibrary(module)


def build(archive, out, compiler):
    if os.name != "nt":
        raise SystemExit("Build setup on Windows with NSIS 3.13")
    compiler = Path(compiler).resolve(strict=True)
    if subprocess.check_output([compiler, "/VERSION"]).strip() != b"v3.13":
        raise SystemExit("Expected NSIS 3.13")
    target = out / f"{archive.stem}-setup.exe"
    digest = target.with_suffix(".exe.sha256")
    if target.exists() or digest.exists():
        raise SystemExit("Review output already exists")
    out.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="crimson-setup-") as scratch:
        work = Path(scratch)
        version, names, size = unpack(archive, work)
        numeric = re.sub(r"-[a-z]+\.", ".", version) if "-" in version else version + ".0"
        (work / "camellia.ico").write_bytes(desktop_icon(work / "payload/crimson-desktop.exe"))
        (work / "remove.nsh").write_text(removals(names), encoding="ascii")
        shutil.copyfile(release.ROOT / "installer/manager.nsi", work / "manager.nsi")
        subprocess.run([compiler, "/NOCONFIG", "/WX", "/V2", f"/DVERSION={version}",
                        f"/DNUMERIC={numeric}", f"/DSIZE_KB={(size + 1023) // 1024}",
                        "manager.nsi"], check=True, cwd=work)
        data = (work / target.name).read_bytes()
    with target.open("xb") as f:
        f.write(data)
    with digest.open("x", encoding="ascii", newline="\n") as f:
        f.write(f"{sha256(data).hexdigest()}  {target.name}\n")
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument("--makensis", type=Path, default=shutil.which("makensis.exe"))
    args = parser.parse_args()
    if not args.makensis:
        parser.error("Specify --makensis or add NSIS 3.13 to PATH")
    print(build(args.archive, args.output_dir or args.archive.parent, args.makensis))
