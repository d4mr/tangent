// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_FULLSCREEN_ROUTING_H_
#define TANGENT_BROWSER_TABS_FULLSCREEN_ROUTING_H_

class BrowserWindow;
class BrowserWindowInterface;
class ExclusiveAccessManager;

namespace content {
class WebContents;
}

namespace tangent {

// The native fullscreen transaction belongs to the presenting window. Keep
// the stock manager for ordinary windows and unpresented contents. An
// internal window has no eligible fullscreen page, even if its strip is active.
ExclusiveAccessManager* FullscreenAccessForPage(
    BrowserWindowInterface* owner,
    const content::WebContents* page,
    ExclusiveAccessManager* stock);

// Display mode belongs to the actual window. An exclusive access manager
// may have no context, e.g. when a tab first navigates in a test window.
bool IsFullscreenForPage(BrowserWindowInterface* owner,
                         const content::WebContents* page,
                         BrowserWindow& stock);

content::WebContents* FullscreenPageForWindow(BrowserWindowInterface* window,
                                              content::WebContents* stock);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_FULLSCREEN_ROUTING_H_
