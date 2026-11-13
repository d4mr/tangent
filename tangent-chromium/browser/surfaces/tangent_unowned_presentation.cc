// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_unowned_presentation.h"

#include "base/logging.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/location_bar/location_bar_bubble_delegate_view.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/views/bubble/bubble_border.h"
#include "ui/views/bubble/bubble_dialog_delegate_view.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget_delegate.h"
#include "ui/views/window/dialog_delegate.h"

namespace tangent::surfaces {

namespace {

// A bubble anchored to the top edge of a page hangs down from it, keeping
// the side its arrow named (a toolbar bubble's right, page info's left).
views::BubbleBorder::Arrow Hanging(views::BubbleBorder::Arrow arrow) {
  using views::BubbleBorder;
  if (!BubbleBorder::has_arrow(arrow) ||
      (BubbleBorder::is_arrow_on_horizontal(arrow) &&
       BubbleBorder::is_arrow_at_center(arrow))) {
    return BubbleBorder::TOP_CENTER;
  }
  return BubbleBorder::is_arrow_on_left(arrow) ? BubbleBorder::TOP_LEFT
                                               : BubbleBorder::TOP_RIGHT;
}

// The tab a surface was raised for, where Chromium records it. A
// location-bar bubble (page info, QR code, translate, cookie controls,
// permission chips, save card, ...) is constructed with its tab's
// WebContents and observes it. Null when the surface names no tab.
content::WebContents* SurfaceTab(views::WidgetDelegate* delegate) {
  if (auto* const location_bar_bubble =
          views::AsViewClass<LocationBarBubbleDelegateView>(
              delegate->GetContentsView())) {
    return location_bar_bubble->web_contents();
  }
  return nullptr;
}

}  // namespace

void PresentUnownedSurface(views::Widget::InitParams* params) {
  // Only a dialog or bubble is a surface; the host's own child widgets
  // (overlays, the find bar host, menus) stay its own.
  if (!params->parent || !params->delegate ||
      !params->delegate->AsDialogDelegate()) {
    return;
  }
  views::Widget* const parent =
      views::Widget::GetTopLevelWidgetForNativeView(params->parent);
  BrowserView* const owner_view =
      parent ? BrowserView::GetBrowserViewForNativeWindow(
                   parent->GetNativeWindow())
             : nullptr;
  if (!owner_view || !IsInternalBrowser(owner_view->browser())) {
    return;
  }
  // The surface's own tab where Chromium knows it. Otherwise the host's
  // active tab: Chromium raises window-anchored UI for the window's active
  // tab (its callers check the tab is active in its Browser before they
  // show), which in Tangent need not be the tab a viewport shows (rule 7),
  // so the inference is logged loudly every time.
  content::WebContents* contents = SurfaceTab(params->delegate);
  if (!contents) {
    contents = owner_view->browser()->tab_strip_model()->GetActiveWebContents();
    LOG(WARNING) << "tangent-unowned-surface: "
                 << params->delegate->GetContentsView()->GetClassName()
                 << " names no tab; presenting it for its host's active tab";
  }
  tabs::TabInterface* const tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  TangentBrowserView* const viewport =
      tab ? TangentBrowserView::ForBrowser(PresentationWindowForTab(tab))
          : nullptr;
  TransplantController* const transplant =
      viewport ? viewport->transplant_controller() : nullptr;
  views::View* const anchor =
      transplant ? transplant->StockAnchorFor(contents) : nullptr;
  if (!anchor || !anchor->GetWidget()) {
    // The documented fallback: unpresented, the surface's window is the tab's
    // owner. The audit reports it as hidden-host.
    VLOG(1) << "tangent-unowned-surface: no viewport presents the tab; the "
               "surface stays on its hidden host";
    return;
  }
  params->parent = anchor->GetWidget()->GetNativeView();
  if (views::BubbleDialogDelegate* const bubble =
          params->delegate->AsBubbleDialogDelegate()) {
    // The bubble's widget does not exist yet, so neither call lays it out;
    // its first SizeToContents reads the new anchor.
    bubble->SetAnchorView(anchor);
    bubble->SetArrow(Hanging(bubble->arrow()));
  }
}

}  // namespace tangent::surfaces
