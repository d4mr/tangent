// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_

namespace tangent {

// Offers the Dock reopen to an attached welcome panel before Chromium
// considers opening a window for the startup profile.
bool RestoreWelcomePanelForDockReopen();

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_
