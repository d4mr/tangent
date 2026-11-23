// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_PRESENTATION_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_PRESENTATION_H_

#include <optional>

#include "base/memory/raw_ref.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/point.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {

class TangentBrowserView;

// The Peek facts GPUI reports for a viewport, and the native effects they land
// on: the Peek page's geometry, the per-tick presentation (island recede,
// scrim, presented rect, snapshot alpha, plate), and the AppKit input claim
// over the island while a Peek page is attached. GPUI owns the clocks; this
// side applies, never interprets. Owned by the TangentBrowserView it serves,
// which it reads as a friend.
class TangentPeekPresentation {
 public:
  struct GeometryReceipt {
    gfx::Rect bounds;
    int corner_radius = 0;
  };
  // The Peek's LIVE presentation facts as last reported by GPUI: where the
  // island recede is this frame (0..1), the scrim colour laid between the
  // anchor page and the Peek page (alpha already recede-scaled; 0 = none), and
  // the Peek page's PRESENTED rect in window-logical px (the settled page
  // scaled-to-fill into it, anchored top-left; empty = identity) and the link
  // snapshot's opacity. This side applies them as native layer effects (island
  // transform / scrim layer / the Peek page layer's transform and snapshot
  // opacity, peek.md).
  struct PresentationReceipt {
    float recede = 0.0f;
    SkColor scrim = SK_ColorTRANSPARENT;
    gfx::Rect presented;
    float snapshot_alpha = 0.0f;
    SkColor plate = SK_ColorBLACK;
  };

  explicit TangentPeekPresentation(TangentBrowserView& view);
  TangentPeekPresentation(const TangentPeekPresentation&) = delete;
  TangentPeekPresentation& operator=(const TangentPeekPresentation&) = delete;
  ~TangentPeekPresentation();

  // Called from the FFI callbacks with GPUI's Peek page geometry and its
  // per-tick presentation.
  void SetBounds(const gfx::Rect& bounds, int corner_radius);
  const std::optional<GeometryReceipt>& bounds() const { return geometry_; }
  void SetPresentation(float recede,
                       SkColor scrim,
                       const gfx::Rect& presented,
                       float snapshot_alpha,
                       SkColor plate);
  const std::optional<PresentationReceipt>& presentation() const {
    return presentation_;
  }

  // True while a Peek overlay is attached and `point` (view-local) lies over
  // GPUI-owned Peek chrome: inside the island but outside the Peek's page
  // rect. Those presses route to GPUI (scrim dismiss, Peek bar, margin
  // controls); page-rect presses stay with the Peek's native web view.
  bool ChromeClaimsPoint(const gfx::Point& point) const;
  // Recompute the AppKit-level Peek input claim (the island, while a Peek
  // page is attached; the page itself sits above the overlay and takes its
  // own events) from the current presenter attachment and geometry. Single
  // recompute point, same rationale as UpdateGpuiMouseIntercept; called on
  // every geometry report, every page layout and on attach/park.
  void UpdateInputClaim();
  // PeekOverlayPresenter attached, re-laid or parked/detached the Peek
  // page: the input claim and every projection that follows the attached
  // Peek (its surfaces, its zoom) re-derive.
  void OnAttachmentChanged();

 private:
  const raw_ref<TangentBrowserView> view_;
  std::optional<GeometryReceipt> geometry_;
  std::optional<PresentationReceipt> presentation_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_PRESENTATION_H_
