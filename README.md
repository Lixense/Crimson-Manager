<p align="center">
  <a href="https://github.com/Lixense/Crimson-Manager/releases/tag/v0.1.0-alpha.2">
    <img src="docs/media/crimson-manager.png" width="100%" alt="Crimson Manager — Profiles, sessions and MCP">
  </a>
</p>

<p align="center">
  <strong><a href="https://github.com/Lixense/Crimson-Manager/releases/download/v0.1.0-alpha.2/crimson-manager-0.1.0-alpha.2-windows-x64-setup.exe">Install for Windows x64</a></strong>
  &nbsp; · &nbsp; <a href="#open-the-local-web-view">Web view</a>
  &nbsp; · &nbsp; <a href="#connect-an-assistant">Connect an assistant</a>
  &nbsp; · &nbsp; <a href="https://github.com/Lixense/Crimson">Crimson Browser SDKs</a>
  &nbsp; · &nbsp; <a href="#build-from-source">Build from source</a>
</p>

**Mastering the ordinary.** Crimson Manager is part of [Crimson](https://github.com/Lixense/Crimson), a stealth Chromium browser built to be ordinary.

**Crimson Manager** keeps your local Crimson browser profiles in one place. Create a profile, sign in once, open it when you need it, and see which sessions are running from one simple window. An optional local MCP server lets an assistant manage local profiles with permissions you choose.

## Get the manager

The [Alpha 2 preview](https://www.crimsonbrowser.com/manager) includes one installer for Windows x64. It adds both programs and a Start menu shortcut for your Windows account. You need an active trial or subscription to run the Crimson browser preview.

1. **Run setup.** [Verify your download](https://www.crimsonbrowser.com/manager#verify), choose **Install**, then open **Crimson Manager** from Start.
2. **Choose Continue with Crimson.** Sign in on the website. Check that the codes match before approving the connection. The code expires after five minutes.
3. **Let Manager finish setup.** It recognizes your plan, installs the SDK and verifies the browser download. The first setup can take several minutes.
4. **Select New profile.** Choose a name, avatar and launch mode. Press the play button to open it.

<details>
<summary><strong>Portable ZIP, download verification and advanced setup</strong></summary>

Prefer a portable copy? [Download the ZIP](https://github.com/Lixense/Crimson-Manager/releases/download/v0.1.0-alpha.2/crimson-manager-0.1.0-alpha.2-windows-x64.zip), extract the entire folder and open `crimson-desktop.exe`. See the [Windows guide](docs/INSTALLER.md) for installation, upgrades and removal.

The preview includes signed release metadata. The executables have no Windows Authenticode certificate. For an offline check, download the [manifest](https://github.com/Lixense/Crimson-Manager/releases/download/v0.1.0-alpha.2/manager-release.json) and [signature](https://github.com/Lixense/Crimson-Manager/releases/download/v0.1.0-alpha.2/manager-release.json.sig) into the download folder. From a trusted checkout, run `python scripts/verify.py <path-to-exe-or-zip>` with Python 3.11+ and `cryptography`. The [public verification key](https://github.com/Lixense/Crimson/blob/19eb8265f5418f347a07cbff6b4b0b2169816a0a/python/src/crimson/data/release-trust.json) is published independently.

Manager verifies the [Python 3.12.16 runtime](https://github.com/astral-sh/python-build-standalone/releases/tag/20261215) before extracting it with the system tar utility. It installs `crimsonbrowser==0.2.0.dev3` and `playwright==1.62.0` in a dedicated environment. To select an existing SDK, open **Browser & SDK → Advanced setup**. See [browser setup and troubleshooting](sdk/README.md).

</details>

## Profiles and sessions

![A local profile table with status, locale, launch controls and details for the selected profile](docs/media/profiles.png)

| Task | Where to go |
| --- | --- |
| Find a saved profile | Press **Ctrl + K** in **Profiles** and search by name. |
| Free a browser slot | Open **Running**, select the session and choose **Stop browser**. Saved profiles use no slots. |
| Check for an update | Use **Browser & SDK → Check versions**. Close active sessions before installing changes. |
| Adjust the experience | In **Settings**, control downloads, updates, launch defaults, motion, hover feedback and sound. |

## Open the local web view

Choose **Access & apps → Open web view** to see your profiles in your default browser. Search by name and check capacity. With profile editing enabled you can create profiles or update idle ones. Use the desktop app to start and stop sessions.

![A local web view showing five saved profiles, usage and the selected profile](docs/media/web.png)

The tab connects only to this computer for up to 15 minutes. Use **End web view** when finished. [See how local access works](docs/LOCAL-WEB.md).

## Connect an assistant

Open **Access & apps → Set up assistant**. Select **Connect assistant**, approve it separately on the website, then choose **Copy MCP configuration**. Paste the result into your assistant's local MCP settings.

You can start with this read-only request. It needs only usage and profile viewing permissions.

> How many browser slots are available? List my saved profiles without opening them.

<details>
<summary><strong>See assistant setup and manual configuration</strong></summary>

![Assistant setup in Crimson Manager with separate approval and Copy MCP configuration controls](docs/media/assistant.png)

If your client supports `mcpServers` and the executable is on PATH, use this entry. Otherwise use the absolute path copied from Manager.

```json
{
  "mcpServers": {
    "crimson": { "command": "crimson-manager", "args": ["mcp"] }
  }
}
```

Manager and MCP control their own sessions. An assistant with profile access may send names and settings to its provider. Keep sensitive details out of names and prompts. You can revoke either connection in [Access & apps](https://www.crimsonbrowser.com/dashboard#access).

<details>
<summary><strong>Permissions and tools</strong></summary>

| Scope | Tools |
| --- | --- |
| `account.read` | `account_status` |
| `usage.read` | `usage_limits` |
| `profiles.read` | `profiles_list` |
| `profiles.write` | `profile_create`, `profile_update` |
| `sessions.read` | `sessions_list` |
| `sessions.manage` | `session_start`, `session_stop` |
| `sdk.read` | `sdk_status` |
| `sdk.write` | `browser_install` |

`browser_release` and `integration_guide` provide public information. A person approves SDK activation in Manager. Assistant tools cannot purchase plans, change billing details, remove an account or run arbitrary commands. [Read the integration guide](docs/integration.md).

</details>

## Build from source

Use Rust 1.95 or newer with Cargo, a native C toolchain, and Python 3.11 or 3.12
with `venv` and `ensurepip`. Run the commands from this directory.

| Target | Requirements |
| --- | --- |
| Windows x64 | Use the x64 MSVC Rust toolchain with Visual Studio C++ Build Tools and the Windows SDK. Install llvm-rc or put rc.exe on PATH. |
| Linux x64 | A desktop session with X11 or Wayland, D-Bus and a running Secret Service provider. |
| Apple Silicon and Intel Mac | macOS 13 or newer for the browser, Xcode Command Line Tools and the native Rust toolchain. |

On Debian or Ubuntu, install the native build dependencies.

```sh
sudo apt-get install build-essential pkg-config libdbus-1-dev libwayland-dev libxkbcommon-dev libx11-dev libx11-xcb-dev libxcb1-dev python3-venv
```

For an alternate Windows GNU build, install a MinGW-w64 C compiler and
windres for the executable icon. Select Rust's bundled linker in PowerShell before building.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
$env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-gnu"
$sysroot = rustc --print sysroot
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = Join-Path $sysroot "lib/rustlib/x86_64-pc-windows-gnu/bin/rust-lld.exe"
$env:RUSTFLAGS = "-Clink-self-contained=yes -Clinker-flavor=ld.lld"
```

Build both programs using the checked-in lockfiles.

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path desktop/Cargo.toml
```

The CLI is `target/release/crimson-manager`. The desktop app is
`desktop/target/release/crimson-desktop`. Windows appends `.exe`. Add the CLI
directory to PATH or use its full path in the commands below.

<details>
<summary><strong>Terminal pairing and local setup</strong></summary>

If you prefer a terminal, run `crimson-manager pair manager` for the desktop
and `crimson-manager pair mcp` for the assistant. Review each in
[Access & apps](https://www.crimsonbrowser.com/dashboard#access).
`crimson-manager setup <absolute-python-path>` prepares a managed SDK using a
trusted Python 3.11 or 3.12 base interpreter. For an existing SDK environment
use `crimson-manager python <absolute-python-path>`. See the
[integration guide](docs/integration.md) for permissions and troubleshooting.

`crimson-manager forget manager` and `crimson-manager forget mcp` remove local credentials independently. Revoke the corresponding connection on the website to remove server access.

</details>

## Project

[Contribute](CONTRIBUTING.md) · [Report a security issue](SECURITY.md) · [MIT license](LICENSE) · [Artwork and dependency notices](NOTICE)
