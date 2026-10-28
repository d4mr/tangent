// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_LAYER_VIEW_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_LAYER_VIEW_H_

#include <cstdint>
#include <memory>
#include <vector>

#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/native_ui_types.h"

namespace tangent {

// The Peek PAGE's native layer: one AppKit view in the
// viewport's content view that sorts ABOVE the GPUI overlay (Chromium's
// SubviewSorter honours `-tangentAboveOverlay`, apply-wiring.py), hosting the
// Peek WebContents' NSView BARE — never through a views::NativeViewHost, so
// the page keeps drawing through its own CALayer instead of the views
// compositor that sits below the overlay. Everything the card's page area
// needs travels with this one layer: the opaque plate under an unpainted
// page (black, or the page colour), the link snapshot of the open's first
// frames, the bottom-corner rounding, and the open growth / close melt as a
// scale-to-fill transform of the settled page into the presented rect.
//
// Pure presentation adapter: it owns no Peek fact. The presenter
// (PeekOverlayPresenter) tells it what to show; GPUI reports the motion
// values per tick; this class applies and never interprets (rule 19).
// Coordinates in are widget top-down DIP (views space); the flip into
// AppKit's bottom-up content view is the one place it happens.
class PeekNativeLayer {
 public:
  PeekNativeLayer();
  PeekNativeLayer(const PeekNativeLayer&) = delete;
  PeekNativeLayer& operator=(const PeekNativeLayer&) = delete;
  ~PeekNativeLayer();

  // Insert the layer view into `content_view` (the widget's root NSView),
  // above every sibling. Idempotent. False when there is no content view.
  bool Insert(gfx::NativeView content_view);
  // Remove it from its superview (the page view, if hosted, goes with it;
  // callers detach the page first so the WebContents sees the removal).
  void Remove();
  bool is_inserted() const;

  // Host `page_view` (the Peek WebContents' NSView) as the layer's page,
  // filling it. Clear detaches it from the layer (removeFromSuperview).
  void SetPageView(gfx::NativeView page_view);
  void ClearPageView();
  gfx::NativeView page_view() const;

  // The SETTLED page rect in widget top-down DIP; `superview_height` is the
  // content view's height used for the flip (the views root's height — the
  // NSView bounds can be stale mid-resize). Re-applied by the layout.
  void SetFrame(const gfx::Rect& bounds, int superview_height);
  // Bottom corners only: the card's bar owns the top rounding.
  void SetCornerRadius(int radius);
  // The plate under an unpainted page and under the fading snapshot: GPUI's
  // reported value (the presentation report).
  void SetPlateColor(SkColor color);
  // The clicked link's PNG (device px) for the open's first frames, or empty
  // for none. Laid out at the settled page's width, top-aligned, like GPUI's
  // own paint of it while the Peek is still Opening (frame.rs
  // render_peek_overlay), so the hand-over at attach is seamless.
  void SetSnapshot(const std::vector<uint8_t>& png);
  // Whether the page surface is SHOWN. Covered by a plate-coloured layer until
  // the Peek page's first visually-non-empty paint: the WebContents' view is
  // opaque from the attach on (its default background, then the blank initial
  // document), so the plate behind it could never cover it; the cover in front
  // of it does.
  void SetPageVisible(bool visible);
  bool page_visible() const;
  // GPUI's per-tick presentation: the page's PRESENTED rect (widget top-down
  // DIP; empty or equal to the frame = identity — the clip view takes this
  // rect, the settled page scale-to-fills into it, the overflow is clipped)
  // and the snapshot's opacity.
  void SetPresentation(const gfx::Rect& presented, float snapshot_alpha);

  // Receipts (the observable effect, never the claim copied back):
  // the SETTLED page's actual frame (the stage that hosts the page NSView;
  // transforms ignored) in widget top-down DIP, and whether the layer is the
  // frontmost subview of its superview (above the GPUI overlay).
  gfx::Rect FrameInWidget(int superview_height) const;
  bool IsFrontmost() const;
  bool PageViewIsHosted() const;

 private:
  struct Impl;
  std::unique_ptr<Impl> impl_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_LAYER_VIEW_H_
