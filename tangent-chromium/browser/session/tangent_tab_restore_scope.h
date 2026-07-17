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
// never touched. Window entries (a wholesale host close: space deletion or
// shutdown) are never restored through this path.

inline constexpr char kClosedTabSpaceKey[] = "tangent.space_uuid";

// Tags a closing tab's restore entry with its owning space host's SpaceId.
// Called from the BrowserLiveTabContext extra-data seam. No-op when the
// tab's owner is not a kSpace host.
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
