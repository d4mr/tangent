// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_
#define TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_

#include "base/functional/callback_forward.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "ui/gfx/native_ui_types.h"

namespace base {
class FilePath;
}

class Browser;
class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// Offers a browser command to the GPUI chrome before Chrome's default
// dispatch. Called from BrowserCommandController::ExecuteCommandWithDisposition
// — the single funnel for menu items, keyboard shortcuts, and programmatic
// command execution. Returns true when Tangent handled the command.
bool MaybeHandleBrowserCommand(Browser* browser, int command_id);
bool MaybeHandleBrowserCommand(BrowserWindowInterface* browser, int command_id);

// True for an id in Tangent's own command block (Rust's command table,
// tangent_gpui.h TANGENT_COMMAND_TANGENT_*): Cmd+S, Cmd+Shift+J, Ctrl+1..9.
// Chromium never defines these and never executes them itself; its
// controller supports and enables them only where RunsTangentCommands holds.
bool IsTangentOwnCommand(int command_id);

// Whether Tangent's own commands run for `browser`: the TangentBrowserView
// MaybeHandleBrowserCommand offers its commands to has a GPUI chrome. A popup,
// an undocked DevTools window or any Browser without one neither supports nor
// enables them, so their menu items show disabled instead of doing nothing.
bool RunsTangentCommands(Browser* browser);

// Test-only: observes the Browser every command enters
// MaybeHandleBrowserCommand with, before any routing.
void SetBrowserCommandEntryObserverForTesting(
    base::RepeatingCallback<void(Browser*, int)> observer);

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

// True when `window` is a visible Tangent viewport. Chromium's macOS menu
// normally decides whether Cmd+W means Close Tab or Close Window by
// inspecting the physical tab strip (AppController -windowHasBrowserTabs:,
// which asks this first). Tangent viewport strips are intentionally empty
// because presenters own the logical tabs, so that heuristic must use the
// viewport identity instead. Empty Tangent spaces are included: Cmd+W is then
// a handled no-op, never an implicit window close. Cmd+Shift+W remains Close
// Window.
bool ShouldUseCloseTabAccelerator(gfx::NativeWindow window);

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
// accepts. Consulted by UnloadController at every unload-decision seam,
// except while a ScopedQuitBeforeUnloadScan is alive.
bool ShouldSkipUnloadEventsOnClose(const Browser* browser);

// Quit runs beforeunload for every tab that has one, tabs in hidden spaces
// included. UnloadController::
// RunBeforeUnloadForShutdown builds its beforeunload set inside this scope,
// so a hidden host's tabs enter it; each is then put through
// PresentHiddenTabForBeforeUnload before its handler runs. Outside quit the
// hidden-host gate above still holds.
class ScopedQuitBeforeUnloadScan {
 public:
  ScopedQuitBeforeUnloadScan();
  ScopedQuitBeforeUnloadScan(const ScopedQuitBeforeUnloadScan&) = delete;
  ScopedQuitBeforeUnloadScan& operator=(const ScopedQuitBeforeUnloadScan&) =
      delete;
  ~ScopedQuitBeforeUnloadScan();
};

enum class BeforeUnloadPresentation {
  // The tab is in a visible window (or is no hidden host's): run its handler.
  kDispatch,
  // A window is being moved to show the tab; `resume` runs once it settled,
  // and UnloadController asks again.
  kDeferred,
  // No window can show the tab (a Peek host, no window open, or the move
  // did not land): close it without its handler, as before.
  kSkip,
};

// The one gateway for a hidden tab's beforeunload at quit. Asked by
// UnloadController::ProcessPendingTabs before each DispatchBeforeUnload.
BeforeUnloadPresentation PresentHiddenTabForBeforeUnload(
    Browser* browser,
    content::WebContents* contents,
    base::OnceClosure resume);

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
