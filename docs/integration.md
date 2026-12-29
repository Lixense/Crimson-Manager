# Using Crimson locally

1. Open Crimson Manager and choose **Continue with Crimson**. Sign in on the website and compare the codes. A person must approve the connection. Keep pairing codes, passwords and keys out of chat.
2. For automatic browser setup, grant Manager `sdk.write` and `sdk.activate`. It recognizes the subscription and prepares the SDK and signed browser. If downloads are disabled in Settings, approve an individual download. Select **Access & apps → Set up assistant → Connect assistant** and approve its scopes separately. For read-only access choose the two scopes `usage.read` and `profiles.read`.
3. Check `sdk_status`, then use `browser_install` to fetch the SDK's signed browser release. Close running sessions first. A newer public catalog version can require an SDK update.
4. Choose **Copy MCP configuration** in Manager. Configure the AI client's local stdio server with the absolute path to `crimson-manager` as the command and `["mcp"]` as the arguments. App pairing credentials stay in the OS keyring. MCP uses standard input and output. The optional [web view](LOCAL-WEB.md) opens a temporary loopback listener only when requested.
5. Use `profiles_list`, `profile_create` and `profile_update` to manage local names, avatars, optional locales and headless mode. Browser data stays on this device. A client with `profiles.read` can forward profile names and settings to its AI provider. Use `session_start` with the returned profile ID, and `session_stop` when done. Only sessions started in the same manager or MCP process are controllable there. Closing it ends its sessions.

The dashboard reports the primary license's server limits. The local manager caps each process at 16 concurrent browsers. The server may allow fewer. A free trial lasts 60 days with one browser and two contexts. Connections expire after seven days. Revoke an app from Access & apps at any time.

## Common errors

- `pairing_required` means the connection expired, was revoked or has not been set up. Reconnect in Access & apps.
- `permission_denied` means that the user did not approve the required scope. Review the connection in the dashboard.
- `active_license_required` means the server found no current grant. Open the account portal.
- `configure_python_first` means finish setup in Browser & SDK. An assistant cannot choose an executable.
- `seat_limit_reached` means all browser slots are occupied. Close an unused browser.
- `seat_churn_limit_reached` means you’ve reached the limit for new browser starts. Check `usage_limits.starts_reset_at` and try again after that time.
- `close_sessions_first` means close active browsers in all local Manager and MCP clients. If you see `sdk_busy`, wait for setup or installation to finish.
- `activation_denied` means check the Manager approval and the specific permissions granted to this client. Pair the app again if necessary.
- `rate_limited` means wait for the next minute before calling another tool.
- `network_unavailable` means the service could not be reached. Existing browser leases are governed by the SDK. A failed check grants no new capacity.

Keep passwords, API keys, email links, cookies and browser data out of tool arguments. Billing changes and account deletion are unavailable here. See the [official documentation](https://www.crimsonbrowser.com/docs).
