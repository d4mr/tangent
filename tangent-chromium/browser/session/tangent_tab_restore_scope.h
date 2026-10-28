// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_
#define TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_

#include <map>
#include <string>

class Browser;
class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// Space-scoped closed-tab reopen over Chromium's per-profile
// TabRestoreService. The service's recency list spans every window of a
// profile — all space hosts included — so a global most-recent pick would
// reopen another space's tab. Entries are therefore tagged with the owning
// space at close time, and reopen restores the most recent entry OF THE
// COMMITTED SPACE into that space's host. Entries from other spaces are
// never touched.
//
// Only a tab the user closed is history. A host closing as a whole (quit,
// space deletion, rebind, a discarded restored record) records nothing: its
// tabs are not closed by the user, they persist through SessionService, and
// recording them would put copies of open tabs on the closed-tab list and
// evict real closes from its bounded journal.

inline constexpr char kClosedTabSpaceKey[] = "tangent.space_uuid";

// Tags a closing tab's restore entry with its owning space host's SpaceId.
// Called from the BrowserLiveTabContext extra-data seam. No-op when the
// tab's owner is not a kSpace host.
// Whether a tab removed from `browser` becomes a closed-tab entry: ordinary
// windows and permanent space hosts do, except while a space host closes as a
// whole; every other internal container (favorites host, Peek, ephemeral
// viewport, parking) never does. The sole closed-tab policy for Tangent
// containers; BrowserTabStripModelDelegate::BrowserSupportsHistoricalEntries
// delegates here.
bool BrowserRecordsClosedTabs(Browser* browser);

void PopulateClosedTabSpace(content::WebContents* contents,
                            std::map<std::string, std::string>* extra_data);

bool HasRestorableClosedTabForSpace(Profile* profile,
                                    const std::string& space_id);

// Restores the most recent matching Tab entry into `host` (the space's
// permanent host). Returns false when no scoped entry exists.
bool RestoreMostRecentClosedTabForSpace(Profile* profile,
                                        const std::string& space_id,
                                        Browser* host);

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_TAB_RESTORE_SCOPE_H_
