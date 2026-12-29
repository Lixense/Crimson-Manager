"""Offline checks for review archives and dependency notices."""

import hashlib
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import release
from release import archive


class ArchiveTests(unittest.TestCase):
    def test_local_web_and_setup_sources_are_portable_text(self):
        expected = {"src/web.rs", "web/index.html", "web/app.js", "web/style.css",
                    "docs/LOCAL-WEB.md", "docs/INSTALLER.md", "installer/manager.nsi",
                    "scripts/build_installer.py", "scripts/check_installer.py", "scripts/test_installer.py"}
        self.assertFalse(expected.difference(release.SOURCE))
        self.assertTrue({Path(name).suffix for name in expected} <= release.SOURCE_TEXT)

    def test_review_uses_native_arm64_runners_and_limits_artifacts_to_approved_dispatches(self):
        workflow = (release.ROOT / ".github/workflows/review.yml").read_text(encoding="utf-8")
        matrix = re.findall(r"- runner: (\S+)\s+rust: (\S+)\s+target: (\S+)", workflow)
        self.assertIn(("windows-11-arm", "aarch64-pc-windows-msvc", "windows-arm64"), matrix)
        self.assertIn(("ubuntu-24.04-arm", "aarch64-unknown-linux-gnu", "linux-arm64"), matrix)
        self.assertEqual({target for _, _, target in matrix}, set(release.TARGETS.values()))
        for _, host, target in matrix:
            self.assertEqual(release.TARGETS[host], target)
        self.assertIn("github.event.repository.private == false", workflow)
        self.assertIn("inputs.approved && inputs.reviewed_sha == github.sha", workflow)
        self.assertIn("github.ref_type == 'branch'", workflow)
        self.assertIn("github.ref_name == github.event.repository.default_branch", workflow)
        self.assertIn("if: github.event_name == 'workflow_dispatch'\n        uses: actions/upload-artifact@", workflow)
        self.assertIn("endsWith(matrix.target, '-arm64') && 'arm64' || 'x64'", workflow)
        self.assertIn("scripts/release.py test --target", workflow)

    def test_prune_uses_each_finished_artifact_after_a_partial_build(self):
        workflow = (release.ROOT / ".github/workflows/prune-artifacts.yml").read_text(encoding="utf-8")
        self.assertIn("types: [completed]", workflow)
        self.assertNotIn("workflow_run.conclusion == 'success'", workflow)
        self.assertIn("if (!names.has(name)) continue", workflow)
        self.assertIn("owner.status === 'completed'", workflow)
        self.assertIn("owner.run_number < run.run_number", workflow)
        self.assertIn("owner.head_branch === run.head_branch", workflow)
        targets = re.findall(r"'((?:windows|linux|macos)-(?:x64|arm64))'", workflow)
        self.assertCountEqual(targets, set(release.TARGETS.values()))
        self.assertIn("windows-arm64", targets)
        self.assertIn("linux-arm64", targets)

    def test_archives_old_registry_files_with_safe_paths_and_checksum(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            notice = root / "LICENSE"
            notice.write_text("Example terms", encoding="utf-8")
            os.utime(notice, (1, 1))
            files = {"third-party/example/LICENSE": notice}
            archive(root, "review", files, "example MIT\n")
            package = root / "review.zip"
            with ZipFile(package) as bundle:
                self.assertEqual(bundle.read("review/third-party/example/LICENSE"), b"Example terms")
                self.assertEqual(bundle.read("review/third-party/packages.txt"), b"example MIT\n")
                self.assertIsNone(bundle.testzip())
            digest = hashlib.sha256(package.read_bytes()).hexdigest()
            self.assertEqual((root / "review.zip.sha256").read_text(), f"{digest}  review.zip\n")
            with self.assertRaises(FileExistsError):
                archive(root, "review", files)

    def test_source_bytes_ignore_platform_newlines_file_modes_and_times(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            versions = []
            for number, newline in enumerate((b"\n", b"\r\n")):
                folder = root / str(number)
                folder.mkdir()
                code = folder / "code.rs"
                code.write_bytes(b"fn main() {}" + newline)
                assets = {f"assets/sample.{ext}": folder / f"sample.{ext}" for ext in ("png", "ttf", "ico")}
                for asset in assets.values():
                    asset.write_bytes(b"\x89PNG\r\n\x1a\n" if asset.suffix == ".png" else b"\x00\r\n")
                os.utime(code, (1, 1) if not number else (10**9, 10**9))
                code.chmod(0o755 if number else 0o644)
                archive(folder, "source", {"src/code.rs": code, **assets}, source=True)
                versions.append((folder / "source.zip").read_bytes())
                with ZipFile(folder / "source.zip") as bundle:
                    for name, asset in assets.items():
                        self.assertEqual(bundle.read(f"source/{name}"), asset.read_bytes())
                    self.assertEqual(bundle.read("source/src/code.rs"), b"fn main() {}\n")
            self.assertEqual(*versions)

    def test_rejects_machine_paths_and_unsafe_entries(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            file = root / "README.md"
            file.write_bytes(b"public")
            with self.assertRaises(SystemExit):
                archive(root, "review", {"../unsafe":file})
            file.write_bytes(os.fsencode(release.ROOT / "private"))
            with self.assertRaises(SystemExit):
                archive(root, "review", {"README.md":file})
            file.write_bytes(str(release.ROOT / "private").encode("utf-16-le"))
            with self.assertRaises(SystemExit):
                archive(root, "review", {"README.md":file})
            self.assertFalse((root / "review.zip").exists())

    def test_rejects_private_values_in_allowed_files_before_writing_any_archive(self):
        sample = hashlib.sha256(b"synthetic archive fixture").hexdigest()
        samples = (
            "Authorization: Bearer " + sample,
            "EXAMPLE_API_KEY=" + sample,
            json.dumps({"access_token": sample}),
            "https://example.invalid/file?token=" + sample,
            "-----BEGIN " + "PRIVATE KEY-----",
            "https://" + "fixture:fixture@proxy.invalid",
            "C:" + "\\Users\\" + "temporary\\build.rs",
            "/home/" + "temporary/compile.rs",
        )
        with TemporaryDirectory() as temp:
            root = Path(temp)
            for text in samples:
                for codec in ("utf-8", "utf-16-le"):
                    with self.subTest(kind=samples.index(text), codec=codec):
                        file = root / "README.md"
                        file.write_bytes(text.encode(codec))
                        name = f"review-{samples.index(text)}-{codec}"
                        with self.assertRaises(SystemExit) as failure:
                            archive(root, name, {"README.md": file})
                        self.assertNotIn(text, str(failure.exception))
                        self.assertFalse((root / f"{name}.zip").exists())
            public = (
                "pub const ACCESS_TOKEN_REQUIRED: bool = true;",
                "let token = self.token.as_deref().ok_or(Error::Missing)?;",
                "fn read_profile_settings_and_refresh_session_status() {}",
                f'checksum = "{sample}"',
                f'https://example.invalid/users/maintainer/releases/package-{sample}.zip',
            )
            file.write_text("\n".join(public), encoding="utf-8")
            archive(root, "public", {"README.md": file})
            self.assertTrue((root / "public.zip").is_file())

    def test_native_review_archive_layout_and_optional_source(self):
        for host, target, suffix, platform in (
            ("x86_64-pc-windows-msvc", "windows-x64", ".exe", "win-amd64"),
            ("aarch64-pc-windows-msvc", "windows-arm64", ".exe", "win-arm64"),
            ("aarch64-unknown-linux-gnu", "linux-arm64", "", "linux-aarch64"),
        ):
            with self.subTest(target=target):
                self.check_review(host, target, suffix, platform)

    def check_review(self, host, target, suffix, platform):
        with TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            crates = {"crimson-manager":root, "crimson-desktop":root / "desktop"}
            for name, crate in crates.items():
                folder = crate / "target/release"
                folder.mkdir(parents=True)
                (folder / (name + suffix)).write_bytes(b"native fixture")
            (root / "README.md").write_bytes(b"source")

            def command(*args, **kwargs):
                if args[:2] == ("git", "rev-parse"):
                    return str(root) if args[-1] == "--show-toplevel" else "reviewed"
                if args[:2] == ("git", "ls-files"):
                    return "README.md"
                if args[-1] == "--version":
                    self.assertEqual(args[0].name, "crimson-manager" + suffix)
                    return "1.2.3"
                if "-c" in args:
                    self.assertEqual(args[0], "fixture-python")
                    return platform
                return ""

            def notices(triple):
                self.assertEqual(triple, host)
                return {}, "example MIT\n"

            with patch.multiple(release, ROOT=root, CRATES=crates, DOCS=("README.md",),
                                run=command, inputs=lambda: {"README.md"}, test=lambda: None,
                                notices=notices, version=lambda: "1.2.3"), \
                    patch("sysconfig.get_platform", return_value=platform), \
                    patch("shutil.which", return_value="fixture-python") as fixture:
                release.review("reviewed", host, target, source=True)
                if target.endswith("-arm64"):
                    fixture.assert_called_once_with("python.exe" if suffix else "python3")
            out = root / "release" / target
            name = f"crimson-manager-1.2.3-{target}"
            with ZipFile(out / f"{name}.zip") as bundle:
                for executable in crates:
                    info = bundle.getinfo(f"{name}/{executable}{suffix}")
                    self.assertEqual(info.external_attr >> 16, 0o100755)
                self.assertEqual(bundle.read(f"{name}/third-party/packages.txt"), b"example MIT\n")
            with ZipFile(out / "crimson-manager-1.2.3-source.zip") as bundle:
                self.assertEqual(bundle.namelist(), ["crimson-manager-1.2.3-source/README.md"])

    def test_experimental_reviews_reject_mismatched_toolchains_and_fixture_interpreters(self):
        for host, target, platform in (
            ("aarch64-pc-windows-msvc", "windows-arm64", "win-arm64"),
            ("aarch64-unknown-linux-gnu", "linux-arm64", "linux-aarch64"),
        ):
            with self.subTest(target=target), patch("sysconfig.get_platform", return_value=platform), \
                    patch("shutil.which", return_value="fixture-python"), \
                    patch.object(release, "run", return_value="x86_64") as command:
                with self.assertRaisesRegex(SystemExit, "native builder"):
                    release.require_native("x86_64-unknown-linux-gnu", target)
                with self.assertRaisesRegex(SystemExit, "Python"):
                    release.require_native(host, target)
                command.return_value = platform
                with patch("sysconfig.get_platform", return_value="x86_64"), self.assertRaisesRegex(SystemExit, "Python"):
                    release.require_native(host, target)
                with patch("shutil.which", return_value=None), self.assertRaisesRegex(SystemExit, "Python"):
                    release.require_native(host, target)


class DependencyTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.pkgs = []

    def package(self, name, license, **files):
        folder = self.root / name
        folder.mkdir()
        for path, data in files.items():
            (folder / path).write_bytes(data)
        self.pkgs.append({"name":name, "version":"1.0.0", "manifest_path":str(folder / "Cargo.toml"),
                          "license":license, "license_file":None, "source":"registry+fixture"})
        return folder

    def notices(self):
        with patch.object(release, "run", return_value=json.dumps({"packages":self.pkgs})):
            return release.notices("aarch64-apple-darwin")

    def test_metadata_respects_cargo_network_policy_and_keeps_the_lock(self):
        for host in release.TARGETS:
            with self.subTest(host=host), patch.object(release, "run", return_value='{"packages":[]}') as command:
                release.notices(host)
                self.assertEqual(command.call_count, 2)
                for call in command.call_args_list:
                    self.assertIn("--locked", call.args)
                    self.assertEqual(call.args[call.args.index("--filter-platform") + 1], host)
                    self.assertNotIn("--offline", call.args)
                    self.assertNotIn("env", call.kwargs)

    def apple_crate(self, name, version, revision):
        folder = self.package(name, "MIT")
        dispatch = name == "dispatch"
        self.pkgs[-1].update(
            version=version, source="registry+https://github.com/rust-lang/crates.io-index",
            authors=["Steven Sheldon"] if dispatch else [],
            repository="http://github.com/SSheldon/rust-dispatch" if dispatch else "https://github.com/madsmtm/objc2",
        )
        vcs = {"git": {"sha1": revision}, "path_in_vcs": "" if dispatch else "crates/" + name}
        (folder / ".cargo_vcs_info.json").write_text(json.dumps(vcs), encoding="utf-8")
        return folder

    def test_objc2_notices_follow_the_exact_upstream_revision(self):
        old = "5237cbf081d04ef75a1f6a207b4018e7c1ae7438"
        folder = self.apple_crate("objc2", "0.5.3", old)
        texts, index = self.notices()
        self.assertIn(f"madsmtm/objc2/blob/{old}/LICENSE.txt", index)
        self.assertIn("Copyright (c) Steven Sheldon",
                      texts["third-party/objc2-0.5.3/LICENSE.txt"].read_text(encoding="utf-8"))
        (folder / ".cargo_vcs_info.json").write_text('{"git":{"sha1":"changed"}}', encoding="utf-8")
        with self.assertRaisesRegex(SystemExit, "objc2"):
            self.notices()

    def test_new_objc2_notices_keep_apple_sdk_explanation_and_mit_terms(self):
        revision = "d7d2fa23ceaa5e6096c923b081040e5d81b3b9df"
        self.apple_crate("objc2", "0.6.5", revision)
        texts, index = self.notices()
        self.assertIn(f"madsmtm/objc2/blob/{revision}/LICENSE.md", index)
        self.assertIn("Apple SDKs", texts["third-party/objc2-0.6.5/LICENSE.md"].read_text(encoding="utf-8"))
        self.assertIn("Permission is hereby granted",
                      texts["third-party/objc2-0.6.5/LICENSE-MIT.txt"].read_text(encoding="utf-8"))

    def test_dispatch_notice_requires_the_reviewed_version_source_and_author(self):
        revision = "82d6c7a5b75dc0c71c3f46f87bb6c16a476f7748"
        self.apple_crate("dispatch", "0.2.0", revision)
        texts, index = self.notices()
        notice = texts["third-party/dispatch-0.2.0/NOTICE"].read_text(encoding="utf-8")
        self.assertIn("Steven Sheldon", notice)
        self.assertIn(revision, notice)
        self.assertIn("metadata", index)
        self.assertNotIn("Copyright (c)", notice)
        self.assertIn("THE SOFTWARE IS PROVIDED",
                      texts["third-party/dispatch-0.2.0/LICENSE-MIT.txt"].read_text(encoding="utf-8"))
        for change in ({"version":"0.2.1"}, {"authors":[]}, {"repository":"https://example.invalid"},
                       {"license":"Apache-2.0 AND MIT"}):
            with self.subTest(change=change), patch.dict(self.pkgs[0], change):
                with self.assertRaisesRegex(SystemExit, "dispatch"):
                    self.notices()

    def test_only_allowed_generic_terms_are_copied_from_locked_dependencies(self):
        self.package("egui", "MIT OR Apache-2.0", NOTICE=b"Original attribution")
        self.package("accesskit_winit", "Apache-2.0")
        self.package("clipboard-win", "BSL-1.0")
        self.package("ring", "Apache-2.0 AND ISC", LICENSE=b"Both terms", **{"LICENSE-other":b"Details"})
        serde = self.package("serde", "MIT OR Apache-2.0",
                             **{"LICENSE-APACHE":b"Apache", "LICENSE-MIT":b"Attribution for serde only"})
        error = self.package("error-code", "BSL-1.0", LICENSE=b"Boost")
        standards = {"Apache-2.0":hashlib.sha256(b"Apache").hexdigest(),
                     "BSL-1.0":hashlib.sha256(b"Boost").hexdigest()}
        with patch.object(release, "STANDARD_HASHES", standards, create=True):
            texts, index = self.notices()
        for crate in ("egui", "accesskit_winit"):
            self.assertEqual(texts[f"third-party/{crate}-1.0.0/LICENSE-APACHE"], serde / "LICENSE-APACHE")
            self.assertNotIn(f"third-party/{crate}-1.0.0/LICENSE-MIT", texts)
        self.assertEqual(texts["third-party/clipboard-win-1.0.0/LICENSE-BOOST"], error / "LICENSE")
        self.assertIn("third-party/egui-1.0.0/NOTICE", texts)
        self.assertIn("third-party/ring-1.0.0/LICENSE-other", texts)
        self.assertEqual(len(index.splitlines()), len(self.pkgs))
        self.assertIn("serde-1.0.0/LICENSE-APACHE", index)
        self.assertNotIn(str(self.root), index)

    def test_missing_or_changed_standard_text_fails_review(self):
        self.package("egui", "MIT OR Apache-2.0")
        with self.assertRaisesRegex(SystemExit, "egui"):
            self.notices()
        self.package("serde", "MIT OR Apache-2.0", **{"LICENSE-APACHE":b"Unverified attribution"})
        with self.assertRaisesRegex(SystemExit, "serde"):
            self.notices()

    def test_unrecognized_missing_terms_require_review(self):
        self.package("custom", "Apache-2.0 AND MIT", COPYRIGHT=b"Attribution alone")
        with self.assertRaisesRegex(SystemExit, "custom"):
            self.notices()

    def test_explicit_license_file_cannot_escape_package(self):
        self.package("custom", None)
        (self.root / "external").write_text("Private", encoding="utf-8")
        self.pkgs[0]["license_file"] = "../external"
        with self.assertRaisesRegex(SystemExit, "custom"):
            self.notices()

    def test_supplier_must_be_locked_in_the_same_registry(self):
        self.package("clipboard-win", "BSL-1.0")
        self.package("error-code", "BSL-1.0", LICENSE=b"Other registry")
        self.pkgs[-1]["source"] = "registry+elsewhere"
        with self.assertRaisesRegex(SystemExit, "clipboard-win"):
            self.notices()
