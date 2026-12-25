# Tangent Sync

Tangent Sync keeps a person's browser the same on all their devices. Everything is encrypted on the device, so the
server stores and orders changes that it can't read. The [protocol](../docs/sync-protocol.md) is a public standard:
it says how records are encrypted, merged and sent, and is enough to write another client or server.

## Parts

| Folder | What it is |
|---|---|
| [`client`](client/) | The library: merges records, encrypts them and tracks what the server accepted |
| [`chromium`](chromium/README.md) | The bridge between Chromium's sync processors and the library |
| [`browser`](browser/README.md) | Accounts, connections and cookies in the browser, and how to try it with two devices |
| [`server`](server/README.md) | The reference server, a Cloudflare Worker, and how to run your own |
| [`tangent-chromium/browser/sync`](../tangent-chromium/browser/sync/) | The stores that record each edit where the data lives |

## What syncs

Sync is on or off for all regular profiles of a device, including those that are never opened there. Incognito never syncs.

| What | When it's sent |
|---|---|
| Profiles, spaces, pinned tabs, favorites, folders, bookmarks, saved Split Views | At once |
| Passwords, addresses, cards without the security code, IBANs | At once |
| What was typed into forms | Within 5 minutes and on leaving Tangent. Deleting it, at once |
| Settings, search engines, site permissions, zoom per site, dictionary, themes | At once |
| Extensions: which are installed, on or off, pinned, their site access and shortcuts, and what they save with `storage.sync` | At once |
| Open tabs of each device | Two seconds after a change. A list that keeps changing is read every 30 seconds and waits for the shared upload every 5 minutes. The last one, on leaving Tangent |
| Archived tabs and history, 90 days | Within 5 minutes and on leaving Tangent. Bringing a tab back or deleting something, at once |
| Cookies, so that sign-ins carry over | Signing in and out, removed cookies and the first change of a cookie, at once. After that the same cookie at most every 5 minutes |

- **Cookies** are a choice of their own, for everything or for one site.
- **Open tabs** of other devices are shown in a list. Receiving one never changes the tabs here.
- **Archived tabs** belong to the history. Bringing one back or deleting it takes it out of the archive on every device.
- **Extensions** are installed on other devices only if they come from the Chrome Web Store. An extension's own sign-in isn't synced.
- **Deleting a space** asks on another device if its tabs are open there. Deleting a profile moves its spaces to another profile first.
- **Not synced:** sign-ins that a site ties to one device, sites' offline databases, downloads, the reading list, card security codes.
  Tangent has no store for passkeys. They stay with Apple Passwords, a phone or a password manager.

A site can't tell the browser that somebody signed in. Tangent goes by a password, passkey or sign-in page being used, followed by new
cookies that page scripts can't read. When unsure, it treats the change as the site's own, and other devices stay as they were.

What other devices replaced or deleted in the last 30 days, and changes made here that lost, can be brought back under
**Bring back earlier data** in the account sheet.

## When things go wrong

| What happens | Result |
|---|---|
| Forgot the password | Any two of recovery key, signed-in device and email set a new one. Nothing is lost |
| Forgot the password, no recovery key, no device | Nobody can open the cloud copy. Ask by email to erase the account. After 7 days the address is free again |
| Lost or stolen device | Sign it out from another device or by email, and change the password. Files already on it remain there |
| Stolen while unlocked | As above, then replace the master key and change the passwords that matter most |
| Password leaked | Not enough to get in. Change it |
| Someone else has the email address | They can't read anything. They can sign devices out or ask to erase the account. Signing in within 7 days cancels that |
| Password and email both stolen | The thief can read the data until signed out, and can't replace the recovery key, email address or master key for 7 days |
| Lost access to the email address | Change it with the password and recovery key on a signed-in device. Without the recovery key it takes 7 days |
| Signed out from another device | Local data and unsent edits stay. Sign in to the same account to go on |
| Two devices edit the same thing offline | The later edit wins, and the other can be restored for 30 days |
| A device is off for a year | It catches up. Nothing deleted comes back |
| A release damages data | The server stops that version. It asks for an update, works by itself until then, and sends its changes afterwards |
| The server loses data, or is restored from a backup | Devices upload what's missing |

The protocol has the exact rules: [proofs](../docs/sync-protocol.md#62-what-needs-which-proof),
[waiting periods](../docs/sync-protocol.md#63-waiting-periods), [signing out](../docs/sync-protocol.md#64-signing-out-and-losing-access),
[replacing the store](../docs/sync-protocol.md#56-replacing-the-store) and [what isn't covered](../docs/sync-protocol.md#10-security).

## Checks

`sync/check.sh` checks the library, the bridge, simulated browsers, the protocol's test vectors, the account rules and the server.
It needs Rust, Node 24 or newer and `python3`, and `npm ci` in `sync/server`. No browser build is needed.

| Command | What it does |
|---|---|
| `sync/check.sh` | The daily checks, with new random histories each time |
| `sync/check.sh long` | Many more histories, then breaks each rule on purpose and expects a failure |
| `sync/check.sh browsers` | Only the simulated browsers. `SEED=<number> RUNS=1` repeats one history |
| `sync/check.sh rules --since <commit>` | Breaks the rules in the files that changed |
| `sync/check.sh against <commit>` | Mixes that version with this one. Without a commit, every version in `sync/versions` |

A successful upload only proves that the server accepted the records. A change to a store also needs the
[browser checks](browser/README.md#checks), which look at the receiving device and again after a restart.
A missing file must never lead to a deletion on another device.
