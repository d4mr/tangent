// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_layout.h"

#include <functional>

#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "chrome/browser/ui/views/infobars/infobar_container_view.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/view.h"

namespace tangent {

TangentBrowserViewLayout::TangentBrowserViewLayout(
    TangentBrowserView* browser_view)
    : browser_view_(browser_view) {}

TangentBrowserViewLayout::~TangentBrowserViewLayout() = default;

void TangentBrowserViewLayout::SetContentBounds(const gfx::Rect& bounds) {
  if (content_bounds_ != bounds) {
    content_bounds_ = bounds;
    if (browser_view_) {
      browser_view_->InvalidateLayout();
    }
  }
}

void TangentBrowserViewLayout::SetContentCornerRadius(int radius) {
  if (content_corner_radius_ != radius) {
    content_corner_radius_ = radius;
    corner_radius_applied_ = false;
  }
}

void TangentBrowserViewLayout::Layout(views::View* host) {
  if (!browser_view_) {
    return;
  }

  gfx::Rect host_bounds = host->GetLocalBounds();

  // 1. GPUI host: full window, at the back.
  if (views::View* gpui_host = browser_view_->gpui_host()) {
    gpui_host->SetBoundsRect(host_bounds);
  }

  // 2. Contents container: the rect GPUI reports (fallback until it does).
  gfx::Rect content_rect = content_bounds_;
  if (content_rect.IsEmpty()) {
    constexpr int kSidebarWidth = 200;
    constexpr int kUrlBarHeight = 28;
    constexpr int kEdgePadding = 6;
    content_rect =
        gfx::Rect(kSidebarWidth, kUrlBarHeight,
                  host_bounds.width() - kSidebarWidth - kEdgePadding,
                  host_bounds.height() - kUrlBarHeight - kEdgePadding);
  }

  if (views::View* contents_container = browser_view_->contents_container()) {
    contents_container->SetBoundsRect(content_rect);
    ApplyContentCornerRadius();
  }

  // Transplant host (Phase 1 view-transplant): a NativeViewHost hosting a
  // foreign-profile tab's NSView, at the same island rect and stacked above
  // contents_container. Empty (no attached view) when no cross-profile space is
  // shown, so this is a harmless no-op then.
  if (views::View* transplant_host =
          browser_view_->transplant_content_host()) {
    transplant_host->SetBoundsRect(content_rect);
  }

  // 3. Whitelist sweep: every direct child we do not explicitly place gets zero
  //    bounds. Chrome keeps growing new UI children (150 added a vertical tab
  //    strip, background region, separators, shadow overlays); so everything
  //    not listed is hidden. 0x0 bounds only: SetVisible(false) during layout
  //    re-enters layout and crashes.
  //
  //    Zeroing must RECURSE: a zeroed parent still hosts layer-backed
  //    descendants (Chrome 150's vertical tab-strip controls SetPaintToLayer),
  //    and setting the parent to 0x0 does not resize those descendant layers —
  //    they keep compositing at their old offset. Because the parent is parked
  //    at the window origin (0,0), the stray layers would surface in the
  //    top-left corner. Recursively zeroing collapses every descendant layer to
  //    0x0 as well.
  std::function<void(views::View*)> zero_subtree = [&](views::View* view) {
    view->SetBounds(0, 0, 0, 0);
    for (views::View* child : view->children()) {
      zero_subtree(child);
    }
  };
  views::View* gpui_host_view = browser_view_->gpui_host();
  views::View* extension_popup_anchor =
      browser_view_->extension_popup_anchor();
  views::View* contents_container_view = browser_view_->contents_container();
  views::View* transplant_host_view = browser_view_->transplant_content_host();
  for (views::View* child : host->children()) {
    if (child == gpui_host_view || child == extension_popup_anchor ||
        child == contents_container_view ||
        child == transplant_host_view) {
      continue;
    }
    // Infobars included: Chrome's popup surfaces (API-keys warning, session
    // restore, etc.) never render — Tangent surfaces anything important
    // through its own chrome.
    zero_subtree(child);
  }
}

gfx::Size TangentBrowserViewLayout::GetPreferredSize(
    const views::View* host) const {
  return gfx::Size(800, 600);
}

gfx::Size TangentBrowserViewLayout::GetPreferredSize(
    const views::View* host,
    const views::SizeBounds& available_size) const {
  return GetPreferredSize(host);
}

gfx::Size TangentBrowserViewLayout::GetMinimumSize(
    const views::View* host) const {
  return gfx::Size(600, 400);
}

void TangentBrowserViewLayout::ApplyContentCornerRadius() {
  if (corner_radius_applied_) {
    return;
  }
  views::View* contents_container = browser_view_->contents_container();
  if (!contents_container) {
    return;
  }
  if (!contents_container->layer()) {
    contents_container->SetPaintToLayer();
  }
  if (ui::Layer* layer = contents_container->layer()) {
    layer->SetRoundedCornerRadius(gfx::RoundedCornersF(
        0.0f, 0.0f, static_cast<float>(content_corner_radius_),
        static_cast<float>(content_corner_radius_)));
    layer->SetIsFastRoundedCorner(true);
    layer->SetMasksToBounds(true);
    // Must not clear opaquely: in the zero-tab empty state there is no web
    // content here, and an opaque layer blocks the desktop showthrough the
    // transparent window (GPUI's frost renders over the see-through hole).
    layer->SetFillsBoundsOpaquely(false);
    contents_container->SetBackground(nullptr);
    corner_radius_applied_ = true;
  }
}

}  // namespace tangent
