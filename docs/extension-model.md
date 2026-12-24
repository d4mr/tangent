# Extensions

Tangent runs Chrome extensions. An extension sees windows and tabs, and Tangent
has spaces, hidden hosts and favorites. This document says how one is presented
as the other. [The tab model](tab-model.md) defines those terms.

The extension layer is a projection and an index of IDs. It never creates,
orders, activates or removes a tab by itself. An API that changes something
resolves its IDs and sends a command to the authority.

## Logical windows

**One space is one extension window**, under the profile of the space.

- Tabs, order, pins and openers come from the space's host. A tab has exactly one
  `windowId`, which changes only when the tab moves to another space.
- `active` is the host's active tab, which follows the focused window. Every call
  that names no tab uses it.
- While a window shows a favorite, that one page is the last tab of the space's
  window and is active. The favorites host is never a window itself.
- `focused` is true if a window that shows the space has focus. At most one
  extension window is focused.
- Bounds, state, `getCurrent` and `getLastFocused` answer through the real window
  that shows the space and had focus last.
- Two real windows on one space are one extension window with one active tab.
- A [Peek](peek.md) is invisible until it becomes a tab.
- A space without tabs is still a window. Creating the first tab prepares its
  host and answers when the tab exists.

Integer IDs last as long as the process. They are indexed by Tangent's durable IDs
and never expose the session ID of a hidden host. Extensions cannot create or
switch profiles.

**Incognito.** An Incognito window's one space is one extension window. Split-mode
extensions see only Incognito windows. A regular extension sees them only if it
was allowed to run in Incognito. IDs do not survive the window.

**Events.** Events from hidden hosts are suppressed. One batch of logical events is
sent after a change has been committed. A failed operation sends none.

## What each call does

Every change to a host's tab list passes through `TangentTabListGateway`, which
takes the place of Chromium's `TabListBridge`. `ClassifyTabListMutation` gives each
operation one verdict, and a new operation upstream does not compile until it has
one.

| Verdict | Operations |
| --- | --- |
| Passed to the host | Close, pin, reorder, open in the background, discard a tab nobody sees |
| Translated | Activate, open in front, duplicate, move to another window |
| Refused with an error | Tab groups, splits, highlighting several tabs, discarding a visible tab, changing favorites, anything on a Peek |

- `tabs.update({active: true})` selects the tab in the window that shows the space.
- `tabs.move` to another window moves the tab between two spaces of one profile. It
  fails across profiles.
- `windows.remove` and `windows.update` with bounds are refused for a space. Spaces
  belong to the person.
- `windows.create` opens popups and panels. A normal window, an Incognito window
  and a popup that takes a tab are refused, and the error says what to do instead.
- App, DevTools and popup windows remain ordinary windows.

A call that would change several things is checked before the first of them.

A refusal that a person would notice shows a macOS alert with the extension's name
and a way to write a report, once for each extension, API and session. The others
are silent. `extension_refusals.rs` is the one table that decides. A report keeps
no path, query or home folder, is stored in the data folder and is not sent
anywhere.

## Popups, side panels and keyboard commands

A popup opens in Tangent's own panel ([Surfaces](surfaces.md)). A side panel opens
beside the page. A panel for all tabs stays while the profile is shown. A panel for
one tab hides and returns with it. `activeTab` and toolbar actions use the profile
and page of the committed space.

Manifest V2 extensions keep working.

## Bundled uBlock Origin

uBlock Origin is part of the app and is registered as a component. A person can
turn it off, but not remove it. It starts unpinned, and only a person changes that.
Its source, licence and Tangent's changes are described in
[its README](../tangent-chromium/packaging/extensions/ublock-origin/README.md).

## Chrome Web Store

The store owns its page, its button and the install. On the store's own origin,
`WatchWebStorePresentation` changes the label of the install button and hides the
offer to switch browsers. It clicks nothing and changes no request.

## Integration points

- `extension_topology.*`: the logical windows and tabs, their IDs and event batches.
- `extension_api_adapter.*`: Chromium's API types, lookups and command forwarding.
- `tangent_tab_list_gateway.*`, `tab_list_mutation.*`: the gateway and its verdicts.
- `tangent_extension_functions.*`: handlers that run before Chromium's functions.
- [`extensions.patch`](../tangent-chromium/patches/extensions.patch): the hooks.

### The function seam

One hook runs in `ExtensionFunction::RunWithValidation`, after Chromium has checked
the arguments and before `Run()`. A handler can answer, refuse, or let `Run()`
continue while it holds a scope, which is how `tabs.move` keeps its events back
until the move is done. Handlers are keyed by the registered function name. A
function without a handler runs unchanged.

Some functions read tab lists inside `Run()` and keep a small edit in `tabs_api.cc`:
`tabs.query`, `tabs.highlight`, `tabs.move`, `tabs.create` and
`tabs.captureVisibleTab`.

### One ID in every source

`WebRequestInfo` records the public tab and window ID together, so listener filters,
events and `tabs.get` agree. The original session ID stays the key for Chromium's
permission checks, including `activeTab`.

## Invariants

1. No controller of a hidden host can be enumerated.
2. Attaching or detaching a native view sends no extension event.
3. Every tab object and event has logical tab and window IDs.
4. A tab is in exactly one extension window.
5. A lookup checks profile and Incognito access before it returns anything.
6. A failed operation leaves no partial state and sends no event.
7. Reordering one space never moves a tab into another space or profile.
8. A fresh checkout with the patches applied has every hook.

`scripts/check-semantic.sh` compares the resolved calls of a build with the
reviewed list in `tools/clang/contracts.txt` and `tools/clang/tab-list.json`.
