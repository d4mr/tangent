// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

TangentPeekPresentation::TangentPeekPresentation(TangentBrowserView& view)
    : view_(view) {}

TangentPeekPresentation::~TangentPeekPresentation() = default;

void TangentPeekPresentation::SetPresentation(float recede,
                                              SkColor scrim,
                                              const gfx::Rect& presented,
                                              float snapshot_alpha,
                                              SkColor plate) {
  presentation_ =
      PresentationReceipt{recede, scrim, presented, snapshot_alpha, plate};
  view_->NoteCoreAnimationMutated();
  // Apply, never interpret: GPUI owns the clocks and reports per tick; each
  // fact lands on exactly one native layer effect. No relayout and no
  // WebContents resize on this path — the recede is a layer transform, the
  // scrim a solid-colour layer, the presented rect a scale-to-fill transform on
  // the Peek page layer, the snapshot alpha its snapshot layer's opacity, and
  // the plate its background colour (peek.md; GPUI derives the plate from the
  // link snapshot and the page colour). The layout re-applies all of it
  // whenever bounds settle (TangentBrowserViewLayout::Layout).
  if (view_->tangent_layout_) {
    view_->tangent_layout_->SetContentRecede(recede);
  }
  if (view_->peek_scrim_) {
    view_->peek_scrim_->SetScrimColor(scrim);
  }
  if (view_->transplant_controller_) {
    // A WebKit page sits above the compositor's scrim and carries its own.
    for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
      TangentContentEngine::ApplyScrim(
          view_->transplant_controller_->pane_contents(pane), scrim);
    }
    if (PeekOverlayPresenter* presenter =
            view_->transplant_controller_->peek_presenter()) {
      presenter->SetPresentation(presented, snapshot_alpha, plate);
    }
  }
  // No flush HERE: this runs inside GPUI's render, BEFORE GPUI paints and
  // presents its drawable for this tick. Flushing here committed the page's
  // geometry a vsync ahead of the bar. The one
  // commit is at the end of the host tick (OnFrameTick), after GPUI's
  // transaction-bound present joined the same transaction.
}

void TangentPeekPresentation::SetBounds(const gfx::Rect& bounds,
                                        int corner_radius) {
  if (bounds.IsEmpty()) {
    return;
  }
  geometry_ = GeometryReceipt{bounds, corner_radius};
  view_->NoteCoreAnimationMutated();
  // The receipt is the live authority for where the Peek's page shows; a
  // store-only receipt froze the native view at attach-time geometry, so a
  // window resize or sidebar change moved GPUI's card and scrim hole while the
  // page stayed put.
  PeekOverlayPresenter* presenter = view_->AttachedPeekPresenter();
  if (presenter && (presenter->bounds() != bounds ||
                    presenter->corner_radius() != corner_radius)) {
    presenter->SetBounds(presenter->target(), bounds, corner_radius);
    view_->InvalidateLayout();
  }
  UpdateInputClaim();
}

bool TangentPeekPresentation::ChromeClaimsPoint(const gfx::Point& point) const {
  const PeekOverlayPresenter* presenter = view_->AttachedPeekPresenter();
  return presenter && view_->gpui_content_bounds_.Contains(point) &&
         !presenter->bounds().Contains(point);
}

void TangentPeekPresentation::UpdateInputClaim() {
  if (!view_->gpui_handle_) {
    return;
  }
  // The claim is the whole island: the scrim, the Peek bar and the margin
  // controls are GPUI paint over it. The Peek PAGE needs no hole — its native
  // layer sits above the overlay and AppKit hit-tests it first.
  SetPeekInputClaimGpuiMac(view_->gpui_handle_,
                           view_->AttachedPeekPresenter()
                               ? view_->gpui_content_bounds_
                               : gfx::Rect());
}

void TangentPeekPresentation::OnAttachmentChanged() {
  UpdateInputClaim();
  view_->SyncZoomToGpui();
  if (view_->surfaces_controller_) {
    view_->surfaces_controller_->Refresh();
  }
}

}  // namespace tangent
