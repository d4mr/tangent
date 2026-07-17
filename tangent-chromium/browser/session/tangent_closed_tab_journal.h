// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_CLOSED_TAB_JOURNAL_H_
#define TANGENT_BROWSER_SESSION_TANGENT_CLOSED_TAB_JOURNAL_H_

class BrowserWindowInterface;
class TabStripModel;

namespace content {
class WebContents;
}

namespace tangent {

// Called by TabStripModel at the historical-close seam, after unload handlers
// have approved deletion but before the WebContents leaves its owner. This
// covers every generic close source (keyboard, menu, extension, script, API)
// without enumerating command IDs.
void RecordHistoricalTabClosing(TabStripModel *tab_strip_model,
                                content::WebContents *contents,
                                int model_index);

// Routes generic chrome::RestoreTab through the active Tangent display
// context. Returns true when Tangent owns the command, including when the
// context has no matching closed entry; callers must not fall back to
// profile-global TabRestoreService in that case.
bool MaybeRestoreMostRecentClosedTab(BrowserWindowInterface *browser);

// Command enablement query for the same committed display context used by
// restore execution. This keeps Cmd+Shift+T available when Tangent has history
// even if Chromium's profile-global TabRestoreService is empty.
bool HasRestorableClosedTab(BrowserWindowInterface *browser);

} // namespace tangent

#endif // TANGENT_BROWSER_SESSION_TANGENT_CLOSED_TAB_JOURNAL_H_
