# The tab model

How Tangent models profiles, spaces, windows and tabs, and how they are saved.
[Engineering rules](engineering-rules.md) explain the terms used here.

A **profile** has its own cookies, logins, history and extensions. A **space**
is a named list of tabs in a profile. A **window** shows one space at a time,
and two windows may show the same space. A **favorite** belongs to a profile and
is the same live page in each of its spaces. A **saved tab** keeps its place
when its page is closed.

## 1. Principles

Chromium already owns most facts about tabs. One `Browser` owns one
`TabStripModel`, and that model is the authority for its tabs, their order, the
selection, splits and openers. Tangent keeps no copy. It adds only the facts
Chromium does not have: which spaces exist, which profile each belongs to, and
what each window shows.

- Every space has a hidden `Browser` that holds its tabs for as long as the
  space is loaded. Switching spaces changes what a window displays. It never
  moves a tab.
- The interface and extensions are projections. They never decide what exists.
- Code stores a durable key and derives the rest when it needs it. A weak
  pointer stored beside copied facts about the thing it points to is a second
  authority.

## 2. Runtime authorities

| Fact | Authority | Not an authority |
| --- | --- | --- |
| Profile identity | `ProfileManager`, by the UUID that names the profile's folder | Display name, last-used preference |
| Spaces: identity, order, name, theme, profile binding | `WorkspaceState`, owned by `TangentWorkspaceService` | The interface, the session file, window visibility |
| The Incognito space of a window | `WorkspaceState`, one ephemeral row owned by that window | The saved catalogue |
| Which host holds a space's tabs | `TangentWorkspaceService` | Scans of the browser list, the focused window |
| Live tabs, order, active tab, splits, opener | The host's `TabStripModel` | Sidebar rows, extension objects, the session file |
| Page state | `WebContents` and its `Profile` | Tangent's metadata |
| Tab identity | A UUID attached to the live tab (`TangentTabId`), or stored with a saved row | `SessionID`, extension tab IDs |
| Saved rows, folders and favorites | `BookmarkModel`: a hidden root in each profile, one folder for each space, one for favorites | Sidebar rows, matching by URL |
| A favorite's live page | The profile's favorites host | Any space's host |
| What a window shows, and what it is about to show | The presentation map in `WorkspaceState` | The window's view, a process-wide active space |
| Which window may display a tab | Derived from the presentation map | A separate table, native view parents |
| Native attachment | A checked effect | Anything logical |
| Extension windows and tabs | A projection | Any stored topology |
| Docked DevTools: side, width, height | `WindowState::devtools_dock` in the interface | The state of a DevTools frontend, the saved preference |
| When a tab was last in front | `WebContents::GetLastActiveTime()` | The time a strip activated it |
| Archived tabs | The profile's `TabArchive` | Any list of open tabs |
| Saved windows and tabs | `SessionService`, with a few Tangent keys | A second session format |

An item is live or unloaded, never both. Loading and unloading are explicit
transitions.

## 3. Space hosts

A loaded space that has tabs has one internal `Browser`, its **space host**. Its
role, its `SpaceId` and its profile are set in `Browser::CreateParams`, before
any feature or observer starts. An empty space needs no host until its first
tab.

Hosts are never visible. They are excluded from window cycling, window metrics,
stock window restore and the physical windows extensions could enumerate. Their
views never bind a page. A page in a host that no window shows is hidden.

A host lives until the app quits. Once Chromium commits to shutting down, hosts
close like other browsers and cannot keep the process alive.

`TabInterface::GetBrowserWindowInterface()` keeps returning the host, because
the host owns the tab. Interface work that needs a visible window asks for the
window that presents the tab. Only anchoring uses that answer. Commands, profile
state and lifecycle use the owner.

Moving a live tab between two spaces of one profile is an explicit detach and
insert. A `WebContents` cannot change profiles, so a live tab is never moved
between them.

**Quitting.** Chromium runs each page's `beforeunload` handler in place, with no
change of focus or space. Only when a page asks for confirmation does Tangent
show it, in the window that already shows it or in the most recently focused
one. If it cannot be shown, or the person stays, quitting is cancelled.

### The favorites host

The live pages of a profile's favorites are held by one hidden **favorites
host** for each profile. It follows the same rules as a space host.

- Activating a favorite never changes the active tab of a space host.
- Its active tab follows the focused window, so that stock commands reach the
  right page. It is never an input to deciding what a window shows.
- Making a live tab a favorite moves it into this host, and removing the
  favorite moves it back to a space: the space of the window that shows it, else
  the space of the command, else the focused window's space in that profile,
  else the first space. The page survives in both directions.
- Closing a favorite's page keeps its row. It does not enter Recently Closed.

Sync, extensions and the bookmark manager may also change favorites. The
bookmark model is the authority, so an outside change is never undone. Every
such write reaches the coordinator through `FollowOutsideFavoriteWrites`, and
the live page follows its row in one transaction. A page that cannot follow is
moved to its row's host or unloaded, after any window that shows it falls to its
landing page. The space folders and the Favorites folder are structure. Moving
one out of the hidden root is refused.

Walks over saved rows are iterative and stop at 1,048,576 nodes. Reaching that
limit fails the whole operation. It never returns part of a tree.

### Profile binding and lifetime

A profile's folder name is its permanent ID, a lowercase UUID. Renaming a
profile changes only the name shown. At startup Tangent takes the last-used
profile folder, then the first eligible folder in order, then creates one.

- A space's binding keeps its profile loaded.
- No raw `Profile*` is kept across tasks. Asynchronous work asks
  `ProfileManager` again and treats "not loaded" as a normal answer.
- While a profile loads, a window shows only the space's identity. A completion
  is compared with the window's generation before anything is attached.
- Services that belong to a profile, such as downloads, history and saved tabs,
  rebind when the committed space or its profile changes.

**Changing a space's profile** is one transaction. Every tab is created again in
the new profile from its navigation history, with the same tab ID, order and
splits. Cookies and logins stay behind. The space's saved folder is copied with
its node IDs. Both copies are read back before the binding is committed. A
failure before the commit removes the copies and leaves the space as it was.

**Deleting a profile** first moves its windows and spaces to a surviving
profile, or to a new one if it was the last. The windows are prepared as one
batch, and each space then moves as above. Every way to delete a profile passes
through `SpaceRegistry::DivertProfileDeletion`. Deletion is refused while one of
its windows is in fullscreen, in a native tab group or on another macOS desktop.

**Removing all data** when someone signs out of sync is not a profile deletion.
The process ends, and the next start empties the data folder before anything
else is read. The request is a file, so an interrupted removal continues.

Chromium's own profile picker, profile menus, Google sign-in and sync pages are
not reachable. Creating a space is the only way to create a profile. The Guest
profile is not available.

### Incognito

An Incognito window has exactly one space, which lives in memory and belongs to
that window. The window is its own host.

- The window is sealed when it is created, before the space exists, and cannot
  be unsealed. It never receives the list of spaces, saved tabs or favorites.
- The ephemeral space cannot be selected by another window, and is never written
  to the catalogue or the session.
- New Incognito Window uses the profile of the space shown in the window where
  it is pressed. Settings and Delete Browsing Data in an Incognito window belong
  to that parent profile.

**Commands.** A menu item is enabled only where its command does something.
`TangentBrowserView::CommandActs` answers for the window in use: from the
interface's command table, else from the list of commands that need no page
(`ShouldExecuteWithoutSelectedTab`), else from whether the window shows a page.

## 4. Viewports and presentation

A visible window is a **viewport**: a shell with its own native window and
interface, and no tabs of its own. The presentation map has one record for each:

```text
viewports[viewport_id] = {
  committed_space_id?,
  displayed?,              // Landing
                           // | Single { tab }
                           // | Split  { split_id, 2 to 4 tabs, active pane }
  last_displayed_by_space, // what this window last showed in each space
  pending { generation, target_space_id }?,
  focused
}
```

Profile, host and page are derived from the committed space. They are not
stored.

**A tab is displayed by at most one window.** A native view has one parent. Many
windows may show the same space, each with its own tab. If a person selects a
tab that another window shows, the tab moves to their window in one transaction:
it is detached there and attached here, and both records are committed together.
The other window shows a card that says the tab is active elsewhere and offers
to bring it back. That card is derived (`WorkspaceState::RemoteActiveTab`), so
it goes away as soon as it stops being true.

**What a window shows in a space** is the first of these that is not taken by
another window:

1. the tab this window last showed there,
2. the host's active tab,
3. the nearest free tab,
4. the landing page.

A focused window that shows an ordinary tab follows its host's active tab, so a
page that opens a tab in front shows it. A focused window that shows a favorite
keeps the favorite. After every change, the displayed tab of the focused window
is activated in its own host, so that stock commands reach it.

Changes to one window run through `RunPresentationTransaction`: park Peeks, run
the checked effect, stage the result, attach Peeks, then commit, verify and
activate. If the previous state cannot be restored, the window ends on its
landing page with its claims released.

### Switching spaces

1. Record the target with a new generation. The current space stays committed.
2. Load the target's profile, without keeping a pointer across tasks.
3. Find or create the target's host.
4. Choose the tab to show, by the rule above.
5. Resolve its page by tab ID.
6. Detach and attach in one synchronous effect. If that fails, reattach the
   previous page.
7. Commit the new record in one revision.
8. Focus the page and publish one projection.

A late completion compares its generation and does nothing. A swipe between
spaces is a preview inside the interface. Nothing changes until it is released.

### Fullscreen

The window that presents a page owns its fullscreen state.
`FullscreenAccessForPage` resolves that window for entry, exit and keyboard
events. A page with no verified presenter is refused before any window moves. An
inactive pane cannot take over the window. Detaching a page ends its fullscreen
request.

### Pages Tangent draws

Settings, Extensions, History and similar pages are ordinary tabs. Each has a
blank web page under a fixed address (`about:blank#tangent-history`), shown as
`tangent://history`, and the interface draws over it. They open, close, split,
move and come back after a restart as any tab does. A command that opens one
goes to the tab the current space has it in, or makes one.

Such a page has no web contents to take the keyboard.
`TangentBrowserView::SetDrawnPageKeyboard` is the one place that decides whether
it has it, and tells text input, accessibility and the interface together. Find
goes to the page's own search field, if it has one.

What someone searched for, picked and scrolled to in History belongs to the tab
and lives in the window's interface (`HistoryPanelState`). A window asks for one
list at a time. `TangentHistoryController` binds the query to the tab that shows
History and reads that tab's profile, never the window's. While the tab is
hidden its list waits, except that what is deleted leaves it at once.

### Docked DevTools split

The divider between a page and its DevTools belongs to the interface, so
dragging it does not wait for either renderer.

- Each window has one `devtools_dock` value: a side, a width and a height.
  `commit_devtools_dock` is its only writer, with four causes: restore, a drag
  step, the end of a drag, and choosing a side. The page and the tools each keep
  at least 120 points.
- The interface computes the rectangles and the host places the views.
- The window's side is the dock state of every DevTools frontend it presents. A
  request from a frontend changes the window's side, and the side is pushed back
  to the frontends.
- The last value that was committed is stored in the profile as the start for
  new windows.

## 5. Operations

A command that touches a tab carries `TabTarget {profile_key, tab_id}` from the
start of the gesture. A command that touches a saved row carries
`SavedTarget {profile_key, space_id, saved_id}`. The workspace service resolves
them in exactly that authority, and rejects a target that is missing or has
moved. Nothing is resolved from the window's current space or profile.

A drop names the sibling it lands before, or says "at the end". It never sends
an index, because an index computed from a window's projection names whatever is
there by the time the command runs.

```text
intent from a person, an extension or sync
  → command router
  → the host's TabStripModel or the BookmarkModel
  → observers, with the source space
  → interface, extensions, persistence
```

- A new tab and `window.open` go to the opener's host. A page's pop-up window is
  a tab beside its opener. See [split view](split-view.md).
- Functions named `Sync`, `Render`, `Snapshot` or `Serialize` only read.
- Renaming, re-addressing and re-iconing a saved row or favorite go through the
  bookmark model, by saved identity, and are read back.
- The Spaces overview moves the tab itself within a profile. Across profiles it
  opens the address in a new tab of the target profile, without credentials or
  history, and removes the original after the new one is verified. Favorites,
  folders and splits do not move between profiles.
- Holding Back lists the entries of that pane's navigation controller. Choosing
  one checks the window, the page and the entry again before it navigates.

## 6. Projections

### The interface

Each commit produces one revisioned snapshot. The interface may skip an equal
snapshot and keep its own animation state. It never confirms or advances the
state of the host. Selection may be empty, and an empty selection is published
as such. A saved row is active only when its live tab has the active tab's ID.

The placement of the address bar is a fact of the window. Changing it also saves
the default for new windows and leaves other open windows alone. The width of
the sidebar works the same way.

Media controls name a session's profile and tab. Chromium's `MediaSession`
chooses the player on each request. If the player is ambiguous, no mute action
is offered. There is no fallback to muting the tab.

### Extensions

One space is one extension window. [The extension model](extension-model.md) has
the rules.

### Opens that name no window

Some opens name only a profile: an extension's options page, a page opened by an
extension's background, an app launch. Chromium would choose a browser by
profile. In Tangent that could be a window without tabs or a hidden host.

- `Navigate()` hands these opens to `RouteWindowlessOpen`. The tab goes into the
  host of the space shown by the most recently focused window of that profile.
  Only a foreground open is selected.
- "A window of this profile" means a window whose committed space belongs to it,
  never the profile the window's own `Browser` was created with.
- If no window shows the profile, one opens on the last space used in it. Opens
  that arrive in the meantime wait for the same window.
- A background link from a favorite goes to the space of the window that
  presents the favorite. With no verified presenter, the open stops.

A link from another app goes to the most recently focused regular window with a
committed space, even if that window is minimised. It never goes to an Incognito
window. The window and its space are checked again before each link opens.

### Persistence and restore

**The catalogue of spaces** is `TangentSpaces.json` in the data folder. A change
is made on a candidate, written to disk, and only then installed and published.
A failed write leaves the old catalogue in place.

Each save writes `TangentSpaces.json.bak` first, then the catalogue. At startup
the backup is used only if the catalogue was read in full and is not valid. The
damaged file is kept as `TangentSpaces.json.corrupt`. A catalogue that cannot be
read, or that has another schema version, is left untouched. Tangent then opens
no spaces, writes nothing, and explains the problem in every window. An unreadable file is never
treated as a first start.

**Sessions** use Chromium's `SessionService`, with these added keys:

| Key | On | Meaning |
| --- | --- | --- |
| `tangent.role` | a window | The window is a space host or a favorites host |
| `tangent.viewport_space` | a window | The space a visible window showed |

Tabs carry their tab ID in the same way. `ParseRestoredWindowIdentity` classifies
every restored window as ordinary, a complete identity or malformed. Malformed
records are skipped before a `Browser` is created.

- A restored host stays hidden and is checked against the catalogue. A host of a
  deleted or rebound space is discarded. While the catalogue cannot be read, a
  host is kept and not adopted.
- A profile's session is replayed once, before its first host is created
  (`ProfileRestoreGate`).
- Each window returns on its own space. If the space is gone, the window opens on
  the space that was used last.

**Reopening a closed tab** has one gateway, `RestoreClosedEntry`. The tab returns
to the space it was closed in. If that space is gone, it goes to the space of
the window that asks, if the profile is the same. Only a tab a person closed is
history. A host that closes as a whole adds nothing to Recently Closed. A
restored tab may not claim the identity of a favorite
(`AdmitRestoredTabIdentity`).

**Saved rows** are bookmarks under a hidden root. The bridge to them is
`Loading`, `Ready` or `Destroyed`. Before `Ready`, a missing folder means only
"not loaded", and nothing is created or repaired. Which folders are open is a
preference of this Mac (`tangent.open_saved_folders`) and does not sync. A
closed folder still shows the rows whose tabs are live.

### Archiving unused tabs

A tab that has not been in front for a chosen time leaves the sidebar and is
marked in History for 90 days. The default is 12 hours, and it can be turned
off. An archive entry describes a tab that is gone.

- `TabArchiver::ArchiveTabs` is the only way in, `TabArchiver::Restore` the only
  way back, and `TabArchive` the only writer of the file. The record is on disk
  before the tab closes.
- These stay: favorites, saved rows, tabs shown by a window, Incognito, and tabs
  that play or capture sound or video, download, are being debugged, hold form
  input, or may ask before closing. A split is archived as a whole or not at
  all.
- If the record cannot be written, the timed check closes nothing. A tab used
  between the write and the close stays, and its record is removed.
- Deleting history removes the entries of the pages it covers.

### Sleeping tabs

A tab that has not been on screen for two hours gives back its memory and loads
again when it is shown. This is Chromium's Memory Saver with another default.
Tangent adds no timer and no list.

`StaysAwake` only adds to Chromium's exceptions. Tabs on screen, favorites,
Peeks, WebKit tabs, a page's pop-ups, and tabs that are in use as described
above stay awake. The tab keeps its identity, because `TangentTabId` moves to
the new contents.

## 7. Executable model and tests

The coordinator runs without Chromium or a native window. Production code
depends on narrow interfaces: a host backend, a presentation backend, a profile
loader and a projection sink. The tests replace them with deterministic fakes.
Commands go through one FIFO, and projections are published after the outermost
command has committed.

These invariants are checked after every step:

1. A live tab is in exactly one host.
2. A host's profile equals the space's binding.
3. The host's model is the only live order.
4. A tab is displayed by at most one window, and a displayed tab implies a
   committed space.
5. Windows that show one space use the same host.
6. A stale completion changes nothing.
7. A failed attachment restores the previous presentation or ends on the landing
   page without claims.
8. Projections equal a fresh snapshot of the authorities.
9. No item is both live and unloaded.
10. Deleting a space removes its host, its projections and its saved folder. The
    last space cannot be deleted.
11. A live page never changes profile.
12. Reading does not change the model.

They run in the coordinator's unit tests, in generated command sequences with
fixed seeds, in `tangent_workspace_state_fuzzer`, and as
`TangentInvariants::Check()` in browser tests against the running app.

## 8. Forbidden patterns

- moving tabs because a person selected another space
- a registry of live tabs beside `TabStripModel`
- finding a tab's space by scanning windows
- repairing or changing state while rendering
- inferring a browser's role from its visibility, tab count or position
- using a tab's owner as proof of which window may show a dialog, enter
  fullscreen or receive a command
- falling back to the viewport shell profile for tab or page commands
- treating the interface or extensions as an authority
- using session IDs as durable identity
- hiding a broken invariant by repairing it silently

One repair is allowed. macOS can mark a visible page as hidden after the display
sleeps. When a window is demonstrably on screen, the page it displays is marked
visible again. This changes visibility only, never ownership.
