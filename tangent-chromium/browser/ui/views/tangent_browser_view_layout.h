// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_

#include <array>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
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
//
// Island recede: the reported island rect is ALWAYS the flush island.
// While a Peek recedes the anchor page, GPUI reports the live recede value
// per tick (TangentBrowserView::SetGpuiPeekPresentation) and this layout
// applies it as ONE Core Animation transform on the views compositor
// superview (SetIslandRecedeGpuiMac) — never a relayout, never a WebContents
// resize, never a cc commit. GPUI paints its island chrome at the same
// receded edges, so the transformed page edges coincide with the chrome.
class TangentBrowserViewLayout : public views::LayoutManager {
 public:
  // The recede inset at recede == 1, logical px per edge (tangent-ui
  // state.rs PEEK_RECEDE_INSET). The transform insets by
  // kPeekRecedeInset * recede on EVERY edge.
  static constexpr float kPeekRecedeInset = 9.0f;

  explicit TangentBrowserViewLayout(TangentBrowserView* browser_view);
  TangentBrowserViewLayout(const TangentBrowserViewLayout&) = delete;
  TangentBrowserViewLayout& operator=(const TangentBrowserViewLayout&) =
      delete;
  ~TangentBrowserViewLayout() override;

  void SetContentBounds(const gfx::Rect& bounds);
  void SetContentCornerRadius(int radius);

  // GPUI's placement of pane 0 or 1 (tangent-ui devtools_dock.rs): page,
  // docked DevTools and divider. Returns whether it changed.
  bool SetPaneLayout(int pane, const GpuiPaneLayout& layout);
  const std::array<GpuiPaneLayout, 2>& pane_layouts() const {
    return pane_layouts_;
  }

  // The island recede for THIS frame, in [0, 1]. Applies the layer transform
  // to every island content view immediately (no relayout); Layout re-applies
  // it whenever bounds settle. Identity is set explicitly at 0.
  void SetContentRecede(float recede);

  // Read back the compositor superview's actual Core Animation transform
  // against the one `expected_recede` implies for the island rect this
  // layout last laid (VerifyIslandRecedeGpuiMac). Used by the edge receipt
  // (SetContentRecede at exactly 0/1) and the invariant checker; never at
  // interaction rate.
  bool VerifyContentRecede(float expected_recede, std::string* mismatch) const;

  // views::LayoutManager:
  void Layout(views::View* host) override;
  gfx::Size GetPreferredSize(const views::View* host) const override;
  gfx::Size GetPreferredSize(
      const views::View* host,
      const views::SizeBounds& available_size) const override;
  gfx::Size GetMinimumSize(const views::View* host) const override;

 private:
  void ApplyContentCornerRadius();
  void ApplyContentRecede();
  // Pushes the pane facts GPUI's page layout needs (split, ratio, docked
  // DevTools per pane) when they change. GPUI answers through
  // SetPaneLayout, synchronously when its app is free.
  void PushPaneFacts();
  // The page rect of `pane`: GPUI's, or the island for pane 0 before GPUI
  // has placed anything (the same pre-report fallback as the island).
  gfx::Rect PageRect(int pane, const gfx::Rect& island) const;

  struct PaneFacts {
    bool split = false;
    float split_ratio = 0.0f;
    bool devtools0 = false;
    bool devtools1 = false;
    bool operator==(const PaneFacts&) const = default;
  };

  raw_ptr<TangentBrowserView> browser_view_;
  gfx::Rect content_bounds_;
  gfx::Rect island_rect_;
  int content_corner_radius_ = 8;
  float content_recede_ = 0.0f;
  std::array<GpuiPaneLayout, 2> pane_layouts_;
  std::optional<PaneFacts> pushed_pane_facts_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
