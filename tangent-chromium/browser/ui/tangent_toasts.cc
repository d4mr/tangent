// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/tangent_toasts.h"

#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/views/view_utils.h"

namespace tangent {

bool ShouldSuppressNativeToasts(const BrowserWindowInterface* browser) {
  if (!browser) {
    return false;
  }
  // Same predicate BrowserFrameViewMac::OnPaint uses to skip the native frame:
  // a window whose BrowserView is a TangentBrowserView has its whole native
  // top container zeroed by TangentBrowserViewLayout, so there is nothing
  // valid for a toast to anchor to. (Any Tangent surface replacing these
  // notices is GPUI's to render.)
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  return view && views::IsViewClass<TangentBrowserView>(view);
}

}  // namespace tangent
