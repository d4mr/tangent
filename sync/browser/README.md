# Tangent Sync in the browser

The macOS account sheet uses the [Tangent Sync Protocol](../../docs/sync-protocol.md).
The [overview](../README.md) lists what syncs. A build only offers sync when it's given
a server. `scripts/build-chromium.sh` gives it none by default.

## Run a disposable account

Use Node 24 or newer. From the browser checkout, start the in-memory [reference server](../server/README.md).

```sh
(cd sync/server && npm ci && PORT=53613 npm run local)
```

In another terminal, build a non-official browser with the loopback service. Use a separate test profile and synthetic data.

```sh
TANGENT_LOCAL_LAB=1 TANGENT_SYNC_ORIGIN=http://127.0.0.1:53613 ./scripts/build-chromium.sh chrome
TANGENT_PROFILE_DIR="$(mktemp -d)" ./scripts/run-tangent.sh --tangent-sync-lab
```

Open **Settings → General → Sync → Tangent Account**. The same sheet is available from
the command palette when the service is enabled. A build without a service shows the reason
in Settings and never asks for credentials. Use an example address, such as
`ada@example.com`. Read the six-digit code from the server's test mailbox.

```sh
curl http://127.0.0.1:53613/test/mail -d '{"to":"ada@example.com"}'
```

Choose a unique test password and save the recovery key shown after signup. Create a space
and change its name. Keep the server running and repeat the run command with a fresh
temporary directory for the second device. Choose **Sign in instead**, enter the password, and read the latest code.
Check the space, rename it, and check the first device. Signing out revokes that device.
The lab keeps the session in memory. Quitting leaves the disposable directories on disk.

`LABS` in [`src/lib.rs`](src/lib.rs) lists the servers that a lab build accepts. Any other build
accepts only `https://sync.tangent.place`. To use [your own server](../server/README.md#running-your-own),
change these two values. `--sync-url` has no effect on accounts. Chromium Sync is disabled in every build.

## What crosses the boundary

| Fact | Owner | Receipt and interruption |
| --- | --- | --- |
| Account and device | One native coordinator per browser process. A serial queue calls the Rust account client through `tangent_gpui_sync_request`. | Non-lab builds verify the device-only Keychain write before starting sync. The account ID stays bound to the data directory after sign-out, unless the person removes the data of this Mac. A generation change cancels stale UI replies. |
| Removing the data of this Mac | The file `Tangent Removal` in the data folder, written only by [the removal coordinator](../../tangent-chromium/browser/sync/data_removal_mac.mm) | The person confirms twice. `confirmed` is on disk before the device is revoked, and `signed out` after that and after the Keychain item is gone. If the device can't be revoked, the request is taken back and nothing is removed. After that it can only go on. The process ends at once, and the next start removes everything before anything reads the folder. Interrupted at any step, the next start goes on from there. A start without sync takes back `confirmed`, and so does choosing to keep the data. Being signed out from elsewhere never writes this file. WebKit's stores go when the first window opens. The key `Tangent Safe Storage` stays in Keychain, because other data folders use it too. |
| Transport and records | One `Live` thread owns the engine, account database and Chromium bridge. The browser crate uses HTTP and WebSockets with Rust TLS for HTTPS and WSS. | The coordinator waits for all regular profiles and their policy checks. The worker reports account status changes to the UI. The engine owns retries, merge and remote progress. |
| Regular profiles | Chromium profile attributes, through `CreateProfileWithId` and `RenameProfile` | Local State records changes and pending deliveries. One sign-in covers all regular profiles, including unopened profiles. A failed load or policy restriction blocks activation. A remote deletion moves the spaces to a survivor and rechecks the attached stores before marking the profile. Only verified file removal retires its mapping. |
| Durable space names, icons, themes, profile bindings and order | `TangentWorkspaceService` | The registry writes changes and processor progress together for all windows. A failed write keeps the prior catalog. An incoming deletion waits for consent while tabs remain open. Renaming cannot cancel it. |
| Preferences | A recorder for each of Preferences and Secure Preferences in each regular profile | Each file stores its own progress and explicit user values. Managed choices still take precedence. Resetting a choice deletes its entry. Theme, language, extension shortcuts and pin order use the same recorders. |
| Bookmarks, folders, favorites and saved tabs | `BookmarkModel` and `TangentSavedTabBridge` | Each regular profile connects its local bookmark processor. Space moves hold uploads until the new binding is recorded. Pending space folders hold profile deletion. |
| History | Chromium’s history processor and the backend’s removal recorder | Apply pending removals before connecting visits and reading up to 90 days of earlier history. Expiration never requests a deletion on another device. A new membership discards the previous removal queue, including in unloaded profiles. |
| Open tabs | Each durable space's regular tab strip | A loaded host publishes its HTTP and HTTPS tabs on change, including custom labels, icons and Split Views. The worker batches reports for one second. The Devices page reads the other signed-in devices’ reports. Receiving one never changes the local strip. |
| Archived tabs | Each regular profile's `TabArchive` | `ArchiveReporter` gives the whole saved list after each change. The worker compares it with the account and answers with what to add or forget. Uploads go with the shared 5-minute part, deletions at once. |
| Custom dictionary | `SpellcheckCustomDictionary` | Wait for a loaded dictionary. Propagate explicit word removals. |
| Extensions | `ExtensionSyncService` | Track installs, explicit uninstalls and user choices. Policy and other disable reasons take precedence. Secure Preferences carries site grants. |
| Form entries | Chromium’s autocomplete sync bridge in the profile Web Data service | Share stored entries for all field names. Label-sensitive autocomplete stays off. |
| Saved addresses | Chromium’s local profile sync bridge in the same service | Exclude Google account contacts. Each bridge stores its own progress with the rows. Managed autofill disablement stops both bridges. Hiding suggestions leaves them connected. |
| Payment cards and IBANs | The profile Web Data service and its payment recorder | The recorder stores progress with the data. Billing links resolve through the address connection. Security codes stay on this Mac. |
| Extension data | Chromium’s sync storage backend | Each local `storage.sync` write marks the changed key in the same LevelDB batch. The service can receive data before the extension is installed. |
| Site zoom and permissions | The preference recorders, `HostZoomMap` and `HostContentSettingsMap` | Store default and per-host zoom and durable user rules. Session grants and temporary zoom stay local. |
| Search shortcuts | `TemplateURLService` | Sync user engines. The preference recorder carries the selected provider GUID. The bridge resolves its account name. |
| Recording across windows | Each store on its own sequence | Windows share the store’s processor. Acknowledging an upload advances its recorded progress. Signing out stops the engine before revoking the device. |

The account sheet supports password recovery with an email code and recovery key, viewing
devices and signing out other devices. When uploads pause for a large deletion, the sheet
lists the counts across all regular profiles. Closing the review leaves uploads paused.
Approval applies only to the versions in that question. A new decision requires a new review.

The browser does not import Chromium Sync accounts or sessions.

## Protected records

Passwords, payment cards and IBANs sync by default. Only cookies are optional.
Use **Tangent Account → Cookies** to change the choice or exclude sites.
The sign-in sheet starts with cookies checked. A session with no saved choice keeps cookies off.

Each regular profile connects its password and payment processors directly to
the engine. The processors record edits and progress in Login Data and Web Data
respectively, including edits while disconnected. All windows share them.
The coordinator closes the old account connection before applying new choices.
A managed payment restriction stops that profile's payment connection. Hiding
suggestions yourself has no effect on sync.

Each writable regular profile starts its dictionary, search engine, extension
and extension data recorders at startup. Pausing sync or signing out stops the
connections. The recorders keep tracking changes for the next connection,
including after a restart.

Each opted-in profile records cookie changes with their causes on a private
channel. Site exclusions by registrable domain apply across all profiles.
The recorder checks policy and device binding, including for partitioned
cookies. Clearing a site stays local even when a visitor cookie follows.
If the site refuses a sign-in that just arrived, the account sheet names
the site and profile where sharing stopped. The account queue wakes the worker on system wake and
network changes.

Open **Settings → Autofill** or use **Saved Passwords**, **Saved Addresses** or
**Payment Methods** from the command palette. The Secant manager edits addresses
through the local address book. Password and payment editing use Chromium's
profile editors. Password previews require device verification and lock on
window deactivation, profile switch or timeout.

## Checks

- `sync/check.sh` runs the engine, bridge, server and two-device integration tests.
- `(cd sync/browser && cargo test --release --locked -- --include-ignored)` runs the account client with a real local Worker. Install server dependencies first.
- `scripts/test-account-sheet.sh` exercises the native controls without an account.
- Use `scripts/test-sync-devices.py <tangent_browser_tests> <lab-ui-library> --only settings` for preferences, zoom and permissions. Use `--only payments` for default sync, policy, offline edits, late billing references and profile removal.
- Use `--only services` for dictionary words, search engines and the default provider, extension installs, removals and sync storage. Two rounds edit all four while delivery is paused, restart both browsers and check what arrived.
- With the disposable local Worker on port 53613, run `cargo run --release --locked --example passwords -- <tangent_browser_tests> <lab-ui-library>` in `sync/browser`. It runs the native store test offscreen against a second device. The peer prepares an existing account, checks uploads on server events and sends an incoming edit. It also checks form entries, addresses, settings and history across stops and restarts. The last part starts the app coordinator to test profile creation and deletion.
- `scripts/test-sync-devices.py <tangent_browser_tests> <lab-ui-library>` signs two offscreen test browsers in to one account through the account sheet, and checks every kind of data both ways, offline edits, big deletions, restarts, signing out other devices, the recovery key, and removing the data of one device, also when it is offline or ends halfway. It starts its own server on port 53613. With `SYNC_SERVER` and the other variables of the [server's tests](../server/README.md) it uses a deployed one, and the UI library must be built for that server.
- Run `TangentSyncPolicy.NoChromiumTransport` in `tangent_sync_unittests` and
  `TangentWorkspacePresentationTest.ChromiumSyncCannotStartEvenWithACustomTransport`,
  `TangentWorkspacePresentationTest.SettingsOpensNativeAccountSheetInItsOwnWindow`,
  `TangentWorkspacePresentationTest.CookieExceptionsAcceptOnlyDomains`,
  `TangentWorkspacePresentationTest.SyncWaitsForLocalAddressReadback`,
  and `TangentWorkspacePresentationTest.OnlyManagedAutofillDisablementStopsSync` in
  `tangent_browser_tests` with the matching UI library.
