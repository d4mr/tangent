// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_
#define TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_

#include <map>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/functional/function_ref.h"
#include "components/sessions/core/session_id.h"
#include "components/sessions/core/tab_restore_service.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// Space-scoped closed-tab reopen over Chromium's per-profile
// TabRestoreService. The service's recency list spans every window of a
// profile — all space hosts included — so a global most-recent pick would
// reopen another space's tab. Entries are therefore tagged with the owning
// space at close time, and every restore — the viewport's Cmd+Shift+T, the
// app-level command with no window, History › Recently Closed — goes through
// one gateway that restores the entry into its own space's host and then
// presents it in a viewport. Nothing restores into a viewport shell, and a
// space host's window is never shown.
//
// Only a tab the user closed is history. A host closing as a whole (quit,
// space deletion, rebind, a discarded restored record) records nothing: its
// tabs are not closed by the user, they persist through SessionService, and
// recording them would put copies of open tabs on the closed-tab list and
// evict real closes from its bounded journal.

inline constexpr char kClosedTabSpaceKey[] = "tangent.space_uuid";

// Whether a tab removed from `browser` becomes a closed-tab entry: ordinary
// windows and permanent space hosts do, except while a space host closes as a
// whole; every other internal container (favorites host, Peek, ephemeral
// viewport, parking) never does. The sole closed-tab policy for Tangent
// containers; BrowserTabStripModelDelegate::BrowserSupportsHistoricalEntries
// delegates here.
bool BrowserRecordsClosedTabs(BrowserWindowInterface* window);

// Tags a closing tab's restore entry with its owning space host's SpaceId.
// No-op when the tab's owner is not a kSpace host.
void PopulateClosedTabSpace(content::WebContents* contents,
                            std::map<std::string, std::string>* extra_data);

// Everything Tangent adds to a closing tab's restore entry, called from the
// BrowserLiveTabContext::GetExtraDataForTab seam: the durable TabId, then the
// owning space (PopulateClosedTabSpace).
void PopulateClosedTabExtraData(
    content::WebContents* contents,
    std::map<std::string, std::string>* extra_data);

// What restoring one closed entry means, decided before anything is
// restored. Every restored tab lands in ONE space host: the tabs an entry
// would restore must agree on their space tag, and the tag (or, for an
// untagged entry, the caller's fallback) must resolve to a live durable
// space of the entry's profile. An app window is the one exception: it is a
// window of its own, restored by Chromium as an app window.
struct ClosedEntrySelection {
  // The ids passed to TabRestoreService::RestoreEntryById, in order. A
  // whole Tab, Split or Group is one id; a normal Window's tabs are restored
  // one by one into the space host, because a Tangent window is a viewport
  // and never holds tabs.
  std::vector<SessionID> restore_ids;
  // The space host the tabs restore into. Empty only for an app window.
  std::string space_id;
  bool app_window = false;
};

enum class AppWindowEntries { kSkip, kRestore };

// Maps an entry's agreed space tag ("" when its tabs are untagged) to the
// space it restores into, or "" when it cannot be restored.
using ClosedEntrySpaceResolver =
    base::FunctionRef<std::string(const std::string& space_tag)>;

// The newest entry that can be restored, or nullopt. Pure over `entries`.
std::optional<ClosedEntrySelection> SelectNewestClosedEntry(
    const sessions::TabRestoreService::Entries& entries,
    ClosedEntrySpaceResolver resolve_space,
    AppWindowEntries app_windows);

// The entry `id` names — a whole entry, or one tab inside a Window, Group
// or Split (History › Recently Closed lists both) — or nullopt when it is
// missing or cannot be restored. Pure over `entries`.
std::optional<ClosedEntrySelection> SelectClosedEntryById(
    const sessions::TabRestoreService::Entries& entries,
    SessionID id,
    ClosedEntrySpaceResolver resolve_space);

// THE closed-entry restore gateway. Cmd+Shift+T in a viewport, Cmd+Shift+T
// with no Tangent window, History › Recently Closed and every TabRestorer
// path end here; nothing else hands a Tangent tab to RestoreEntryById.
// The entry restores into its space's host (prepared through the workspace
// service), and the leading restored tab is then selected in a viewport:
// `viewport_id` when given, else the most recently focused regular
// viewport, else a new window. An invalid `id` means the newest entry.
// Asynchronous; failures are logged and restore nothing.
void RestoreClosedEntry(Profile* profile,
                        SessionID id,
                        const std::string& viewport_id = std::string());

// Cmd+Shift+T in a viewport: the newest entry of the viewport's committed
// space — a tab, a split or a group — restored through the gateway. Entries
// of other spaces are never touched. Returns false when the space has no
// closed entry.
bool RestoreMostRecentClosedEntryForSpace(const std::string& viewport_id);

// The space a gone tab opens in again: `space_id`, its own, while that is
// still a durable space of its profile; otherwise (untagged, deleted, or
// rebound to another profile) `fallback_space` under the same rule, or "". A
// tab can only enter a host of its own profile.
std::string ResolveRestoreSpace(const std::string& profile_key,
                                const std::string& space_id,
                                const std::string& fallback_space);

// Shows `space_id` in `viewport_id`, or, when that is gone, in the most
// recently focused regular viewport, or in a new window. `shown` gets the
// viewport that now shows it, or "" when none does.
void ShowSpaceForRestore(
    Profile* profile,
    const std::string& space_id,
    const std::string& viewport_id,
    base::OnceCallback<void(std::string viewport_id)> shown);

// Shows a restored tab that is already in its space's host: its space first
// (a viewport selects only tabs of its committed space), then the tab.
void PresentRestoredTab(Profile* profile,
                        const std::string& space_id,
                        workspace::TabTarget target,
                        const std::string& viewport_id);

// The one admission rule for an identity arriving from session data
// (closed-tab restore and crash restore both pass through
// chrome::AddRestoredTab). A favorite's identity belongs to its Favorites
// row: restored into any host but the favorites host it is refused, and the
// tab is minted a fresh identity instead, so it comes back as an ordinary
// tab and the favorite stays the favorite. Returns whether the persisted
// identity was attached.
bool AdmitRestoredTabIdentity(
    BrowserWindowInterface* destination,
    content::WebContents* contents,
    const std::map<std::string, std::string>& extra_data);

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_
