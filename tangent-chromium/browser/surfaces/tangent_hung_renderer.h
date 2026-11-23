// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_HUNG_RENDERER_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_HUNG_RENDERER_H_

#include "base/functional/callback_forward.h"

namespace content {
class RenderWidgetHost;
class WebContents;
}  // namespace content

namespace tangent::surfaces {

// TabDialogs::ShowHungRendererDialog, Tangent's way: a card of the tab saying
// the page stopped responding, in Chromium's words, with Chromium's two
// answers. Wait restarts the hang monitor. Exit ends the renderer as the stock
// dialog does, and the tab's Sad Tab card takes over. Chromium's own
// HungPagesTableModel says which pages are hung and when the question is moot.
//
// As with the stock dialog, nothing is shown while the tab's window is not the
// foreground window: the hang monitor restarts, so the question comes back if
// the page is still hung when the user returns.
//
// Returns false, showing nothing, for contents that are not a tab: the caller
// then runs the stock path.
bool ShowHungRenderer(content::WebContents* contents,
                      content::RenderWidgetHost* render_widget_host,
                      const base::RepeatingClosure& hang_monitor_restarter);

// The renderer answered. Ends the card, with no action, if it is for this
// widget.
void HideHungRenderer(content::WebContents* contents,
                      content::RenderWidgetHost* render_widget_host);

bool IsShowingHungRenderer(content::WebContents* contents);

// The card without the tab, foreground and dialogs-suppressed checks: a unit
// test's contents is in no tab strip.
void ShowHungRendererForTesting(
    content::WebContents* contents,
    content::RenderWidgetHost* render_widget_host,
    const base::RepeatingClosure& hang_monitor_restarter);

// Lets a browser test drive the real TabDialogs seam: a test window may not be
// key, and the harness suppresses error dialogs. The stock dialog's
// BypassActiveBrowserRequirementForTests, for the card.
void BypassHungRendererForegroundCheckForTesting();

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_HUNG_RENDERER_H_
