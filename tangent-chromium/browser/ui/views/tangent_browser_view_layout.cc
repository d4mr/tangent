// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_layout.h"

#include <algorithm>
#include <functional>
#include <string>
#include <vector>

#include "base/check_is_test.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "components/viz/common/frame_timing_details.h"
#include "content/public/browser/web_contents.h"
#include "chrome/browser/ui/views/infobars/infobar_container_view.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_peek_scrim_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_stock_surfaces.h"
#include "ui/compositor/compositor.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rounded_corners_f.h"
#include "ui/views/controls/native/native_view_host.h"
#include "ui/views/controls/webview/webview.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

namespace tangent {

namespace {

// GPU-accelerated rounded corners on `view`'s layer.
void ApplyLayerCorners(views::View* view, const gfx::RoundedCornersF& corners) {
  if (!view) {
    return;
  }
  if (!view->layer()) {
    view->SetPaintToLayer();
  }
  ui::Layer* layer = view->layer();
  layer->SetRoundedCornerRadius(corners);
  layer->SetIsFastRoundedCorner(true);
  layer->SetMasksToBounds(true);
  // A solid-colour layer (the Peek scrim) CHECKs on SetFillsBoundsOpaquely;
  // its opaqueness follows its colour's alpha.
  if (layer->type() != ui::LAYER_SOLID_COLOR) {
    layer->SetFillsBoundsOpaquely(false);
  }
  view->SetBackground(nullptr);
}

// A card hosting a native NSView: the NativeViewHost owns the platform clip
// for that child, so clipping only the Views layer would leave it square
// (the source of the discoloured corner wedge).
void ApplyNativeCorners(views::View* view,
                        views::NativeViewHost* native,
                        const gfx::RoundedCornersF& corners) {
  if (!view || !native) {
    return;
  }
  native->SetNativeViewCornerRadii(corners);
  ApplyLayerCorners(view, corners);
}

// GPUI's page layout says which outer corners each card owns: a single page
// both, each split pane both (each is a whole card under its own bar), and a
// docked DevTools card takes its pane's corner on its side (both, docked to
// the bottom). When there is no top bar, rects touching the island's top also
// own its upper rounded corners.
gfx::RoundedCornersF CardCorners(const GpuiPageLayout& placed,
                                 const gfx::Rect& rect,
                                 uint32_t corner_bits) {
  const float radius = static_cast<float>(placed.corner_radius);
  const bool at_top = placed.island.y() <= 12 && !rect.IsEmpty() &&
                      rect.y() <= placed.island.y() + 1;
  const float ul = (at_top && rect.x() <= placed.island.x() + 1) ? radius : 0.0f;
  const float ur = (at_top && rect.right() >= placed.island.right() - 1) ? radius : 0.0f;
  return gfx::RoundedCornersF(
      ul, ur,
      corner_bits & GpuiPaneLayout::kCornerBottomRight ? radius : 0.0f,
      corner_bits & GpuiPaneLayout::kCornerBottomLeft ? radius : 0.0f);
}

}  // namespace

GpuiDevToolsDivider DevToolsDivider(const GpuiPaneLayout& pane) {
  // The gap between the page and its panel, exactly as devtools_dock.rs
  // PaneLayout::divider reads it: a column when the panel shares the page's
  // top edge, else a row beneath the page.
  const gfx::Rect& page = pane.page;
  const gfx::Rect& devtools = pane.devtools;
  GpuiDevToolsDivider divider;
  if (page.IsEmpty() || devtools.IsEmpty()) {
    return divider;
  }
  divider.column = devtools.y() == page.y();
  if (!divider.column) {
    divider.rect = gfx::Rect(page.x(), page.bottom(), page.width(),
                             devtools.y() - page.bottom());
  } else if (devtools.x() > page.x()) {
    divider.rect = gfx::Rect(page.right(), page.y(),
                             devtools.x() - page.right(), page.height());
  } else {
    divider.rect = gfx::Rect(devtools.right(), page.y(),
                             page.x() - devtools.right(), page.height());
  }
  return divider;
}

GpuiDevToolsDivider SplitDivider(const GpuiPageLayout& layout) {
  // A pane's card is its page with any docked DevTools panel.
  const auto card = [](const GpuiPaneLayout& pane) {
    gfx::Rect rect = pane.page;
    rect.Union(pane.devtools);
    return rect;
  };
  const gfx::Rect leading = card(layout.panes[0]);
  const gfx::Rect trailing = card(layout.panes[1]);
  GpuiDevToolsDivider divider;
  divider.column = true;
  if (leading.IsEmpty() || trailing.IsEmpty() || !layout.panes[2].page.IsEmpty()) {
    return divider;
  }
  if (trailing.y() > leading.bottom()) {
    // Stacked: the lower pane's own bar sits between the cards, so the divider
    // is the pane gap directly under the upper card, across the island, exactly
    // as devtools_dock.rs split_divider reads it.
    constexpr int kPaneGap = 8;
    divider.column = false;
    divider.rect = gfx::Rect(leading.x(), leading.bottom(),
                             leading.width(),
                             std::min(kPaneGap, trailing.y() - leading.bottom()));
    return divider;
  }
  if (trailing.x() <= leading.right()) {
    return divider;
  }
  divider.rect = gfx::Rect(leading.right(), layout.island.y(),
                           trailing.x() - leading.right(),
                           layout.island.height());
  return divider;
}

namespace {

// Whether the host split `pane` belongs to stacks its panes: read from the
// authoritative host model (SplitTabVisualData), never cached here.
bool PaneSplitStacked(content::WebContents* pane) {
  tabs::TabInterface* tab =
      pane ? tabs::TabInterface::MaybeGetFromContents(pane) : nullptr;
  if (!tab || !tab->IsSplit()) {
    return false;
  }
  BrowserWindowInterface* home = tab->GetBrowserWindowInterface();
  TabStripModel* model = home ? home->GetTabStripModel() : nullptr;
  split_tabs::SplitTabData* data =
      model ? model->GetSplitData(*tab->GetSplit()) : nullptr;
  return data && data->visual_data()->split_layout() ==
                     split_tabs::SplitTabLayout::kStacked;
}

}  // namespace

TangentBrowserViewLayout::TangentBrowserViewLayout(
    TangentBrowserView* browser_view)
    : browser_view_(browser_view) {}

TangentBrowserViewLayout::~TangentBrowserViewLayout() = default;

TangentBrowserViewLayout::PageLayoutChange
TangentBrowserViewLayout::SetPageLayout(const GpuiPageLayout& layout) {
  if (page_layout_ == layout) {
    return PageLayoutChange::kNone;
  }
  const bool island_changed = page_layout_.island != layout.island ||
                              page_layout_.corner_radius != layout.corner_radius;
  page_layout_ = layout;
  ReportPages();
  return island_changed ? PageLayoutChange::kIsland : PageLayoutChange::kPanes;
}

GpuiPageLayout TangentBrowserViewLayout::Placed() const {
  if (!page_layout_.island.IsEmpty()) {
    return page_layout_;
  }
  GpuiPageLayout fallback;
  fallback.island = island_rect_;
  fallback.corner_radius = 8;
  fallback.panes[0].page = island_rect_;
  fallback.panes[0].page_corners =
      GpuiPaneLayout::kCornerBottomLeft | GpuiPaneLayout::kCornerBottomRight;
  return fallback;
}

bool TangentBrowserViewLayout::HasRoomForPanes(int count, bool stacked) const {
  // The least pane sizes, the gap between two panes and a lower pane's own
  // bar, as tangent-ui devtools_dock.rs lays them out.
  constexpr int kPaneGap = 8;
  constexpr int kMinSplitPane = 320;
  constexpr int kMinStackedPane = 200;
  constexpr int kStackedBar = 36;
  const gfx::Rect island = Placed().island;
  return stacked ? island.height() >= count * kMinStackedPane +
                                          (count - 1) * (kPaneGap + kStackedBar)
                 : island.width() >=
                       count * kMinSplitPane + (count - 1) * kPaneGap;
}

void TangentBrowserViewLayout::HoldPagesForTesting(bool hold) {
  CHECK_IS_TEST();
  hold_pages_for_testing_ = hold;
  if (!hold) {
    PlacePanes();
  }
}

void TangentBrowserViewLayout::PlacePanes() {
  if (hold_pages_for_testing_) {
    return;
  }
  TransplantController* transplant = browser_view_->transplant_controller();
  TangentDevToolsDockPresenter* devtools =
      browser_view_->devtools_dock_presenter();
  const GpuiPageLayout placed = Placed();
  const float radius = static_cast<float>(placed.corner_radius);
  const bool frameless_top = placed.island.y() <= 12;
  const auto radii = [&placed](const gfx::Rect& rect, uint32_t corner_bits) {
    return CardCorners(placed, rect, corner_bits);
  };
  // Compute extension side panel slide state first so we can keep BOTH cards
  // (left webpage + right side panel) locked to 120fps Core Animation without
  // hammering Blink with per-frame IPC resizes during the 240ms slide.
  TangentExtensionsController* extensions =
      browser_view_->extensions_controller();
  const bool has_side_panel = extensions && extensions->has_side_panel();
  constexpr int kPaneGap = 8;
  int target_panel_w = 0;
  int pages_right = placed.island.right();
  int remaining = 0;
  int shown_panel_w = 0;
  bool side_panel_sliding = false;
  if (has_side_panel && !placed.island.IsEmpty()) {
    const int max_panel = std::max(280, placed.island.width() - kPaneGap - 320);
    target_panel_w =
        std::clamp(extensions->side_panel_width(), 280, max_panel);
    int rightmost = placed.island.x();
    for (const GpuiPaneLayout& pane : placed.panes) {
      rightmost = std::max(rightmost, pane.page.right());
      rightmost = std::max(rightmost, pane.devtools.right());
    }
    if (rightmost > placed.island.x()) {
      pages_right = rightmost;
      remaining = std::max(0, placed.island.right() - pages_right);
    } else {
      remaining = target_panel_w + kPaneGap;
      pages_right =
          std::max(placed.island.x(), placed.island.right() - remaining);
    }
    const int gap = std::min(kPaneGap, remaining);
    shown_panel_w = std::max(0, remaining - gap);
    side_panel_sliding = remaining > 0 && shown_panel_w < target_panel_w;
  }

  // One outer clip can reveal a single page without resizing Blink each
  // frame. Internal edges (split panes or docked DevTools) must follow the
  // same frame as their Secant borders and divider hit targets.
  const bool single_page = placed.panes[1].page.IsEmpty() &&
                           placed.panes[0].devtools.IsEmpty();
  const bool clip_only_slide = single_page && side_panel_sliding;
  const bool pre_widen_single_pane =
      clip_only_slide && extensions->ConsumeSidePanelClosePreWiden();
  const bool skip_pane_bounds = clip_only_slide && !pre_widen_single_pane;

  for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
    if (skip_pane_bounds) {
      break;
    }
    views::View* host = transplant ? transplant->pane_host_view(pane) : nullptr;
    if (!host) {
      continue;
    }
    const GpuiPaneLayout& layout = placed.panes[pane];
    // The tab's unowned infobars, stock, take the top of the pane's page and
    // push it down, as a stock infobar does. With none, the page keeps its
    // whole rect.
    PaneStockSurfaces* stock = transplant->stock_surfaces(pane);
    const gfx::Rect raw_page =
        (pre_widen_single_pane && pane == 0) ? placed.island : layout.page;
    const gfx::Rect pane_page = stock ? stock->Place(raw_page) : raw_page;
    // The page fills its rect, unless DevTools' device toolbar (the toolbox
    // beneath it, which then owns the card's corners) has placed it inside.
    const gfx::Rect page =
        devtools ? devtools->PageBounds(pane, pane_page) : pane_page;
    host->SetBoundsRect(page);
    const uint32_t surface_corners =
        page == pane_page ? layout.page_corners : 0;
    const gfx::RoundedCornersF page_radii = radii(page, surface_corners);
    ApplyNativeCorners(host, static_cast<views::NativeViewHost*>(host),
                       page_radii);
    // A WebKit surface is an NSView sibling of the compositor, so the views
    // layer's clip doesn't reach it.
    TangentContentEngine::ApplyCorners(
        transplant->pane_contents(pane), radius,
        surface_corners & GpuiPaneLayout::kCornerBottomLeft,
        surface_corners & GpuiPaneLayout::kCornerBottomRight,
        page_radii.upper_left() > 0.0f,
        page_radii.upper_right() > 0.0f);
    if (devtools) {
      devtools->LayoutPane(pane, layout);
      views::WebView* frontend = devtools->web_view(pane);
      ApplyNativeCorners(frontend, frontend ? frontend->holder() : nullptr,
                         radii(layout.devtools, layout.devtools_corners));
      views::WebView* toolbox = devtools->toolbox_view(pane);
      ApplyNativeCorners(toolbox, toolbox ? toolbox->holder() : nullptr,
                         radii(pane_page, layout.page_corners));
    }
  }
  // The dividers move with every placement (each step of a divider drag);
  // the host view's cursor rects follow on change only.
  std::vector<GpuiDevToolsDivider> dividers;
  // The split divider: the gap between the two panes' cards (each a page and
  // any docked DevTools), the island's full height. GPUI draws it and runs its
  // drag; the cursor holds over the pages' side of it as over a DevTools
  // divider.
  if (GpuiDevToolsDivider split = SplitDivider(placed); !split.rect.IsEmpty()) {
    dividers.push_back(split);
  }
  for (const GpuiPaneLayout& pane : placed.panes) {
    if (GpuiDevToolsDivider divider = DevToolsDivider(pane);
        !divider.rect.IsEmpty()) {
      dividers.push_back(divider);
    }
  }
  // The extension shares the split's cursor rect and drag hold. Include
  // the header portion of its gap in both URL bar placements. A sliding
  // panel has no active handle.
  constexpr int kBarHeight = 36;
  if (has_side_panel && !extensions->is_side_panel_closing() &&
      shown_panel_w > 0 && shown_panel_w == target_panel_w) {
    const int top = placed.island.y() - (frameless_top ? 0 : kBarHeight);
    dividers.push_back({gfx::Rect(pages_right, top, kPaneGap,
                                  placed.island.bottom() - top),
                        /*column=*/true});
  }
  if (!browser_view_->is_sidebar_resizing() &&
      dividers != published_dividers_ && browser_view_->gpui_handle()) {
    published_dividers_ = dividers;
    SetDevToolsDividersGpuiMac(browser_view_->gpui_handle(), dividers);
  }
  // Place the extension side panel's native AppKit clip layer and hardware-clip
  // `DisplayCALayerTree` to the webpage's live right edge (`pages_right`) in
  // the exact same Core Animation transaction so BOTH trays move 1:1 with
  // their Secant headers at 120fps.
  if (has_side_panel && !placed.island.IsEmpty()) {
    const int header_offset = frameless_top ? kBarHeight : 0;
    const int panel_y = placed.island.y() + header_offset;
    const gfx::Rect clip_bounds =
        shown_panel_w > 0
            ? gfx::Rect(placed.island.right() - shown_panel_w, panel_y,
                        shown_panel_w,
                        std::max(0, placed.island.bottom() - panel_y))
            : gfx::Rect();
    extensions->LayoutSidePanel(clip_bounds, target_panel_w, radius);
  }
  browser_view_->SyncIslandGapBackground(!dividers.empty() || remaining > 0);
  if (browser_view_->gpui_handle()) {
    gfx::Rect page_clip = placed.island;
    if (has_side_panel && remaining > 0 && !placed.island.IsEmpty()) {
      page_clip.set_width(std::max(0, pages_right - placed.island.x()));
    }
    page_clip_ = page_clip;
    page_radius_ = placed.corner_radius;
    single_page_ = single_page;
    if (!single_page_) {
      preview_offset_ = 0;
    }
    ApplyPageClip();
  }
  ReportPages();
  placed_placement_ = placements_.newest();
  AwaitPages();
  // The panes' NSView frames and Core Animation island clip just moved (a
  // sidebar resize, divider drag step, split ratio, or shown pane): commit
  // them in this tick's Core Animation transaction, with the overlay and
  // underlay frames that drew the bars, plates, rings and divider at the same
  // placement, as ApplyContentRecede does for the recede. Left to the run
  // loop's implicit commit, the pages land a transaction apart from the chrome
  // around them.
  browser_view_->NoteCoreAnimationMutated();
}

void TangentBrowserViewLayout::ReportPages() {
  if (!browser_view_->gpui_handle()) {
    return;
  }
  const GpuiPageLayout placed = Placed();
  TransplantController* transplant = browser_view_->transplant_controller();
  TangentDevToolsDockPresenter* devtools =
      browser_view_->devtools_dock_presenter();
  PagePlacements::Placement placement;
  page_cards_.clear();
  const auto add = [&](const gfx::Rect& rect, uint32_t corners,
                       content::WebContents* page) {
    if (rect.IsEmpty()) {
      return;
    }
    placement.push_back({rect, reinterpret_cast<uintptr_t>(page)});
    GpuiPageCard card;
    card.card = rect;
    card.corners = CardCorners(placed, rect, corners);
    // A page drawn by Secant or WebKit moves with the divider by itself, and
    // its card is not Chromium's to paint.
    if (page && !TangentBrowserView::IsSecantOwnedPage(page) &&
        !TangentContentEngine::IsCarrier(page)) {
      const std::optional<SkColor> background = page->GetBackgroundColor();
      if (background && SkColorGetA(*background) == SK_AlphaOPAQUE) {
        card.background = background;
      }
    }
    page_cards_.push_back(card);
  };
  for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
    const GpuiPaneLayout& layout = placed.panes[pane];
    add(layout.page, layout.page_corners,
        transplant ? transplant->pane_contents(pane) : nullptr);
    add(layout.devtools, layout.devtools_corners,
        devtools ? devtools->BoundFrontendContents(pane) : nullptr);
  }
  placements_.Report(std::move(placement));
  SyncPageCards();
}

void TangentBrowserViewLayout::SyncPageCards() {
  if (!browser_view_->gpui_handle()) {
    return;
  }
  std::vector<GpuiPageCard> cards = page_cards_;
  // A page alone has no divider to lie over: the island's clip holds it.
  if (cards.size() < 2 || placements_.settled()) {
    cards.clear();
  } else {
    const std::vector<gfx::Rect> own = placements_.OwnParts();
    for (size_t i = 0; i < cards.size(); ++i) {
      cards[i].own = own[i];
    }
  }
  SetPageCardsGpuiMac(browser_view_->gpui_handle(), cards);
  browser_view_->NoteCoreAnimationMutated();
}

void TangentBrowserViewLayout::AwaitPages() {
  if (placements_.settled() || awaited_placement_ == placed_placement_) {
    return;
  }
  awaited_placement_ = placed_placement_;
  views::Widget* widget = browser_view_->GetWidget();
  ui::Compositor* compositor = widget ? widget->GetCompositor() : nullptr;
  if (!compositor) {
    OnPagesPresented(placed_placement_);
    return;
  }
  compositor->RequestSuccessfulPresentationTimeForNextFrame(base::BindOnce(
      [](base::WeakPtr<TangentBrowserViewLayout> self, uint64_t number,
         const viz::FrameTimingDetails&) {
        if (self) {
          self->OnPagesPresented(number);
        }
      },
      weak_factory_.GetWeakPtr(), placed_placement_));
  compositor->ScheduleDraw();
  pages_overdue_.Start(FROM_HERE, base::Seconds(1), this,
                       &TangentBrowserViewLayout::OnPagesOverdue);
}

void TangentBrowserViewLayout::OnPagesPresented(uint64_t number) {
  placements_.Presented(number);
  shown_placement_ = std::max(shown_placement_, number);
  if (placed_pages_shown()) {
    pages_overdue_.Stop();
  }
  SyncPageCards();
  if (placed_pages_shown()) {
    browser_view_->OnPlacedPagesShown();
  }
}

void TangentBrowserViewLayout::OnPagesOverdue() {
  views::Widget* widget = browser_view_->GetWidget();
  ui::Compositor* compositor = widget ? widget->GetCompositor() : nullptr;
  if (!compositor || !compositor->IsVisible()) {
    // Nobody sees the window, and it is drawn anew before it shows again.
    OnPagesPresented(placements_.newest());
    return;
  }
  // The answer can be lost with a GPU process. Draw and ask again; until it
  // comes, the cards keep to their own pages.
  awaited_placement_ = 0;
  compositor->ScheduleFullRedraw();
  AwaitPages();
}

void TangentBrowserViewLayout::SetSplitPreview(int offset) {
  if (!browser_view_->gpui_handle() || !single_page_ ||
      offset == preview_offset_) {
    return;
  }
  preview_offset_ = offset;
  ApplyPageClip();
  browser_view_->NoteCoreAnimationMutated();
}

void TangentBrowserViewLayout::ApplyPageClip() {
  gfx::Rect clip = page_clip_;
  std::optional<int> anchor;
  if (preview_offset_ && !clip.IsEmpty()) {
    // Leave the compositor surface and Blink viewport at their original size.
    // Pin the content's leading edge to the moving clip, cropping the trailing edge.
    const int limit = std::min(clip.width() - 1, clip.width() / 2 + 5);
    const int offset = std::clamp(preview_offset_, -limit, limit);
    anchor = clip.x();
    clip.set_x(clip.x() + std::max(0, offset));
    clip.set_width(clip.width() - std::abs(offset));
  }
  if (sidebar_peek_ > clip.x() && !clip.IsEmpty()) {
    // Cut the page out under the peeked sidebar without moving or reflowing it:
    // the outer box's own frame shows where the page was.
    const int cut = std::min(sidebar_peek_ - clip.x(), clip.width());
    clip.set_x(clip.x() + cut);
    clip.set_width(clip.width() - cut);
    anchor.reset();
  }
  SetIslandClipGpuiMac(browser_view_->gpui_handle(), clip, page_radius_, anchor);
}

void TangentBrowserViewLayout::SetSidebarPeek(int width) {
  width = std::max(0, width);
  if (sidebar_peek_ == width) {
    return;
  }
  sidebar_peek_ = width;
  ApplyPageClip();
  const gfx::Rect island = page_layout_.island;
  gfx::Rect resize_zone;
  if (sidebar_peek_ > 0) {
    SetTrafficLightsClipGpuiMac(browser_view_->gpui_handle(), 10000.0);
    resize_zone = gfx::Rect(sidebar_peek_ - 6, island.y(), 12, island.height());
  } else {
    SetTrafficLightsClipGpuiMac(browser_view_->gpui_handle(), island.x());
    if (island.x() > 8) {
      resize_zone = gfx::Rect(island.x() - 6, island.y(), 12, island.height());
    }
  }
  SetSidebarResizeZoneGpuiMac(browser_view_->gpui_handle(), resize_zone);
  browser_view_->NoteCoreAnimationMutated();
}

std::optional<GpuiDevToolsDivider> TangentBrowserViewLayout::DividerAt(
    const gfx::Point& point) const {
  for (const GpuiDevToolsDivider& divider : published_dividers_) {
    if (divider.rect.Contains(point)) {
      return divider;
    }
  }
  return std::nullopt;
}

void TangentBrowserViewLayout::RepushPaneFacts() {
  pushed_pane_facts_.reset();
  PushPaneFacts();
}

void TangentBrowserViewLayout::PushPaneFacts() {
  if (!browser_view_->gpui_handle()) {
    return;
  }
  TransplantController* transplant = browser_view_->transplant_controller();
  TangentDevToolsDockPresenter* devtools =
      browser_view_->devtools_dock_presenter();
  PaneFacts facts;
  facts.pane_count = transplant ? transplant->pane_count() : 0;
  if (facts.pane_count >= 2) {
    facts.split_ratio = static_cast<float>(transplant->split_ratio());
    facts.split_stacked = PaneSplitStacked(transplant->pane_contents(0));
  }
  for (uint32_t i = 0; devtools && i < facts.pane_count; ++i) {
    if (devtools->BoundFrontendContents(i)) {
      facts.devtools_mask |= 1u << i;
    }
  }
  if (pushed_pane_facts_ == facts) {
    return;
  }
  pushed_pane_facts_ = facts;
  SetPagePanesGpuiMac(browser_view_->gpui_handle(), facts.pane_count,
                      facts.split_ratio, facts.devtools_mask,
                      facts.split_stacked);
}

// static The recede is ONE Core Animation transform on Chromium's views
// compositor superview (SetIslandRecedeGpuiMac, peek.md): every page the views
// compositor draws — panes, dock, the native Peek scrim — recedes together,
// with no cc commit, no viz round-trip and no WebContents resize, in the same
// CA transaction as the GPUI overlay's frame. The views tree is untouched: no
// layer is created or transformed here, and the NSView frames stay at the flush
// island (TangentNativeViewHost keeps them there by construction).
void TangentBrowserViewLayout::ApplyContentRecede() {
  if (!browser_view_ || !browser_view_->gpui_handle()) {
    return;
  }
  SetIslandRecedeGpuiMac(browser_view_->gpui_handle(), island_rect_,
                         kPeekRecedeInset * content_recede_);
  browser_view_->NoteCoreAnimationMutated();
}

void TangentBrowserViewLayout::SetContentRecede(float recede) {
  recede = std::clamp(recede, 0.0f, 1.0f);
  const float previous = content_recede_;
  content_recede_ = recede;
  ApplyContentRecede();
  // Receipt at the transaction edges only (docs/engineering-rules.md rule 8;
  // never at interaction rate): when the report ARRIVES at exactly 0 or 1, read
  // the layers back. A loud log, never a CHECK and never a rollback — the value
  // is GPUI's fact; a mismatch is a presentation bug to fix, not a state to
  // repair.
  if (previous != recede && (recede == 0.0f || recede == 1.0f)) {
    std::string mismatch;
    if (VerifyContentRecede(recede, &mismatch)) {
      VLOG(1) << "tangent-diag: content recede receipt verified recede="
              << recede << " island=" << island_rect_.ToString();
    } else {
      VLOG(1) << "tangent-diag: content recede receipt MISMATCH recede="
              << recede << " view=" << mismatch
              << " island=" << island_rect_.ToString();
    }
  }
}

bool TangentBrowserViewLayout::VerifyContentRecede(
    float expected_recede,
    std::string* mismatch) const {
  expected_recede = std::clamp(expected_recede, 0.0f, 1.0f);
  if (!browser_view_ || !browser_view_->gpui_handle()) {
    if (mismatch) {
      *mismatch = "no GPUI handle";
    }
    return false;
  }
  return VerifyIslandRecedeGpuiMac(browser_view_->gpui_handle(), island_rect_,
                                   kPeekRecedeInset * expected_recede,
                                   mismatch);
}

void TangentBrowserViewLayout::Layout(views::View* host) {
  if (!browser_view_) {
    return;
  }

  gfx::Rect host_bounds = host->GetLocalBounds();

  // 1. GPUI host: full window, at the back. The chrome's pane covers the
  //    same rect: accessibility hit testing reaches GPUI's tree through it.
  if (views::View* gpui_host = browser_view_->gpui_host()) {
    gpui_host->SetBoundsRect(host_bounds);
  }
  if (views::View* chrome_pane = browser_view_->chrome_pane()) {
    chrome_pane->SetBoundsRect(host_bounds);
  }

  // 2. Contents container: the rect GPUI reports (fallback until it does).
  //    The report is ALWAYS the flush island; the Peek recede is a layer
  //    transform applied below, never a different rect.
  gfx::Rect content_rect = page_layout_.island;
  if (content_rect.IsEmpty()) {
    constexpr int kSidebarWidth = 200;
    constexpr int kUrlBarHeight = 28;
    constexpr int kEdgePadding = 6;
    content_rect =
        gfx::Rect(kSidebarWidth, kUrlBarHeight,
                  host_bounds.width() - kSidebarWidth - kEdgePadding,
                  host_bounds.height() - kUrlBarHeight - kEdgePadding);
  }
  island_rect_ = content_rect;

  if (views::View* contents_container = browser_view_->contents_container()) {
    contents_container->SetBoundsRect(content_rect);
  }

  // Transplant pane hosts: NativeViewHosts hosting hidden-host tabs' NSViews,
  // stacked above contents_container. Where each one goes is GPUI's page
  // layout: a single page fills the island; a split divides it by the host
  // split's SplitTabVisualData ratio (cached on the transplant from the
  // authoritative host model), pushed below as a fact.
  TransplantController* transplant = browser_view_->transplant_controller();
  const auto is_pane = [transplant](views::View* child) {
    for (int i = 0; transplant && i < TransplantController::kMaxPanes; ++i) {
      if (child == transplant->pane_host_view(i)) {
        return true;
      }
    }
    return false;
  };
  PeekOverlayPresenter* peek =
      transplant ? transplant->peek_presenter() : nullptr;
  TangentDevToolsDockPresenter* devtools =
      browser_view_->devtools_dock_presenter();
  TangentPeekScrimView* peek_scrim = browser_view_->peek_scrim();
  if (peek) {
    // Bounds settled: re-pin the Peek page LAYER (its frame in the content
    // view, and the presentation it carries) to the presenter's facts. The
    // layer is not a child of this tree, so this is its one layout hook.
    peek->ApplyLayout();
  }
  // Each pane where GPUI's page layout puts it (devtools_dock.rs): the split
  // and the docked DevTools split are both computed there, from the facts
  // pushed here.
  PushPaneFacts();
  PlacePanes();
  // The native Peek scrim covers the island content rect exactly (same rect
  // as contents_container); it sits between the anchor page and the Peek
  // page in z (EnsureIslandLayerOrder) and rides the same recede transform.
  if (peek_scrim) {
    peek_scrim->SetBoundsRect(content_rect);
  }
  ApplyContentCornerRadius();
  // Bounds are settled: (re)apply the island recede transform in each
  // child's new layer-local coordinates. Identity at 0.
  ApplyContentRecede();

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
    if (view->bounds() != gfx::Rect(0, 0, 0, 0)) {
      view->SetBounds(0, 0, 0, 0);
    }
    for (views::View* child : view->children()) {
      zero_subtree(child);
    }
  };
  views::View* gpui_host_view = browser_view_->gpui_host();
  views::View* chrome_pane = browser_view_->chrome_pane();
  views::View* contents_container_view = browser_view_->contents_container();
  for (views::View* child : host->children()) {
    if (child == gpui_host_view || child == chrome_pane ||
        child == contents_container_view || is_pane(child) || child == peek_scrim ||
        (transplant && transplant->OwnsStockSurfaceView(child)) ||
        (devtools && devtools->IsManagedView(child))) {
      continue;
    }
    // BrowserView's own infobar container included: it never shows a tab's
    // infobars in a Tangent window (a hidden host never presents them, and
    // a viewport shell's own tab strip holds no tabs). A presented tab's
    // unowned infobars show in its pane's stock strip, placed above.
    zero_subtree(child);
  }

  // 4. Z-order inside the island: [island content] < Peek scrim < Peek page.
  //    Re-asserted here (after the children loop above — ReorderChildView
  //    rotates the child list) because the dock presenter and the lazy
  //    second pane host append children out of that order.
  browser_view_->EnsureIslandLayerOrder();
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

// The island's own cards: the page-coloured URL strip owns both top
// corners, so the contents container and the native Peek scrim (which
// covers the page card exactly; a square corner would tint the frame in the
// notch) own both bottom ones. Each pane's cards are PlacePanes'.
void TangentBrowserViewLayout::ApplyContentCornerRadius() {
  const float radius = static_cast<float>(Placed().corner_radius);
  const gfx::RoundedCornersF both_bottom(0.0f, 0.0f, radius, radius);
  ApplyLayerCorners(browser_view_->contents_container(), both_bottom);
  ApplyLayerCorners(browser_view_->peek_scrim(), both_bottom);
}

}  // namespace tangent
