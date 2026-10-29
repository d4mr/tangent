// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_
#define TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_

#include "base/functional/callback_forward.h"
#include "chrome/browser/profiles/profile_metrics.h"

namespace base {
class FilePath;
}

class Browser;
class BrowserWindowInterface;
class Profile;

namespace tangent {

// Offers a browser command to the GPUI chrome before Chrome's default
// dispatch. Called from BrowserCommandController::ExecuteCommandWithDisposition
// — the single funnel for menu items, keyboard shortcuts, and programmatic
// command execution. Returns true when Tangent handled the command.
bool MaybeHandleBrowserCommand(Browser* browser, int command_id);

// Resolves the Browser that should execute a command Tangent did not consume.
// A visible Tangent window is only the physical shell while it displays a
// cross-profile transplant; tab/page/profile commands belong to the hidden
// Browser that actually owns that displayed WebContents. Physical-window
// commands remain on the visible shell. Returns null while a foreign display
// context is loading and has no owner; callers must disable/reject the command
// rather than fall through to the shell profile. This is the single routing
// boundary for every Chromium command rather than a list of shortcut fixes.
Browser* BrowserForUnhandledCommand(Browser* browser, int command_id);

// True for commands whose meaning does not require a selected WebContents.
// Tangent's visible viewport Browser deliberately owns no tabs: permanent
// space hosts are the logical owners. Chromium's generic no-selected-tab
// safety guard must therefore continue to reject tab/page commands while
// allowing physical-window and process-global commands such as Close Window
// and Exit to reach their normal Chromium implementations.
bool ShouldExecuteWithoutSelectedTab(int command_id);

// True for a visible Tangent viewport. Chromium's macOS menu normally decides
// whether Cmd+W means Close Tab or Close Window by inspecting the physical tab
// strip. Tangent viewport strips are intentionally empty because presenters
// own the logical tabs, so that heuristic must use the viewport identity
// instead. Empty Tangent spaces are included: Cmd+W is then a handled no-op,
// never an implicit window close. Cmd+Shift+W remains Close Window.
bool ShouldUseCloseTabAccelerator(BrowserWindowInterface* browser);

// True when `browser`'s window must stay open with an empty tab strip: its
// last tab was taken by another window and the ghost viewport (bring-back
// UI) is showing. Called from Browser::TabStripEmpty.
bool ShouldKeepEmptyWindowOpen(Browser* browser);

// True when `browser` must close without running beforeunload/unload handlers.
// Hidden internal Browsers (space hosts, parking, favorites hosts) own tabs
// but their windows are never shown, so a beforeunload confirmation dialog
// would be parked app-modally on an invisible window — and the moment that
// dialog is requested, content stops every beforeunload timer and blocks the
// renderer process, so Quit stalls forever before ANY window closes
// (BrowserCloseManager confirms every Browser before closing the first one).
// Product rule (docs/tab-model.md): a space host must never keep the process
// alive. SessionService has already persisted these tabs; skipping unload
// events gives crash-restore data-loss semantics, which stock Chromium
// accepts. Consulted by UnloadController at every unload-decision seam.
bool ShouldSkipUnloadEventsOnClose(const Browser* browser);

// The profile-deletion gateway, asked first by
// DeleteProfileHelper::MaybeScheduleProfileForDeletion, the one function
// every deletion of a live profile goes through: the profile picker,
// settings' sign-out-and-delete, and the accounts policy. A space bound to
// the profile moves to a surviving profile, open tabs and saved folder, before
// Chromium closes the profile's windows. Returns true when Tangent took the
// deletion over (SpaceRegistry::DivertProfileDeletion re-enters Chromium's
// deletion once every space moved); false, leaving `callback` untouched, to
// let it proceed now.
bool DivertProfileDeletion(const base::FilePath& profile_dir,
                           base::OnceCallback<void(Profile*)>& callback,
                           ProfileMetrics::ProfileDelete deletion_source);

// The profile macOS's app-level menus act for while `browser` is the main
// window: History › Recently Closed lists, and the no-window commands open
// into, the profile of the space the window displays — never the viewport
// shell's own profile, which shows spaces of every profile.
Profile* AppMenuProfileForWindow(BrowserWindowInterface* browser);

// AppController registers how the app menus are rebound to a profile
// (-setLastProfile:). A viewport whose displayed profile changes while it is
// the main window reports it here; a space switch does not make the window
// main again, so windowDidBecomeMain alone would leave the menus behind.
void SetAppMenuProfileFollower(
    base::RepeatingCallback<void(Profile*)> follower);
void FollowDisplayedProfileForAppMenus(Profile* profile);

// chrome::RestoreTab: Cmd+Shift+T reaching a Browser, and the restore-tab
// action. The space-scoped reopen of the viewport `browser` is or presents;
// otherwise the newest closed entry of its profile. Both go through the
// closed-entry restore gateway (tangent_tab_restore_scope.h).
// Returns false only without a Browser.
bool RestoreClosedEntryForBrowser(BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_
