// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_
#define TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_

class Browser;

namespace tangent {

// Offers a browser command to the GPUI chrome before Chrome's default
// dispatch. Called from BrowserCommandController::ExecuteCommandWithDisposition
// — the single funnel for menu items, keyboard shortcuts, and programmatic
// command execution. Returns true when Tangent handled the command.
bool MaybeHandleBrowserCommand(Browser* browser, int command_id);

// True when `browser`'s window must stay open with an empty tab strip: its
// last tab was taken by another window and the ghost viewport (bring-back
// UI) is showing. Called from Browser::TabStripEmpty.
bool ShouldKeepEmptyWindowOpen(Browser* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_TANGENT_COMMANDS_H_
