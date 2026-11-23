// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

void TangentBrowserView::HandleSiteSettingsRequested(
    const base::DictValue& event) {
  // Two senders, one surface:
  //  - the site menu's Page Info tile, {"type":"site_settings_requested"}:
  //    the page the viewport's commands route to (an attached Peek first),
  //    hung under the site-menu button.
  //  - the window bar's security marker adds "page":"window" and
  //    "anchor":{x,y,w,h} (window-local logical px, the basis of
  //    gpui_content_bounds_). The marker describes the page THAT bar names,
  //    the window's own even under a Peek, so it resolves the page exactly as
  //    SyncTabsToGpui does and hangs under the marker.
  const std::string* page = event.FindString("page");
  if (page && *page != "window") {
    LOG(ERROR) << "site_settings_requested: unknown page \"" << *page << "\"";
    return;
  }
  content::WebContents* contents =
      !page ? EffectivePageWebContents()
      : ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  GURL url = contents->GetLastCommittedURL();
  if (!url.is_valid() || url.is_empty()) {
    return;
  }
  // Screen coords via this view's own screen bounds (it spans the window).
  // Without a sender anchor, hang under the site-settings button: the top
  // bar's right cluster sits just above the content island's top-right
  // corner.
  gfx::Rect screen = GetBoundsInScreen();
  gfx::Rect anchor(screen.x() + gpui_content_bounds_.right() - 44,
                   screen.y() + std::max(0, gpui_content_bounds_.y() - 34), 28,
                   28);
  if (const base::DictValue* rect = event.FindDict("anchor")) {
    anchor = gfx::Rect(
        screen.x() + static_cast<int>(rect->FindDouble("x").value_or(0)),
        screen.y() + static_cast<int>(rect->FindDouble("y").value_or(0)),
        std::max(0, static_cast<int>(rect->FindDouble("w").value_or(0))),
        std::max(0, static_cast<int>(rect->FindDouble("h").value_or(0))));
  }
  std::unique_ptr<PageInfoBubbleSpecification> specification =
      PageInfoBubbleSpecification::Builder(
          views::BubbleAnchor(), GetWidget()->GetNativeWindow(), contents, url)
          .AddAnchorRect(anchor)
          .Build();
  views::BubbleDialogDelegateView* bubble =
      PageInfoBubbleView::CreatePageInfoBubble(std::move(specification));
  bubble->GetWidget()->Show();
}

}  // namespace tangent
