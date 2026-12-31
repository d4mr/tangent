// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_

#include <array>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/timer/timer.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_page_placements.h"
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
// Island recede: the reported island rect is ALWAYS the flush island. While a
// Peek recedes the anchor page, GPUI reports the live recede value per tick
// (TangentPeekPresentation::SetPresentation) and this layout applies it as ONE
// Core Animation transform on the views compositor superview
// (SetIslandRecedeGpuiMac) — never a relayout, never a WebContents resize,
// never a cc commit. GPUI paints its island chrome at the same receded edges,
// so the transformed page edges coincide with the chrome.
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

  // What a new page placement changed: nothing, only the panes inside the
  // island (a split or DevTools extent), or the island itself.
  enum class PageLayoutChange { kNone, kPanes, kIsland };
  // GPUI's page placement (tangent-ui devtools_dock.rs): the island and
  // each pane's page and docked DevTools.
  PageLayoutChange SetPageLayout(const GpuiPageLayout& layout);
  // Places the panes, their docked DevTools and their card corners where
  // the page layout says, and nothing else: all a split change needs, so a
  // divider drag step never runs a full layout.
  void PlacePanes();
  void SetSplitPreview(int offset);
  // The peeked sidebar's right edge in window points: the page is cut out
  // under it (zero = show the page everywhere). Never reflows the page.
  void SetSidebarPeek(int width);
  // Whether the island can hold `count` panes at the least size a pane may
  // have.
  bool HasRoomForPanes(int count, bool stacked) const;
  // Pushes the pane facts again even when unchanged: the answer to a split
  // ratio request the host refused, so GPUI drops the in-flight ratio it
  // held for the gesture and lays out the standing one.
  void RepushPaneFacts();
  // The docked DevTools divider containing `point` (top-down DIP), as
  // PlacePanes last published them.
  std::optional<GpuiDevToolsDivider> DividerAt(const gfx::Point& point) const;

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

  // Whether the screen shows every page where the divider says it is.
  bool pages_settled() const { return placements_.settled(); }
  // Whether the screen shows the pages where PlacePanes last put them. A newer
  // place that is only reported, as in a sidebar drag, doesn't count.
  bool placed_pages_shown() const {
    return shown_placement_ >= awaited_placement_;
  }
  // Tests: the pages stay where they are while everything drawn here moves on,
  // as a heavy page does for some frames. Releasing them places them.
  void HoldPagesForTesting(bool hold);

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
  // SetPageLayout, synchronously when its app is free.
  void PushPaneFacts();
  // GPUI's page placement; before its first report (or with no GPUI), the
  // fallback island with pane 0 filling it.
  GpuiPageLayout Placed() const;

  struct PaneFacts {
    uint32_t pane_count = 0;
    float split_ratio = 0.0f;
    uint32_t devtools_mask = 0;
    bool split_stacked = false;
    bool operator==(const PaneFacts&) const = default;
  };

  // The pages' pixels follow the divider some frames later. Until the screen
  // shows them in place, each card shows only its own page and its page's
  // background color (PagePlacements).
  // ReportPages takes a new placement, SyncPageCards shows what is known.
  void ReportPages();
  void SyncPageCards();
  // Asks the compositor when the last placed placement is on screen.
  void AwaitPages();
  void OnPagesPresented(uint64_t number);
  void OnPagesOverdue();
  PagePlacements placements_;
  // The newest placement's cards.
  std::vector<GpuiPageCard> page_cards_;
  uint64_t placed_placement_ = 0;
  uint64_t awaited_placement_ = 0;
  uint64_t shown_placement_ = 0;
  base::OneShotTimer pages_overdue_;
  bool hold_pages_for_testing_ = false;

  // The unmodified page placement. A drag changes only its hardware clip.
  void ApplyPageClip();
  gfx::Rect page_clip_;
  int page_radius_ = 0;
  int preview_offset_ = 0;
  int sidebar_peek_ = 0;
  bool single_page_ = false;

  raw_ptr<TangentBrowserView> browser_view_;
  // Empty island until GPUI's first report.
  GpuiPageLayout page_layout_;
  gfx::Rect island_rect_;
  float content_recede_ = 0.0f;
  std::optional<PaneFacts> pushed_pane_facts_;
  // The DevTools dividers last handed to the host view's cursor rects.
  std::vector<GpuiDevToolsDivider> published_dividers_;
  base::WeakPtrFactory<TangentBrowserViewLayout> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_LAYOUT_H_
