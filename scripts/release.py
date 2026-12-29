"""Build review archives from an independent, reviewed Manager checkout. Never publishes."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import sysconfig
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
CRATES = {"crimson-manager": ROOT, "crimson-desktop": ROOT / "desktop"}
TARGETS = {
    "x86_64-pc-windows-msvc": "windows-x64",
    "x86_64-pc-windows-gnu": "windows-x64",
    "aarch64-pc-windows-msvc": "windows-arm64",
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-apple-darwin": "macos-x64",
}
SOURCE_TEXT = {"", ".md", ".txt", ".toml", ".lock", ".yml", ".rs", ".py", ".svg", ".nsi", ".html", ".css", ".js"}
# Match credential context so public digests and long identifiers remain valid.
PRIVATE_CONTENT = re.compile(
    rb"(?:\bbearer[ \t]+|(?<![a-z0-9])(?:token|secret|password|api[_-]?key|license[_-]?key)"
    rb"""["']?\s*[:=]\s*(?![a-z_]\w*(?:\.\w+)+\()["']?)[\w.~+/-]{16,}"""
    rb"|-----begin (?:[a-z0-9 ]+ )?private key-----"
    rb"|(?:https?|socks[45]h?)://[^/\s:@]+:[^/\s@]+@"
    rb"|(?:[a-z]:/users/|(?<![\w./-])/(?:users|home)/)[\w.-]+/"
)
DOCS = ("README.md", "LICENSE", "NOTICE", "SECURITY.md", "CONTRIBUTING.md", "sdk/README.md",
        "docs/integration.md", "docs/INSTALLER.md", "docs/LOCAL-WEB.md",
        "docs/media/crimson-manager.png", "docs/media/profiles.png",
        "docs/media/assistant.png", "docs/media/web.png", "assets/fonts/OFL.txt")
APPLE_TEXTS = {
    "third-party/objc2/LICENSE.txt": "e353f37b12aefbb9f9b29490e837cfee05d9bda70804b3562839a3285c1df1e5",
    "third-party/objc2/LICENSE.md": "7f976f7e9cb2d87df7230606feb932c3f21ac0e664045a775b600046ff850c54",
    "third-party/LICENSE-MIT.txt": "f9c4c77baa3828004ee54b8a4f2db2e88ed44a6237a493965bf551fac0fcb62d",
    "third-party/dispatch/NOTICE": "26eb9cc60e0dc0d889eb4121f5a6dbeae097fd43f387fc18ae6ac268c821e35e",
}
SOURCE = (*DOCS, *APPLE_TEXTS, ".gitignore", "Cargo.toml", "Cargo.lock",
          "desktop/Cargo.toml", "desktop/Cargo.lock", "desktop/build.rs", "desktop/tests/render.rs",
          "sdk/bridge.py", "sdk/test_bridge.py", "scripts/release.py", "scripts/test_release.py", "scripts/verify.py",
          "scripts/build_installer.py", "scripts/test_installer.py", "scripts/check_installer.py",
          "installer/manager.nsi", "src/web.rs", "web/index.html", "web/style.css", "web/app.js",
          "examples/paired_client.rs", "tests/mcp_client.py",
          ".github/workflows/review.yml", ".github/workflows/prune-artifacts.yml",
          "assets/arrival.png", "assets/empty.png", "assets/camellia.svg", "assets/fonts/Geist-450.ttf", "assets/fonts/Geist-620.ttf",
          *(f"src/{name}.rs" for name in "bridge connection lib main mcp profiles runtime settings setup sound".split()),
          *(f"desktop/src/{name}.rs" for name in "design lib main view worker".split()))
# Only these reviewed, attribution-free texts can be reused from a locked dependency.
STANDARD_HASHES = {
    "Apache-2.0": "62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a",
    "BSL-1.0": "c9bff75738922193e67fa726fa225535870d2aa1059f91452c411736284ad566",
}
# Exact releases reviewed against the repository license at each crate's source revision.
OBJC2_REVISIONS = {
    "4fc083f1c6d6784577e38b0ee8dbd344481e2fd2": ("LICENSE.txt", ("block2-0.5.1", "objc-sys-0.3.5")),
    "5237cbf081d04ef75a1f6a207b4018e7c1ae7438": ("LICENSE.txt", ("objc2-0.5.3",)),
    "e282618be4c3a3b9542957e0c8540e9588472ce8": ("LICENSE.txt", (
        "objc2-app-kit-0.2.2", "objc2-core-data-0.2.2", "objc2-core-image-0.2.2",
        "objc2-foundation-0.2.2", "objc2-metal-0.2.2", "objc2-quartz-core-0.2.2")),
    "b4167b582b2f75f9a1be75495c41b765344fd03c": ("LICENSE.md", ("block2-0.6.2",)),
    "d7d2fa23ceaa5e6096c923b081040e5d81b3b9df": ("LICENSE.md", ("objc2-0.6.5",)),
    "8d214f5477365ffcbcbb7de058c86ed9a518efb7": ("LICENSE.md", ("objc2-encode-4.1.0",)),
    "8852b424193ca41602281b3d7540d7c8ed51e49a": ("LICENSE.md", ("dispatch2-0.3.1",)),
    "7b1abfd750a2cacaea71d6a56ecfb83cb7de560b": ("LICENSE.md", (
        "objc2-app-kit-0.3.2", "objc2-core-foundation-0.3.2", "objc2-core-graphics-0.3.2",
        "objc2-foundation-0.3.2", "objc2-io-surface-0.3.2", "objc2-quartz-core-0.3.2")),
}


def run(*args, capture=False, **kwargs):
    result = subprocess.run(args, cwd=ROOT, check=True, stdout=subprocess.PIPE if capture else None,
                            encoding="utf-8", **kwargs)
    return result.stdout.strip() if capture else None


def inputs():
    """Only reviewed paths enter the source archive, even on a developer machine."""
    profiles = (ROOT / "src/profiles.rs").read_text(encoding="utf-8")
    avatars = re.search(r"pub const AVATARS:[^=]+=\s*\[([^]]+)\]", profiles)
    names = set(re.findall(r'"([a-z]+)"', avatars[1])) if avatars else set()
    if len(names) != 12:
        raise SystemExit("Expected twelve named profile illustrations")
    paths = set(SOURCE) | {f"assets/avatars/{name}.svg" for name in names}
    for name in paths:
        path = ROOT / name
        if not path.is_file() or path.resolve() != path:
            raise SystemExit(f"Missing or redirected release input: {name}")
        if name in APPLE_TEXTS:
            verify_document(path, APPLE_TEXTS[name], name)
    return paths


def version():
    versions = set()
    for name, root in CRATES.items():
        manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["package"]
        if manifest["name"] != name or manifest.get("publish") is not False:
            raise SystemExit("Unexpected crate name or publishing settings")
        lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]
        versions.add(manifest["version"])
        versions.update(p["version"] for p in lock if p["name"] in CRATES)
    if len(versions) != 1 or not re.fullmatch(r"\d+\.\d+\.\d+(?:-[a-z]+\.\d+)?", next(iter(versions))):
        raise SystemExit("Align both package versions and lockfiles before release")
    return versions.pop()


def test():
    run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "sdk")
    run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts")
    for root in CRATES.values():
        run("cargo", "test", "--locked", "--manifest-path", root / "Cargo.toml")


def build_paths():
    paths = {Path.home(): "~"}
    for variable, label in (("CARGO_HOME", "~/.cargo"), ("RUSTUP_HOME", "~/.rustup")):
        if value := os.environ.get(variable):
            paths[Path(value).resolve()] = label
    paths[ROOT] = "."
    return {path: label for path, label in paths.items() if path != path.parent}


def configure_rust(host):
    # Rust uses the last matching prefix. Give the checkout priority over its parent.
    flags = [f"--remap-path-prefix={path}={label}" for path, label in
             sorted(build_paths().items(), key=lambda item: len(item[0].parts))]
    if host == "x86_64-pc-windows-gnu":
        sysroot = Path(run("rustc", "--print", "sysroot", capture=True))
        linker = sysroot / "lib" / "rustlib" / host / "bin" / "rust-lld.exe"
        if not linker.is_file():
            raise SystemExit("Install the Windows GNU toolchain with its bundled Rust linker")
        flags += ["-Clink-self-contained=yes", "-Clinker-flavor=ld.lld", f"-Clinker={linker}"]
    os.environ["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)


def require_native(host, target):
    if TARGETS.get(host) != target:
        raise SystemExit("Use a native builder for the selected target")
    # The Rust stdio fixtures find Python on PATH independently of this script.
    expected = {"windows-arm64": "win-arm64", "linux-arm64": "linux-aarch64"}.get(target)
    if expected:
        fixture = shutil.which("python.exe" if target.startswith("windows-") else "python3")
        probe = "import sysconfig; print(sysconfig.get_platform())"
        if (not fixture or sysconfig.get_platform() != expected
                or run(fixture, "-I", "-B", "-c", probe, capture=True) != expected):
            raise SystemExit(f"Use native {expected} Python for review and stdio tests")


def verify_document(path, expected, name):
    if not path.is_file() or path.resolve() != path:
        raise SystemExit(f"Missing or redirected license document for {name}")
    if hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest() != expected:
        raise SystemExit(f"Review changed license document for {name}")
    return path


def standard_text(pkg, packages):
    declared = pkg["license"]
    if declared in ("Apache-2.0", "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "Zlib OR Apache-2.0 OR MIT",
                    "MIT/Apache-2.0", "Apache-2.0/MIT"):
        terms, donor, filename, label = "Apache-2.0", "serde", "LICENSE-APACHE", "LICENSE-APACHE"
    elif pkg["name"] == "clipboard-win" and declared == "BSL-1.0":
        terms, donor, filename, label = "BSL-1.0", "error-code", "LICENSE", "LICENSE-BOOST"
    else:
        raise SystemExit(f'Missing upstream license text for {pkg["name"]} ({declared})')
    for dep in packages:
        if (dep["name"] != donor or dep["source"] != pkg["source"]
                or not dep["source"].startswith(("registry+", "sparse+"))):
            continue
        path = Path(dep["manifest_path"]).parent.resolve() / filename
        verify_document(path, STANDARD_HASHES[terms], f"{donor}/{filename} for {pkg['name']}")
        return {label: path}, f'{terms} text from {donor}-{dep["version"]}/{filename}'
    raise SystemExit(f'Missing {terms} text from locked {donor} for {pkg["name"]}')


def apple_notices(pkg, ident, folder, packages):
    def document(name):
        rel = "third-party/" + name
        return verify_document(ROOT / rel, APPLE_TEXTS[rel], rel)

    reason = f"Review license and upstream revision for {ident}"
    vcs = folder / ".cargo_vcs_info.json"
    if (pkg["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            or not vcs.is_file() or vcs.resolve() != vcs):
        raise SystemExit(reason)
    try:
        origin = json.loads(vcs.read_text(encoding="utf-8"))
        revision = origin["git"]["sha1"]
    except (KeyError, TypeError, ValueError):
        raise SystemExit(reason) from None
    if not isinstance(revision, str) or origin["git"].get("dirty"):
        raise SystemExit(reason)
    repo = (pkg.get("repository") or "").replace("http://", "https://")
    if pkg["name"] == "dispatch":
        if (ident != "dispatch-0.2.0" or pkg["license"] != "MIT"
                or repo != "https://github.com/SSheldon/rust-dispatch"
                or revision != "82d6c7a5b75dc0c71c3f46f87bb6c16a476f7748" or origin.get("path_in_vcs")
                or [author.split("<")[0].strip() for author in pkg["authors"]] != ["Steven Sheldon"]):
            raise SystemExit(reason)
        return {"NOTICE": document("dispatch/NOTICE"), "LICENSE-MIT.txt": document("LICENSE-MIT.txt")}, (
            f"MIT terms and crate metadata, upstream text unavailable at {repo}/tree/{revision}")

    filename, reviewed = OBJC2_REVISIONS.get(revision, (None, ()))
    crate = pkg["name"]
    framework = crate.startswith("objc2-") and crate != "objc2-encode"
    expected_path = ("framework-crates/" if framework else "crates/") + crate
    triple = filename == "LICENSE.md" and crate not in ("block2", "objc2", "objc2-encode", "objc2-foundation")
    if (repo != "https://github.com/madsmtm/objc2" or ident not in reviewed
            or origin.get("path_in_vcs") != expected_path
            or pkg["license"] != ("Zlib OR Apache-2.0 OR MIT" if triple else "MIT")):
        raise SystemExit(reason)
    files = {filename: document(f"objc2/{filename}")}
    detail = f"{repo}/blob/{revision}/{filename}"
    if triple:
        standard, credit = standard_text(pkg, packages)
        files.update(standard)
        detail += f", {credit}"
    elif filename == "LICENSE.md":
        files["LICENSE-MIT.txt"] = document("LICENSE-MIT.txt")
    return files, detail


def notices(host):
    # Include only license texts and package identifiers. Cargo metadata contains
    # absolute paths and is never attached to a release.
    packages, texts, index = {}, {}, []
    for root in CRATES.values():
        data = run("cargo", "metadata", "--locked", "--format-version", "1",
                   "--filter-platform", host, "--manifest-path", root / "Cargo.toml", capture=True)
        for pkg in json.loads(data)["packages"]:
            if not pkg["source"]:
                continue
            ident = f'{pkg["name"]}-{pkg["version"]}'
            if ident in packages and packages[ident]["source"] != pkg["source"]:
                raise SystemExit(f"Ambiguous dependency source for {ident}")
            packages[ident] = pkg
    for ident, pkg in packages.items():
        folder = Path(pkg["manifest_path"]).parent.resolve()
        description = f'{ident}  {pkg["license"] or "See upstream license file"}'
        candidates = {p for p in folder.iterdir() if p.is_file() and
                      p.name.upper().startswith(("LICENSE", "COPYING", "NOTICE", "COPYRIGHT"))}
        explicit = folder / pkg["license_file"] if pkg["license_file"] else None
        if explicit:
            candidates.add(explicit)
        if pkg["name"] == "epaint_default_fonts":
            candidates.update((folder / "fonts").glob("*.txt"))
        has_license = False
        for path in candidates:
            if (not path.is_file() or path.resolve() != path or not path.is_relative_to(folder)
                    or not path.stat().st_size):
                raise SystemExit(f"Missing, empty or redirected license file for {ident}")
            has_license |= path == explicit or path.name.upper().startswith(("LICENSE", "COPYING"))
            texts[f"third-party/{ident}/{path.name}"] = path
        if not has_license:
            if pkg["name"] in ("block2", "objc-sys", "dispatch", "dispatch2") or pkg["name"].startswith("objc2"):
                additional, origin = apple_notices(pkg, ident, folder, packages.values())
            else:
                additional, origin = standard_text(pkg, packages.values())
            texts.update({f"third-party/{ident}/{label}": path for label, path in additional.items()})
            description += f"  ({origin})"
        index.append(description)
    return texts, "\n".join(sorted(index)) + "\n"


def archive(out, name, files, licenses="", *, source=False):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", name):
        raise SystemExit("Unsafe archive name")
    target = out / f"{name}.zip"
    private = {(p.as_posix() + "/").encode(codec).replace(b"\0", b"").lower()
               for p in build_paths() for codec in ("utf-8", "utf-16-le")}
    entries = {}
    for rel, path in files.items():
        data = path.read_bytes()
        if source and path.suffix.lower() in SOURCE_TEXT:
            data = data.replace(b"\r\n", b"\n")
        entries[rel] = data
    if licenses:
        entries["third-party/packages.txt"] = licenses.encode()
    for rel, data in entries.items():
        path = PurePosixPath(rel)
        if (not path.parts or path.is_absolute() or ".." in path.parts or path.as_posix() != rel
                or any(char in rel for char in ("\\", ":", "\0"))):
            raise SystemExit("Unsafe archive path")
        # Windows resources can carry paths in UTF-16 or with escaped separators.
        normalized = data.replace(b"\0", b"").lower().replace(b"\\\\", b"/").replace(b"\\", b"/")
        if any(prefix in normalized for prefix in private):
            raise SystemExit("Remove machine-specific build paths before packaging")
        if PRIVATE_CONTENT.search(normalized):
            raise SystemExit("Review private content before packaging")
    # Fixed timestamps, permissions and uncompressed source keep the same checkout
    # byte-identical across hosts, regardless of checkout times or zlib version.
    with zipfile.ZipFile(target, "x") as z:
        for rel, data in sorted(entries.items()):
            info = zipfile.ZipInfo(f"{name}/{rel}")
            info.create_system = 3
            info.external_attr = (0o100755 if rel.removesuffix(".exe") in CRATES else 0o100644) << 16
            z.writestr(info, data, compress_type=zipfile.ZIP_STORED if source else zipfile.ZIP_DEFLATED)
    with target.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    target.with_suffix(".zip.sha256").write_text(f"{digest}  {target.name}\n", encoding="ascii", newline="\n")


def review(commit, host, target, *, source=False):
    if (Path(run("git", "rev-parse", "--show-toplevel", capture=True)).resolve() != ROOT
            or commit != run("git", "rev-parse", "HEAD", capture=True)
            or run("git", "status", "--porcelain", capture=True)):
        raise SystemExit("Use a clean, standalone checkout of the reviewed commit")
    paths = inputs()
    if set(run("git", "ls-files", capture=True).splitlines()) != paths:
        raise SystemExit("Review changes to the source allowlist before packaging")
    require_native(host, target)
    tag = f"crimson-manager-{version()}"
    test()
    files = {name: ROOT / name for name in DOCS}
    suffix = ".exe" if target.startswith("windows-") else ""
    for binary, root in CRATES.items():
        run("cargo", "build", "--release", "--locked", "--manifest-path", root / "Cargo.toml",
            "--bin", binary, "--target-dir", root / "target")
        exe = binary + suffix
        files[exe] = root / "target" / "release" / exe
        if not files[exe].is_file() or files[exe].is_symlink():
            raise SystemExit("Missing native executable")
    cli = "crimson-manager" + suffix
    if run(files[cli], "--version", capture=True) != version():
        raise SystemExit("Built CLI version does not match the manifests")
    if run("git", "status", "--porcelain", capture=True) or inputs() != paths:
        raise SystemExit("Release inputs changed during the build")
    texts, index = notices(host)
    out = ROOT / "release" / target
    out.mkdir(parents=True)
    archive(out, f"{tag}-{target}", files | texts, index)
    if source or target == "linux-x64":
        archive(out, f"{tag}-source", {name: ROOT / name for name in paths}, source=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("test", "review"))
    parser.add_argument("--commit")
    parser.add_argument("--target", choices=sorted(set(TARGETS.values())))
    parser.add_argument("--source", action="store_true",
                        help="Include the reproducible source ZIP outside the default Linux x64 review")
    args = parser.parse_args()
    print(f"Crimson Manager {version()}", flush=True)
    host = run("rustc", "-vV", capture=True).split("host: ")[1].splitlines()[0]
    configure_rust(host)
    if args.action == "review":
        if not args.commit or not args.target:
            parser.error("review requires --commit and --target")
        review(args.commit, host, args.target, source=args.source)
    else:
        if args.source:
            parser.error("--source requires review")
        if args.target:
            require_native(host, args.target)
        test()
