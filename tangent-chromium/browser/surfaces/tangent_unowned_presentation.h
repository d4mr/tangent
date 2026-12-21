// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_UNOWNED_PRESENTATION_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_UNOWNED_PRESENTATION_H_

#include "ui/views/widget/widget.h"

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// The same explicit page identity drives placement and the viewport audit.
content::WebContents* StockSurfaceTab(views::WidgetDelegate* delegate);

// The one seam where an unowned Chromium dialog or bubble finds the window it
// shows on. The Chromium patch calls it first in
// ChromeViewsDelegate::OnBeforeWidgetInit, which every views::Widget::Init
// consults before it records its parent (the same edit moves Widget::Init's
// parent resolution after that call, so the widget's parent() is the window
// chosen here).
//
// Chromium resolves a surface's window through the tab's Browser, which in
// Tangent can be a hidden space host or an already visible viewport with
// a zero-sized toolbar. A named bubble is moved, before its native window
// exists, to the viewport presenting the surface's tab
// (PresentationWindowForTab). The tab is the one the surface names where
// Chromium records it (a location-bar bubble's WebContents). A surface
// without a requesting tab stays on the host for the audit. A named tab's
// parent becomes that viewport's window, and a bubble hangs from the top
// edge of the pane showing the tab, arrow turned to hang down
// (PaneStockSurfaces). It is still Chromium's stock surface, and the
// surface audit still reports it.
//
// When no viewport presents the tab the surface stays where Chromium put it
// (tab-model.md: the presentation window of an unpresented tab is its owner),
// and the audit reports it as `hidden-host:<name>`, which no test allowlist
// admits.
void PresentUnownedSurface(views::Widget::InitParams* params);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_UNOWNED_PRESENTATION_H_
