// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/tangent_commands.h"

#include "base/logging.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/tangent_features.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/views/view_utils.h"

namespace tangent {

bool MaybeHandleBrowserCommand(Browser* browser, int command_id) {
  VLOG(0) << "Tangent: MaybeHandleBrowserCommand id=" << command_id;
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  if (!view) {
    return false;
  }
  TangentBrowserView* tangent_view = views::AsViewClass<TangentBrowserView>(view);
  if (!tangent_view) {
    return false;
  }
  return tangent_view->HandleBrowserCommand(command_id);
}

bool ShouldKeepEmptyWindowOpen(Browser* browser) {
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  if (!view) {
    return false;
  }
  TangentBrowserView* tangent_view =
      views::AsViewClass<TangentBrowserView>(view);
  if (!tangent_view) {
    return false;
  }
  // Ghost mode (a donated last tab) always keeps the window. Under the no-NTP
  // flag, ANY zero-tab window stays open in the empty state instead of
  // closing — but only with a live GPUI bridge (otherwise there is no empty
  // surface and the window would be an invisible zombie; mirrors the
  // !gpui_handle_ bail in EnterGhostMode).
  return tangent_view->ghost_active() ||
         (tangent::kTangentNewTabPageDisabled &&
          tangent_view->has_gpui_bridge());
}

}  // namespace tangent
