// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_layout.h"

#include <algorithm>
#include <functional>
#include <string>
#include <vector>

#include "base/logging.h"
#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "chrome/browser/ui/views/infobars/infobar_container_view.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/ui/views/tangent_peek_scrim_view.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/controls/native/native_view_host.h"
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
  content_corner_radius_ = radius;
}

bool TangentBrowserViewLayout::SetPaneLayout(int pane,
                                             const GpuiPaneLayout& layout) {
  if (pane < 0 || pane > 1 || pane_layouts_[pane] == layout) {
    return false;
  }
  pane_layouts_[pane] = layout;
  return true;
}

void TangentBrowserViewLayout::PushPaneFacts() {
  if (!browser_view_->gpui_handle()) {
    return;
  }
  TransplantController* transplant = browser_view_->transplant_controller();
  TangentDevToolsDockPresenter* devtools =
      browser_view_->devtools_dock_presenter();
  PaneFacts facts;
  facts.split = transplant && transplant->is_split() &&
                transplant->pane_host_view(1);
  facts.split_ratio =
      facts.split ? static_cast<float>(transplant->split_ratio()) : 0.0f;
  facts.devtools0 = devtools && devtools->BoundFrontendContents(0);
  facts.devtools1 = devtools && devtools->BoundFrontendContents(1);
  if (pushed_pane_facts_ == facts) {
    return;
  }
  pushed_pane_facts_ = facts;
  SetPagePanesGpuiMac(browser_view_->gpui_handle(), facts.split,
                      facts.split_ratio, facts.devtools0, facts.devtools1);
}

gfx::Rect TangentBrowserViewLayout::PageRect(int pane,
                                             const gfx::Rect& island) const {
  const gfx::Rect& page = pane_layouts_[pane].page;
  return page.IsEmpty() && pane == 0 && !pushed_pane_facts_ ? island : page;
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
  views::View* pane0 = transplant ? transplant->pane_host_view(0) : nullptr;
  views::View* pane1 = transplant ? transplant->pane_host_view(1) : nullptr;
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
  if (pane0) {
    if (devtools) {
      devtools->LayoutPane(0, pane_layouts_[0]);
    }
    pane0->SetBoundsRect(PageRect(0, content_rect));
  }
  if (pane1) {
    if (devtools) {
      devtools->LayoutPane(1, pane_layouts_[1]);
    }
    pane1->SetBoundsRect(PageRect(1, content_rect));
  }
  // The native Peek scrim covers the island content rect exactly (same rect
  // as contents_container); it sits between the anchor page and the Peek
  // page in z (EnsureIslandLayerOrder) and rides the same recede transform.
  if (peek_scrim) {
    peek_scrim->SetBoundsRect(content_rect);
  }
  // Corner ownership follows the composite page card, not whichever native
  // child happens to host the page: GPUI's page layout names each card's
  // outer corners. Apply after the panes are placed.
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
    view->SetBounds(0, 0, 0, 0);
    for (views::View* child : view->children()) {
      zero_subtree(child);
    }
  };
  views::View* gpui_host_view = browser_view_->gpui_host();
  views::View* chrome_pane = browser_view_->chrome_pane();
  views::View* contents_container_view = browser_view_->contents_container();
  for (views::View* child : host->children()) {
    if (child == gpui_host_view || child == chrome_pane ||
        child == contents_container_view || child == pane0 ||
        child == pane1 || child == peek_scrim ||
        (devtools && devtools->IsManagedView(child))) {
      continue;
    }
    // Infobars included: Chrome's popup surfaces (API-keys warning, session
    // restore, etc.) never render — Tangent surfaces anything important
    // through its own chrome.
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

void TangentBrowserViewLayout::ApplyContentCornerRadius() {
  views::View* contents_container = browser_view_->contents_container();
  if (!contents_container) {
    return;
  }
  const float radius = static_cast<float>(content_corner_radius_);
  const gfx::RoundedCornersF both_bottom(0.0f, 0.0f, radius, radius);

  // GPU-accelerated rounded corners (Brave's technique). The page-coloured
  // URL strip owns both top corners; every native content surface is square
  // at that seam and owns only its outer bottom card corner(s).
  auto apply_layer = [](views::View* view,
                        const gfx::RoundedCornersF& corners) {
    if (!view) {
      return;
    }
    if (!view->layer()) {
      view->SetPaintToLayer();
    }
    if (ui::Layer* layer = view->layer()) {
      layer->SetRoundedCornerRadius(corners);
      layer->SetIsFastRoundedCorner(true);
      layer->SetMasksToBounds(true);
      // A solid-colour layer (the Peek scrim) CHECKs on
      // SetFillsBoundsOpaquely; its opaqueness follows its colour's alpha.
      if (layer->type() != ui::LAYER_SOLID_COLOR) {
        layer->SetFillsBoundsOpaquely(false);
      }
      view->SetBackground(nullptr);
    }
  };

  apply_layer(contents_container, both_bottom);
  // The native Peek scrim covers the page card exactly, so it shares the
  // card's bottom corners — a square scrim corner would tint the frame in
  // the page's corner notch.
  apply_layer(browser_view_->peek_scrim(), both_bottom);

  TransplantController* transplant = browser_view_->transplant_controller();
  views::View* pane0 = transplant ? transplant->pane_host_view(0) : nullptr;
  views::View* pane1 = transplant ? transplant->pane_host_view(1) : nullptr;
  auto apply_native_pane = [&apply_layer](
                               views::View* pane,
                               const gfx::RoundedCornersF& corners) {
    if (!pane) {
      return;
    }
    // NativeViewHost owns the platform clip for the hosted WebContents NSView;
    // clipping only the ordinary Views layer leaves that transplanted child
    // square (the source of the discoloured corner wedge).
    auto* native_host = static_cast<views::NativeViewHost*>(pane);
    native_host->SetNativeViewCornerRadii(corners);
    apply_layer(pane, corners);
  };
  // GPUI's page layout says which outer corners each card owns: a single
  // page both, a split one each, and a docked DevTools card takes its
  // pane's corner on its side (both, docked to the bottom).
  const auto radii = [radius](uint32_t corner_bits) {
    return gfx::RoundedCornersF(
        0.0f, 0.0f,
        corner_bits & GpuiPaneLayout::kCornerBottomRight ? radius : 0.0f,
        corner_bits & GpuiPaneLayout::kCornerBottomLeft ? radius : 0.0f);
  };
  // Before GPUI has placed anything pane 0 fills the island (PageRect).
  const uint32_t pane0_corners =
      pushed_pane_facts_ ? pane_layouts_[0].page_corners
                         : GpuiPaneLayout::kCornerBottomLeft |
                               GpuiPaneLayout::kCornerBottomRight;
  apply_native_pane(pane0, radii(pane0_corners));
  apply_native_pane(pane1, radii(pane_layouts_[1].page_corners));
  if (TangentDevToolsDockPresenter* devtools =
          browser_view_->devtools_dock_presenter()) {
    devtools->SetPaneCornerRadii(0, radii(pane_layouts_[0].devtools_corners));
    devtools->SetPaneCornerRadii(1, radii(pane_layouts_[1].devtools_corners));
  }
}
}

}  // namespace tangent
