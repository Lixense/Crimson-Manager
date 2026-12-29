# Local web view

In Crimson Manager, sign in, open **Access & apps** and select **Open web view**.
Your default browser opens a private dashboard on this computer. With the
desktop pairing already approved, you can also run `crimson-manager web`
from an interactive terminal. Keep the app or terminal open while you work.

- **Profiles** shows the same saved profiles as the desktop. Search by name,
  move between pages of 100 and select a row for details. Use **Refresh** to
  see changes made in another window. Refresh the desktop after editing here.
- **New profile** and **Edit profile** let you change the name, avatar, locale
  and launch mode. Stop local browsers before editing. If another window
  changed a profile, refresh and review its latest settings before saving.
- The dashboard needs permission to view profiles. Saving requires profile
  write access. Your plan, capacity and SDK setup status appear only with
  their corresponding read permissions. The usage totals come from your
  account. Use the desktop to start or stop sessions, install updates and
  manage assistant access. Plan changes stay on the Crimson website.

## Ending access

Select **End web view** in the tab or the desktop to end access. A terminal
session also ends with Ctrl+C. The server stops after 15 minutes at most.
Close the tab on a shared computer. Ending access elsewhere does not remove
information already displayed. Reloading the page clears its connection.
Use **Open web view** again to start a fresh one.

## Privacy and limits

The listener binds to a random port on IPv4 loopback only. Do not forward
it, put it behind a proxy or share the launch link. A single-use local
capability in the URL fragment expires after one minute. The tab removes
it from the address bar and exchanges it for an in-memory session. The page
receives no Manager account credential, license key or SDK grant.

The Rust service checks the host, origin and local session before serving
profile data. It confirms the original Manager pairing and required scopes
with Crimson on each operation. A view permits up to 30 operations per
minute, subject to the account service's shared rate limits. Profile data
stays on your computer. Use a trusted browser and extensions with this
view, as you would for any private local dashboard.
