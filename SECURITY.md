# Security

Report suspected security issues privately through this repository’s security
advisory form if available. Otherwise email [Crimson support](mailto:support@crimsonbrowser.com)
with the affected version, operating system, a description of the impact and
a minimal example using synthetic data. Ask for a private channel before
sharing additional diagnostics. Avoid posting sensitive reports in public issues.

Never send a license key, pairing code, credential, grant identifier, profile
archive, browser data, database, cookies or an unredacted log. If you suspect
a connection was exposed, revoke it in [Access & apps](https://www.crimsonbrowser.com/dashboard#access).
Remove the local pairing using `crimson-manager forget manager` or
`crimson-manager forget mcp`. Contact support about a compromised license.

## Local trust boundary

- Run the manager with the signed-in user’s privileges. Select only a trusted
  Python interpreter. Keep the SDK environment and application data directory
  private to that user.
- Pair the desktop and MCP clients individually. Review each scope. A client
  with session access can start browsers under your license and consume slots.
- Open the [local web view](docs/LOCAL-WEB.md) only in a trusted browser.
  Keep its link private. End the view before sharing a screen or switching
  users. The web view has no billing or browser launch controls.
- Protect the installed manager and its local files. Separate profile directories
  support isolation within a user account. Users who need an operating-system
  security boundary should use separate OS accounts.
- Verify the official source and published checksums before running downloads.
  A checksum alone cannot authenticate an untrusted download location.

Report against the latest reviewed preview. Earlier alpha builds have no
separate maintenance branch.
