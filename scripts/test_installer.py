"""Portable-to-setup checks. The Windows installation exercise is documented separately."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

import build_installer as installer


class SetupInputTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.archive = self.root / "crimson-manager-0.1.0-alpha.2-windows-x64.zip"

    def package(self, extra=()):
        with ZipFile(self.archive, "w") as z:
            for name in ["README.md", "LICENSE", "NOTICE", "third-party/packages.txt", *extra]:
                z.writestr(f"{self.archive.stem}/{name}", b"fixture")
        digest = sha256(self.archive.read_bytes()).hexdigest()
        self.archive.with_suffix(".zip.sha256").write_text(f"{digest}  {self.archive.name}\n")

    def test_refuses_changed_input_before_compiling(self):
        self.package()
        with self.archive.open("ab") as out:
            out.write(b"changed")
        with self.assertRaisesRegex(ValueError, "digest"):
            installer.unpack(self.archive, self.root / "work")

    def test_only_expected_portable_members_can_enter_setup(self):
        for path in ["../spill", "readme.md", "helper.exe", "third-party/file.exe",
                     "third-party/CON", "third-party/$INSTDIR", "third-party/a:b"]:
            with self.subTest(path=path):
                self.package([path])
                with TemporaryDirectory() as tmp, self.assertRaisesRegex(ValueError, "member"):
                    installer.unpack(self.archive, Path(tmp))

    def test_windows_x64_binary_pair_required(self):
        self.package()
        with self.assertRaisesRegex(ValueError, "missing"):
            installer.unpack(self.archive, self.root / "work")

    def test_uninstaller_only_names_files_in_this_archive(self):
        commands = installer.removals(["README.md", "third-party/pkg/LICENSE"])
        self.assertEqual(commands.splitlines(), [
            r'Delete "$INSTDIR\README.md"',
            r'Delete "$INSTDIR\third-party\pkg\LICENSE"',
            r'RMDir "$INSTDIR\third-party\pkg"',
            r'RMDir "$INSTDIR\third-party"',
        ])
