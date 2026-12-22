// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_

#include <cstdint>

#include "ui/gfx/native_ui_types.h"

class BrowserWindowInterface;

namespace tangent {

// The welcome panel owns this window's chrome until onboarding finishes.
bool HasWelcomePanel(uintptr_t handle);
bool IsOnboardingWindow(const BrowserWindowInterface* window);

// Move the chrome between the welcome and its browser without completing
// setup. Settings already uses the browser. Returns the actual browser window,
// or null if the sheet no longer has a host.
gfx::NativeWindow SetCheckingMail(gfx::NativeWindow parent, bool checking);

// Offers the Dock reopen to an attached welcome panel before Chromium
// considers opening a window for the startup profile.
bool RestoreWelcomePanelForDockReopen();

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_WELCOME_PANEL_MAC_H_
