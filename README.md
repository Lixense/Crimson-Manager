# Crimson Manager

Use a local desktop app or an MCP client to manage Crimson Browser profiles. The
Rust CLI handles account pairing and runs the MCP server over standard input and
output. The desktop app uses the same profile database and permissions. Its
egui interface draws to a native CPU surface and sleeps between events. A
single Python companion runs while the app has open profiles. Each profile
uses its own browser session, SDK lease, data directory and lock.

**Alpha preview.** The manager, the Python SDK and the browser are separate
downloads. Running a browser requires an active Crimson license. This repository
contains the manager and its companion. It does not include a browser or grant
access to a subscription.

## Get the manager

This Windows x64 preview comes as a portable ZIP. Before extracting, compare
its SHA-256 with the matching checksum file. On Windows you can use
`Get-FileHash -Algorithm SHA256 <archive>`.
The preview executables do not carry an Authenticode signature. Keep both
executables together and start `crimson-desktop.exe` for the graphical app.

### First run

Select **Continue with Crimson**. Sign in on the official website, compare
the codes and approve the permissions you need. The code expires after five
minutes. Manager recognizes the active subscription and prepares the SDK and
signed browser automatically. This desktop flow requires no terminal or
license-key entry.

The first download can take several minutes. This preview checks a private
[Python 3.12.16 runtime](https://github.com/astral-sh/python-build-standalone/releases/tag/20261215)
against its pinned SHA-256 before extracting it. It uses the operating system's
tar utility. The app installs `crimsonbrowser==0.2.0.dev3` and
`playwright==1.62.0` from PyPI in an isolated environment. The SDK verifies
the release catalog and archives for Chromium `159.0.8154.112-alpha.5`.

Under **Settings** you can change automatic downloads, updates, profile
defaults, motion, hover feedback, sound and volume. Sounds start off.
Changing a default leaves existing profiles alone. Turning automatic updates
off stops the public version check during setup. You can still use **Check
versions**. If the latest browser needs a newer SDK, Manager keeps your
installed browser and explains which component needs an update.

For an additional authenticity check, place the release's
`manager-release.json` and `manager-release.json.sig` next to your ZIP.
From a trusted source checkout, run `python scripts/verify.py <path-to-zip>`
with Python 3.11+ and the cryptography package. The verifier uses the
[independently published SDK trust policy](https://github.com/Lixense/Crimson/blob/19eb8265f5418f347a07cbff6b4b0b2169816a0a/python/src/crimson/data/release-trust.json).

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
windres for the executable icon. Select Rust’s bundled linker in PowerShell before building.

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

## Profiles and assistants

1. Select **New profile**. Choose a name, avatar, locale and whether to show a
   browser window. Only a running browser uses a live slot.
2. Start a profile with the play icon. Approve both `sessions.read` and
   `sessions.manage` for desktop controls. The Running tab includes open
   profiles outside the current search results. Choose **Stop browser** to
   release a session.
3. For an assistant, select **Access & apps → Set up assistant**. Choose
   **Connect assistant** and approve only the scopes it needs on the website.
   Use **Copy MCP configuration** in the app and paste it into your assistant's
   local MCP settings. Keep both executables in the same directory.

Each client controls its own sessions. The first launch starts the Python
and Playwright processes. The last close releases them. A driver failure
may close the other profiles using that driver. Check capacity before
reopening. Use **Browser & SDK** to check or update your browser with
sessions closed. A release that needs a newer SDK requires a compatible
Manager or SDK upgrade.

If you prefer a terminal, run `crimson-manager pair manager` for the desktop
and `crimson-manager pair mcp` for the assistant. Review each in
[Access & apps](https://www.crimsonbrowser.com/dashboard#access).
`crimson-manager setup <absolute-python-path>` prepares a managed SDK using a
trusted Python 3.11 or 3.12 base interpreter. For an existing SDK environment
use `crimson-manager python <absolute-python-path>`. See the
[integration guide](docs/integration.md) for permissions and troubleshooting.

For clients that use a JSON configuration and can locate `crimson-manager`
on PATH, add the following entry. Other clients can use the same command
and argument in their local MCP settings.

```json
{
  "mcpServers": {
    "crimson": { "command": "crimson-manager", "args": ["mcp"] }
  }
}
```

Try asking the assistant to check available browser capacity and list saved
profiles. Approve only `usage.read` and `profiles.read` for those two tasks.
Session management is a separate permission.

## Permissions

Grant only the scopes you want the client to use.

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

`browser_release` and `integration_guide` use public information. A person
pairs the desktop app and selects or installs the SDK in the app or terminal.
Close all local
Manager and MCP sessions before changing Python or installing the browser.
The tools do not accept scripts, browser switches or arbitrary filesystem paths.

Only Manager can request `sdk.activate`, with `sdk.write`. This consent
also enables separately approved MCP clients on the same account to request
downloads or start sessions within their own permissions. The issuer checks
the current account and license. Purchase and upgrade through the
[website dashboard](https://www.crimsonbrowser.com/dashboard#billing).

The operating system's credential store holds the two app connections
separately. The SDK receives a purpose-specific authorization in memory.
The browser's profile data remains local. An assistant with
`profiles.read` can see profile names and settings. Its client may forward
tool results to its provider. Use descriptive names without sensitive data.
Treat the account’s local files as sensitive. Revoke access in the dashboard.
`crimson-manager forget manager` and `crimson-manager forget mcp` remove local
credentials independently. They leave profiles and server grants in place.

## Project

- [Contributing, tests and release checks](CONTRIBUTING.md)
- [Security reporting](SECURITY.md)
- [Companion protocol](sdk/README.md)
- [MIT license for code](LICENSE) and [artwork and dependency notices](NOTICE)
