# Install Crimson Manager on Windows x64

1. Download the Windows setup program from the [Manager page](https://www.crimsonbrowser.com/manager).
   Use the file checker on that page before opening the download. The preview
   uses signed release metadata and has no Windows Authenticode certificate.
2. Close any running Manager and assistant processes before an update. Open
   the setup program and choose **Install**. Only the current Windows account
   receives the app and its Start menu shortcut. No administrator access is
   required.
3. Leave **Open Crimson Manager after installation** selected, or open
   **Crimson Manager** from Start later. Choose **Continue with Crimson**.
   Confirm the matching code on the official site and approve the permissions
   you need. The app then prepares the SDK and checks the browser download.

The portable ZIP remains available for users who prefer extracting the entire
package into one directory. Keep both programs and their support files together.

To remove the installed version, close Manager and its connected assistants,
then select **Crimson Manager** in **Settings → Apps → Installed apps** and
choose **Uninstall**. Local settings, browser installations and saved profiles
are stored separately. Uninstallation does not erase them or revoke an
account approval. Revoke connections in [Access & apps](https://www.crimsonbrowser.com/dashboard#access).

## Build and check a candidate

Use Windows x64, Python 3.11 or newer and [NSIS 3.13](https://nsis.sourceforge.io/Download).
Place `makensis.exe` on PATH or pass its full path with `--makensis`. The
builder expects a reviewed Windows release ZIP and its adjacent `.zip.sha256`.
Run from the standalone Manager checkout, replacing the placeholder.

```sh
python -B scripts/build_installer.py --archive <windows-x64.zip>
python -B -m unittest discover -s scripts -p test_installer.py
```

The builder checks the archive digest, payload names and x64 machine type.
It reuses the desktop icon and writes `-setup.exe` and `-setup.exe.sha256`
beside the ZIP. Use `--output-dir` to choose a fresh review directory. A
checksum sidecar alone does not authenticate a release. Review the payload
and cover the setup program in the signed release manifest before publishing.

For a functional check use a clean Windows QA account, a trusted candidate
and a Python environment with pywin32. Keep the setup program beside its ZIP.

```sh
python -B scripts/check_installer.py --archive <windows-x64.zip>
```

This test installs into a temporary directory on a private desktop. It uses
the account's real app registration and Start menu, so it refuses to run
over an existing installation. It checks the shortcut, program version and
every installed file against the portable archive before and after reinstalling.
It uninstalls and verifies that an unrelated file survives. The silent
`/S` option suppresses the wizard and never launches Manager.
