// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_

#include "base/memory/raw_ptr.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/layout/layout_manager.h"

namespace views {
class View;
}

namespace tangent {

class TangentBrowserView;

// Layout for TangentBrowserView:
// 1. gpui_host_ — full window (GPUI frame renders behind everything)
// 2. contents_container_ — the rect GPUI reports (web content island)
// 3. Chrome UI views (top_container) — hidden via 0x0 bounds. Never call
//    SetVisible(false) here: that re-enters layout and crashes.
// 4. Infobar container — pinned to the top of the content rect so infobars
//    keep functioning until replaced with GPUI UI.
class TangentBrowserViewLayout : public views::LayoutManager {
 public:
  explicit TangentBrowserViewLayout(TangentBrowserView* browser_view);
  TangentBrowserViewLayout(const TangentBrowserViewLayout&) = delete;
  TangentBrowserViewLayout& operator=(const TangentBrowserViewLayout&) =
      delete;
  ~TangentBrowserViewLayout() override;

  void SetContentBounds(const gfx::Rect& bounds);
  void SetContentCornerRadius(int radius);

  // views::LayoutManager:
  void Layout(views::View* host) override;
  gfx::Size GetPreferredSize(const views::View* host) const override;
  gfx::Size GetPreferredSize(
      const views::View* host,
      const views::SizeBounds& available_size) const override;
  gfx::Size GetMinimumSize(const views::View* host) const override;

 private:
  void ApplyContentCornerRadius();

  raw_ptr<TangentBrowserView> browser_view_;
  gfx::Rect content_bounds_;
  int content_corner_radius_ = 8;
  bool corner_radius_applied_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
