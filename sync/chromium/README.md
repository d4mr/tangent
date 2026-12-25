# Recording browser changes

In each regular profile the account coordinator connects bookmarks and saved tabs, forms, addresses, settings, history,
passwords, payments, extensions, extension data, dictionary words and search engines through
their own processors. Profiles and spaces have a processor each for the whole browser.
Managed policy gates delivery. The UI library supplies
the active account’s port. Closing it stops delivery and uploads before the account queue retires the
engine.

The owner records a change in the same write as the data. Sync reads those changes. A missing entry proves nothing
about deletion. A second write to a sync database in an observer leaves a crash between the two writes, and comparing
the files at startup can't tell which write was lost.

## The connection

Chromium's processor records changes. Tangent supplies the engine. Chromium's own transport stays disabled, with no
`SyncService`, Google account or network connection to Google. The policy and browser tests for disabled transport
still apply.

Each processor has a `SyncConnection` implementing `CommitQueue`. Profiles and spaces each share one connection
across the browser. Other processors connect per regular profile. Each connection uses the type's delegate and
`DataTypeController`, including when stopped during loading. The processor stores a sequence number, the sequence
it has confirmed, a server version and a modification time per entry. The count of requested changes is transient.

1. Call `LoadModels` with the account database’s `cache_guid`. It survives sign-out and changes if the database
   is lost, so Chromium discards progress tied to the lost database. `Connect` returns the processor and the
   stored `data_type_state`. Keep `encryption_key_name` empty throughout. Changing it requests a new upload of everything.
2. Pass the number in `progress_marker` to `Bridge::start`. Resume if it returns true. An error stops the type and is
   shown to the person.
3. On false, start with cleared metadata and give `Bridge::first`, including the three permanent bookmark folders.
   Collect existing entries for `Bridge::join` after the account's full read.
   [Join rules](../../docs/sync-protocol.md#55-joining-with-existing-data) apply even when a store loses its marker
   on a known device. A different local password or card becomes a copy. Other displaced values go into the
   device’s list of replaced changes. A staged batch
   alone is no proof of a finished join. After interruption before the join marker, collect again. Profiles and spaces
   join first, because a bookmark's record names its space. Visits start separately as described below. `Bridge::start` also returns false when Rust's database is new, or older than the
   browser's data. Deletions that were never fetched are lost with the metadata then, so what they removed comes back.
4. Fetch with `GetLocalChanges` before giving updates. Pass the entry's hash, base version, modification time,
   deletion and specifics to `Bridge::commit`. After storage, call `OnCommitCompleted` for the fetched sequences
   with the returned number in the type state and as the response version. Omit hashes in `later`. The processor offers
   those again at once, so fetch until it offers only what this round already deferred. The updates leave it alone.
   If `Bridge::commit` fails, call `OnCommitCompleted` with the stored type state and no entries, and end the round
   without giving updates. That releases what was fetched. After `OnCommitFailed`, most bridges don't offer it again
   until the next start (`kDontRetryOnNextCycle`).
   Rust remembers that a type with a failed call or something in `later` needs another round. It asks for one after the
   engine's next successful step. A failed call also schedules that step, with the waits of `Live`, so the connection
   has no timer.
   An entry that doesn't fit in a record counts as stored. It stays in this browser and is a lost edit (protocol 5.4).
   `BookmarkLocalChangesBuilder` silently leaves out a link until its icon was read from disk, which is after every
   start. It has to say `has_more_changes` then. While it says so, commit what it offered, but give no updates of that
   type and don't join the profile. `NudgeForCommit` follows when the icon is there.
5. Give `Bridge::updates` through `OnUpdateReceived`, including a number with no entries. Use its number as both the
   progress marker and response version. Chromium ignores versions it already knows. Repeat from step 4 on
   `NudgeForCommit` or when the account changes.
   After an error, `Bridge::updates` gives everything again, without a new start. A long delivery is stored in parts of
   about a second, so that cookies can be recorded meanwhile.
6. Call `DisconnectSync`, then `Stop(KEEP_METADATA)`. Recording continues while disconnected. An error stops delivery
   and prevents profile deletion.

A type marker says how far the batch got. It does **not** prove that each entry took that version. A local edit or
deletion can arrive between fetching and giving. In `ClientTagBasedRemoteUpdateHandler::ResolveConflict` and
`BookmarkRemoteUpdatesHandler::ProcessConflict`, leave the unsent entry alone, including its version. Even
`RecordIgnoredRemoteUpdate` advances the version. Chromium still stores the type marker. Rust needs the field marks
and edit time for the base the next commit actually names, across a crash or another update.

Chromium also says nothing about what it leaves out of a batch of bookmarks because of an unsent change: what belongs in
a folder that was just deleted here, a folder that the account deleted while something new was put in it, or a folder
that would end up inside itself. Rust gives the last batch again if a later commit shows that something was changed
before it arrived.

Rust finds out by itself which bases it still needs, so the stores report nothing. The browser starts from what it
has on disk, up to the number it passes to `Bridge::start`. An entry without a change of its own has the last version
up to there. One with a change names its version in the first fetch. This is why the first fetch after a start must
be complete before the first `Bridge::updates`, which forgets the other versions.

A browser file from a backup can still name a version that's forgotten. Then nobody knows which fields the person
changed, so the account's version stays and the edit is kept as a lost edit (protocol 5.4). If the account has nothing
or a deletion, the later time wins. The other entries of that type go on as usual.

Keep a client-tag deletion even for an unconfirmed creation. Rust can already have stored the creation when a crash
loses the answer. Bookmarks mark loaded entries as possibly sent. Only a recorded deletion authorizes removing data.

The processor's modification time is a local wall time. Correct it once with the server offset and cap it at the
corrected time of the call. The minimum of one millisecond beyond the version replaced applies to the **shown**
version. An unseen record wins ties. An older unsent edit that loses stays recoverable under section 5.4. Give the
winner back, also when an edit wins but the account supplies fields the person left alone. An offset measured only
after a clock change cannot recover the exact time of a past edit. A fresh join follows section 5.5 separately. What
it uploads counts as edited when it joined, so an edit made right after that wins. A form's edit time is its last use.

## Ownership and stopping

The profile owns one controller per type across its windows. The store owns the rows, sequence counts and marker.
Its processor proxy posts calls to the model sequence in order. The connection posts nudges and fetched pages back
to the controller sequence. It keeps request identities until confirmation. Delivery means the call was handed to
the processor. Only the next start can say which marker was stored.

Each connection has one Rust subscription on the running account's port. The engine thread owns the database
and executes the subscription's calls in order. Its bridge stages only that connection's join. A successful step
wakes subscriptions owed another round even when the displayed sync state hasn't changed. A failed commit leaves
the old marker in the store and releases the fetched sequences. A lost response is replayed after reopening.

Closing the port cuts off admission for the whole account, including network calls. A call already under way
can finish. The connection checks the gate again before dispatching an answer. Stopping one controller instead
retires its subscription and invalidates its callbacks while leaving other profiles and types running.

## Who records each kind

### Chromium stores the metadata with the data

| Data | Connection and storage |
|---|---|
| Passwords | Profile store's `PasswordStoreInterface::CreateSyncControllerDelegate()`. The login database stores both. Cleared metadata after unreadable data leads to a fresh join. |
| Form entries | `AutocompleteSyncBridge::FromWebDataService` on the web database sequence. All stored field names participate. Startup disables label-sensitive autocomplete while its second table lacks a recorder. |
| Addresses | `AutofillProfileSyncBridge` on the same sequence. Use the delegate proxy for both. `ContactInfoSyncBridge` owns Google account data and clears it on stop. |
| Bookmarks, favorites, saved tabs, folders and Split Views | `BookmarkSyncService::GetBookmarkSyncControllerDelegate()`. The bookmark file holds both. Raise the bookmark limit or report it explicitly. |
| Visits | `HistoryService::GetHistorySyncControllerDelegate()` and the history database. Set the transport state active for recording. Pass the Chromium cache GUID. Rust maps local visits to the account device ID. |

The history processor offers visits from activation onward. The connection requests earlier visits in pages. Clearing
history metadata must preserve visits from other devices. Never give the visit processor a tombstone. Deletion
directives remove visits.

### A bridge at the owner

Use a `DataTypeSyncBridge` and `ClientTagBasedDataTypeProcessor` of type `PREFERENCES`, with a name and JSON value
in `PreferenceSpecifics`. Each instance has its own state and its own number in `Type`. The name is the record's kind
and what Chromium calls the thing, separated by newlines, such as `setting`, `enable_do_not_track` or `permission`,
`media-stream-camera`, `https://a.example:443`, `*`. It's also the client tag and the storage key. The store reports
what it has and takes what it's given. [`src/own.rs`](src/own.rs) decides what that is in the account.

- Rust leaves out a record that this version can't translate and offers it again after an update. If the browser itself
  refuses a value, the store keeps that value with the metadata and tries it again at every start. The entry counts as
  stored. The setting here stays as it is until a person changes it.
- If an entry at startup has neither a value, a kept value nor an unsent deletion, drop the metadata and join again.
  Something other than the owner removed the value. That's no deletion.

- Settings, default and per-site zoom, permissions, spelling languages, pinned extensions and shortcuts use
  the two profile preference recorders. Each observes user values through `PrefChangeRegistrar` and stores its
  own progress. Preferences uses store 1. Secure Preferences uses store 2 with tracked metadata. Resetting a file
  loses its marker and starts a fresh join.
- Store 3 records local cards and IBANs through `CreditCardChanged` and `IbanChanged` in the Web Data
  transaction. They sync by default unless managed payment policy disables them. The table encrypts
  entity metadata with the Web Data key. Card security codes and usage history stay local.
  A card names its billing address by the browser's ID, also one that isn't stored yet. Rust puts the account's name in
  its place. Addresses have a connection of their own, so a card never waits for one. It goes without, gets the name
  later, and is given again once its address is here. If the address goes, the card is given without it.
  The default search engine names its engine in the same way, as the preference `default_search_provider.guid`. Until
  this browser has that engine, Rust doesn't give the setting. Chromium's own engines have fixed IDs in both.

### Spaces and profiles

There’s one store of each for the whole browser. Store 5 records a profile’s name, order and deletion through
`ProfileAttributesStorage`, with the metadata in Local State. Store 4 records a space’s name, theme, profile and
order in the same write to `TangentSpaces.json` as the space itself. Reordering a space gives it a new order key.
Each store has its own processor and marker. Save an incoming request with the marker if it needs more work,
such as creating a profile or asking about open tabs. Resume it on restart and clear it when the work is done.

A space names a profile and a bookmark can name a space. `Bridge::waits` therefore lets profiles go first.
Spaces wait until profiles have started in this run and joined, and the account has a name for each profile
they refer to. Each profile’s own stores need its account name too. If it joins again under another name,
start those stores again and give them what belongs to that profile, even if another one here had it before.

Bookmarks also wait for spaces to start and join in this run. After a crash the account can already have a
move that the browser hasn’t stored. Let the browser move the space with its bookmarks before giving either
profile updates. The move wakes both, even when no bookmark changed. Losing the space’s folder here doesn’t
delete its contents in the account. If a bookmark comes back under a second local ID, keep one.

Before removing a profile here, move its spaces and wait for all its stores to start and send their changes.
If two devices between them delete every profile, keep sending bookmark edits where they were made. Leave
the bookmarks there until there’s a replacement. `OnProfileMarkedForPermanentDeletion` records a local
deletion. Call `Api.forget` only once the old profile’s files are gone.

### Profile services

`StoreSync::Initialize` creates a `ServiceRecorder` for each service in a writable regular profile.
Each uses a `SyncableServiceBasedBridge` and the profile’s data type store. A service resumes
recording when its owner and tracking metadata are ready. A new store starts at the first
successful merge, which includes existing local data. `SyncProfiles::Attach`
queues each new connection behind the previous stop. A pause or sign-out keeps the profile’s
processors and progress. On shutdown the recorder closes its bridge on the service’s sequence
before the profile releases that service. Delegates that outlive the profile have no model to call.

- Extension data uses `settings_sync_util::GetSyncableServiceProvider` on the storage backend.
  Each local write marks the key in the same LevelDB batch until the bridge stores the change.
- `ExtensionSyncService` records `NeedsSync` for local changes and tracks explicit uninstalls.
  The secure preference recorder handles site grants. Preferences also carry pins and shortcuts.
- `SpellcheckCustomDictionary` uses one dictionary for local and account words. It remembers
  explicit removals made while the copy loads.
- `TemplateURLService` loads at profile startup and merges existing user engines on first join.
  The default provider preference waits for its engine to arrive.

### Other owners

- `HistoryBackend` owns the removal recorder. It captures explicit page and range requests before
  expiration, persists the directive before a full clear and retires it when Rust confirms it.
  The deletion connection must settle before visits start. Pending scopes also filter visits
  already in flight. Pause, restart and key replacement preserve the queue.
- Only this device writes its open tabs. Send the list on change. Receiving another list never changes the tab strip.
- The network process owns cookies. Pass each listener event directly to the `Jar` and compare at startup as
  required by section 8.2. Cookie sharing is optional, including per-site exclusions.

## Coverage

Every enabled kind syncs in full in every regular profile and space, including unopened profiles. Follow
[the protocol](../../docs/sync-protocol.md#8-what-records-contain) in both directions. Include every registered
preference in `ChromeSyncablePrefsDatabase`, using section 8.4 names or `x-chromium.` plus the preference name,
spelling languages, themes and Tangent's sidebar choices. Keep unsupported values and reconsider them on upgrade.
Include durable default and wildcard permissions, site engine and translation choices where available, all form
suggestions, HTTP, browser-dialog and federated logins, user search engines with suggestions, and open tab labels
and Split Views. History covers 90 days.

Only Chrome Web Store extensions are installed on other Macs. As in Chrome, `storage.sync` data syncs by
extension ID, including for extensions loaded by hand. Keep the data even if the extension isn't installed yet.

Exclude incognito, policy values, downloads, site offline databases, device-bound sign-ins, extensions' own
sign-ins, card security codes, one-time and device-specific grants, and the reading list. Tangent has no passkey
store, so passkeys stay with other providers.
