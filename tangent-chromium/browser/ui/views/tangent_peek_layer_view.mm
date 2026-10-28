// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_peek_layer_view.h"

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

#include <algorithm>
#include <cmath>

#include "base/logging.h"
#include "skia/ext/skia_utils_mac.h"

// The layer view itself: layer-backed, unflipped (AppKit's bottom-up
// content view is its superview, so the one flip lives in SetFrame), and it
// answers -tangentAboveOverlay, the selector Chromium's patched SubviewSorter
// sorts ABOVE every other content subview (apply-wiring.py; the GPUI overlay
// is frontmost by the stock "unassociated views sort last" rule, and this
// view sorts above those). Events: AppKit hit-tests this view before the
// overlay because it is in front; inside it the page NSView takes them.
@interface TangentPeekLayerView : NSView
@end

@implementation TangentPeekLayerView

// Selector marker for the SubviewSorter patch; the NAME is the contract.
- (BOOL)tangentAboveOverlay {
  return YES;
}

- (BOOL)isFlipped {
  return NO;
}

@end

namespace tangent {

struct PeekNativeLayer::Impl {
  // Two views (docs/peek.md: the first frame is LINK-shaped, not a scaled copy
  // of the settled card, so the presented page rect does NOT share the settled
  // page's aspect mid-motion):
  //
  //   view   the CLIP, the view the content view sorts above the overlay.
  //          Its frame is the PRESENTED page rect; its layer clips
  //          (masksToBounds, bottom corners at the presented radius) and
  //          paints the plate; the snapshot sublayer lives in it, laid out
  //          at the presented width.
  //   stage  inside it, always AT THE SETTLED PAGE RECT (in content-view
  //          terms: its frame is the settled rect minus the clip's origin),
  //          hosting the page NSView; the scale-to-fill transform on its
  //          layer carries it into the presented rect. So the page's own
  //          geometry (and the WebContents' view bounds) never changes
  //          during the motion — FrameInWidget reads the settled rect back
  //          at every tick, the receipt's whole point — and the fill's
  //          overflow is clipped by `view`.
  TangentPeekLayerView* __strong view = nil;
  NSView* __strong stage = nil;
  NSView* __strong page_view = nil;
  // The link snapshot: an image layer with a black 35% dimming layer over it
  // (GPUI's PEEK_SNAPSHOT_DIM, frame.rs — the plate's start colour is the
  // snapshot's background under the same dim, so the band under the snapshot
  // continues it), both inside one container whose opacity is GPUI's
  // reported alpha. The container sits above the stage (zPosition) so the
  // snapshot fades INTO the page once the page has painted, and into the
  // plate before that.
  CALayer* __strong snapshot = nil;
  CALayer* __strong snapshot_image = nil;
  CALayer* __strong snapshot_dim = nil;
  // The COVER over the page: a plate-coloured layer between the stage and the
  // snapshot, shown until the page has painted. The WebContents' view is opaque
  // from the attach on (its default background, then the blank initial
  // document), so the clip's own plate behind it could never cover it; this
  // layer, in front of it, does. A layer rather than hiding the stage NSView:
  // no view-hierarchy side effects (responder chain, hit testing) and it rides
  // the same transaction as every other per-tick write.
  CALayer* __strong cover = nil;
  // Snapshot height / width, 0 = no snapshot; and the PNG it was decoded
  // from, so a re-push of the same bytes (every layout pass re-pins every
  // fact) never decodes again.
  float snapshot_aspect = 0.0f;
  // The PNG's pixel width; over the window's backing scale it is the link's
  // width on screen in DIP (the snapshot was taken at device pixels of the
  // link's DIP rect), which caps the snapshot's painted width at
  // kSnapshotMaxScale times the link — GPUI's PEEK_SNAPSHOT_MAX_SCALE, the
  // same arithmetic as its `peek_snapshot_width`.
  float snapshot_px_width = 0.0f;
  static constexpr float kSnapshotMaxScale = 3.0f;
  std::vector<uint8_t> snapshot_png;
  // The plate colour last written to the layer (SyncLayer writes it only on
  // change: a CGColor per tick for an unchanged colour is waste).
  SkColor applied_plate = SK_ColorTRANSPARENT;
  gfx::Rect frame;      // settled page rect, widget top-down DIP
  gfx::Rect presented;  // last reported presented rect, same space
  int superview_height = 0;  // the content view's height for the flip
  float snapshot_alpha = 0.0f;
  int radius = 0;
  SkColor plate = SK_ColorBLACK;
  bool page_visible = false;

  void EnsureView() {
    if (view) {
      return;
    }
    view = [[TangentPeekLayerView alloc] initWithFrame:NSZeroRect];
    [view setWantsLayer:YES];
    stage = [[NSView alloc] initWithFrame:NSZeroRect];
    [stage setWantsLayer:YES];
    [stage setAutoresizingMask:NSViewNotSizable];
    [view addSubview:stage];

    cover = [CALayer layer];
    cover.zPosition = 0.5;
    cover.hidden = page_visible;

    snapshot = [CALayer layer];
    snapshot.zPosition = 1.0;
    snapshot.opacity = 0.0f;
    snapshot.hidden = YES;
    snapshot_image = [CALayer layer];
    snapshot_image.contentsGravity = kCAGravityResize;
    snapshot_dim = [CALayer layer];
    snapshot_dim.backgroundColor =
        [[NSColor colorWithSRGBRed:0 green:0 blue:0 alpha:0.35] CGColor];
    [snapshot addSublayer:snapshot_image];
    [snapshot addSublayer:snapshot_dim];
    SyncLayer();
  }

  // The rect the clip view shows: the presented rect while GPUI reports a
  // motion, else the settled frame (identity).
  const gfx::Rect& shown() const {
    return presented.IsEmpty() ? frame : presented;
  }

  // Idempotent: (re)apply every static layer fact to the clip's backing
  // layer and make sure the snapshot container is its sublayer. A
  // layer-backed NSView's layer is AppKit's to create (it exists once the
  // view wants one, and AppKit may hand the view a fresh one when it moves
  // between windows), so nothing is written exactly once at construction;
  // every mutator re-syncs, which is cheap and removes the ordering
  // question entirely.
  void SyncLayer() {
    CALayer* layer = view ? [view layer] : nil;
    if (!layer) {
      return;
    }
    // Clip to the rounded page: the bar above the page owns the top
    // rounding; only the bottom corners round here (unflipped: MinY). The
    // radius travels with the card's width (GPUI lerps it proportionally,
    // frame.rs peek_growth_rect), so the clip's corners match the card's.
    layer.masksToBounds = YES;
    layer.maskedCorners = kCALayerMinXMinYCorner | kCALayerMaxXMinYCorner;
    if (applied_plate != plate || !layer.backgroundColor) {
      layer.backgroundColor = [skia::SkColorToSRGBNSColor(plate) CGColor];
      applied_plate = plate;
    }
    CGFloat shown_radius = radius;
    if (frame.width() > 0 && !presented.IsEmpty()) {
      shown_radius = radius * static_cast<CGFloat>(presented.width()) /
                     frame.width();
    }
    if (layer.cornerRadius != shown_radius) {
      layer.cornerRadius = shown_radius;
    }
    if (cover) {
      if (cover.superlayer != layer) {
        [cover removeFromSuperlayer];
        [layer addSublayer:cover];
      }
      cover.backgroundColor = layer.backgroundColor;
      cover.hidden = page_visible;
    }
    if (snapshot && snapshot.superlayer != layer) {
      [snapshot removeFromSuperlayer];
      [layer addSublayer:snapshot];
    }
  }

  // Every geometric fact in one pass, from `frame`, `presented`,
  // `superview_height`: the clip's frame (the shown rect, flipped into the
  // bottom-up content view), the stage's frame (the settled rect, expressed
  // in the clip's coordinates), the stage's scale-to-fill transform, and
  // the snapshot's layout at the shown width.
  void Relayout() {
    if (!view) {
      return;
    }
    const gfx::Rect& shown_rect = shown();
    [view setFrame:NSMakeRect(shown_rect.x(),
                              superview_height - shown_rect.bottom(),
                              shown_rect.width(), shown_rect.height())];
    // The settled rect relative to the clip, unflipped (bottom-up): its
    // bottom edge sits (shown.bottom - frame.bottom) above the clip's.
    [stage setFrame:NSMakeRect(frame.x() - shown_rect.x(),
                               shown_rect.bottom() - frame.bottom(),
                               frame.width(), frame.height())];
    if (page_view && !NSEqualRects([page_view frame], [stage bounds])) {
      [page_view setFrame:[stage bounds]];
    }
    if (cover) {
      cover.frame = CGRectMake(0, 0, shown_rect.width(), shown_rect.height());
    }
    ApplyTransform();
    LayoutSnapshot();
  }

  // Lay the snapshot top-left in the SHOWN rect at the shown width capped
  // at kSnapshotMaxScale times the link's own width, its height by its own
  // aspect and clipped to the shown rect — exactly GPUI's paint of it while
  // the Peek is Opening (frame.rs render_peek_overlay / peek_snapshot_width),
  // so the frame at which the layer takes over is indistinguishable from
  // the one before.
  void LayoutSnapshot() {
    if (!view || !snapshot) {
      return;
    }
    const gfx::Rect& shown_rect = shown();
    const CGFloat width = shown_rect.width();
    const CGFloat height = shown_rect.height();
    if (snapshot_aspect <= 0.0f || width <= 0 || height <= 0) {
      snapshot.hidden = YES;
      return;
    }
    const CGFloat backing = [[view window] backingScaleFactor] > 0
                                ? [[view window] backingScaleFactor]
                                : 1.0;
    const CGFloat link_w = snapshot_px_width / backing;
    const CGFloat snap_w =
        link_w > 0 ? std::min<CGFloat>(width, link_w * kSnapshotMaxScale)
                   : width;
    const CGFloat snap_h = std::min<CGFloat>(snap_w * snapshot_aspect, height);
    const CGRect rect = CGRectMake(0, height - snap_h, snap_w, snap_h);
    snapshot.frame = CGRectMake(0, 0, width, height);
    snapshot_image.frame = rect;
    snapshot_dim.frame = rect;
    snapshot.opacity = std::clamp(snapshot_alpha, 0.0f, 1.0f);
    snapshot.hidden = snapshot.opacity <= 0.0f;
  }

  // The scale-to-fill presentation of the settled page (the stage, at the
  // settled rect) into `presented`: uniform scale s = max(width ratio,
  // height ratio) about the page's TOP-LEFT, then a translation that lands
  // the page's top-left on the presented rect's top-left (the clip's
  // top-left); the overflow on the other two edges is clipped by the clip
  // view. Expressed on the stage's backing layer, whose anchor AppKit
  // places wherever it likes (bottom-left by default): for an anchor A and
  // top-left TL in layer coordinates, p' = A + s(p - A) + d equals
  // TL + s(p - TL) + d_tl exactly when d = (TL - A)(1 - s) + d_tl.
  void ApplyTransform() {
    if (!stage) {
      return;
    }
    CALayer* layer = [stage layer];
    if (presented.IsEmpty() || frame.IsEmpty() || presented == frame) {
      layer.transform = CATransform3DIdentity;
      return;
    }
    const float sx = static_cast<float>(presented.width()) / frame.width();
    const float sy = static_cast<float>(presented.height()) / frame.height();
    const float s = std::max(sx, sy);
    if (!(s > 0.0f)) {
      layer.transform = CATransform3DIdentity;
      return;
    }
    const CGFloat w = frame.width();
    const CGFloat h = frame.height();
    const CGPoint anchor_unit = layer.anchorPoint;
    const CGFloat ax = anchor_unit.x * w;
    const CGFloat ay = anchor_unit.y * h;
    const CGFloat tlx = 0;
    const CGFloat tly = h;  // unflipped: the top edge is at y = height
    const CGFloat dx_tl = presented.x() - frame.x();
    const CGFloat dy_tl = -(presented.y() - frame.y());  // top-down -> up
    const CGFloat dx = (tlx - ax) * (1 - s) + dx_tl;
    const CGFloat dy = (tly - ay) * (1 - s) + dy_tl;
    layer.transform = CATransform3DConcat(CATransform3DMakeScale(s, s, 1),
                                          CATransform3DMakeTranslation(dx, dy, 0));
  }
};

namespace {

// Per-tick layer writes must not pick up Core Animation's implicit 0.25s
// actions: GPUI owns the clocks, the layer shows this tick's value now.
class ScopedNoImplicitAnimation {
 public:
  ScopedNoImplicitAnimation() {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
  }
  ~ScopedNoImplicitAnimation() { [CATransaction commit]; }
};

}  // namespace

PeekNativeLayer::PeekNativeLayer() : impl_(std::make_unique<Impl>()) {}

PeekNativeLayer::~PeekNativeLayer() {
  ClearPageView();
  Remove();
}

bool PeekNativeLayer::Insert(gfx::NativeView content_view) {
  NSView* superview = content_view.GetNativeNSView();
  if (!superview) {
    return false;
  }
  impl_->EnsureView();
  if ([impl_->view superview] == superview) {
    return true;
  }
  [impl_->view removeFromSuperview];
  [superview addSubview:impl_->view positioned:NSWindowAbove relativeTo:nil];
  impl_->SyncLayer();
  return true;
}

void PeekNativeLayer::Remove() {
  if (impl_->view) {
    [impl_->view removeFromSuperview];
  }
}

bool PeekNativeLayer::is_inserted() const {
  return impl_->view && [impl_->view superview] != nil;
}

void PeekNativeLayer::SetPageView(gfx::NativeView page_view) {
  NSView* page = page_view.GetNativeNSView();
  if (!page) {
    return;
  }
  impl_->EnsureView();
  if (impl_->page_view && impl_->page_view != page) {
    ClearPageView();
  }
  impl_->page_view = page;
  ScopedNoImplicitAnimation no_actions;
  if ([page superview] != impl_->stage) {
    [page removeFromSuperview];
    [impl_->stage addSubview:page];
  }
  [page setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  [page setFrame:[impl_->stage bounds]];
}

void PeekNativeLayer::ClearPageView() {
  if (!impl_->page_view) {
    return;
  }
  if ([impl_->page_view superview] == impl_->stage) {
    [impl_->page_view removeFromSuperview];
  }
  impl_->page_view = nil;
}

gfx::NativeView PeekNativeLayer::page_view() const {
  return gfx::NativeView(impl_->page_view);
}

void PeekNativeLayer::SetFrame(const gfx::Rect& bounds, int superview_height) {
  impl_->EnsureView();
  impl_->frame = bounds;
  impl_->superview_height = superview_height;
  ScopedNoImplicitAnimation no_actions;
  impl_->SyncLayer();
  impl_->Relayout();
}

void PeekNativeLayer::SetCornerRadius(int radius) {
  impl_->radius = std::max(0, radius);
  ScopedNoImplicitAnimation no_actions;
  impl_->SyncLayer();
}

void PeekNativeLayer::SetPlateColor(SkColor color) {
  impl_->plate = SkColorSetA(color, 0xFF);
  ScopedNoImplicitAnimation no_actions;
  impl_->SyncLayer();
}

void PeekNativeLayer::SetSnapshot(const std::vector<uint8_t>& png) {
  impl_->EnsureView();
  if (png == impl_->snapshot_png) {
    return;
  }
  impl_->snapshot_png = png;
  ScopedNoImplicitAnimation no_actions;
  if (png.empty()) {
    impl_->snapshot_aspect = 0.0f;
    impl_->snapshot_px_width = 0.0f;
    impl_->snapshot_image.contents = nil;
    impl_->LayoutSnapshot();
    return;
  }
  NSData* data = [NSData dataWithBytes:png.data() length:png.size()];
  NSBitmapImageRep* rep = [[NSBitmapImageRep alloc] initWithData:data];
  CGImageRef image = rep ? [rep CGImage] : nullptr;
  if (!image || CGImageGetWidth(image) == 0) {
    LOG(ERROR) << "peek layer: link snapshot PNG did not decode ("
               << png.size() << " bytes)";
    impl_->snapshot_aspect = 0.0f;
    impl_->snapshot_image.contents = nil;
    impl_->LayoutSnapshot();
    return;
  }
  impl_->snapshot_image.contents = (__bridge id)image;
  impl_->snapshot_px_width = static_cast<float>(CGImageGetWidth(image));
  impl_->snapshot_aspect = static_cast<float>(CGImageGetHeight(image)) /
                           static_cast<float>(CGImageGetWidth(image));
  impl_->LayoutSnapshot();
}

void PeekNativeLayer::SetPageVisible(bool visible) {
  impl_->page_visible = visible;
  if (impl_->cover && impl_->cover.hidden != visible) {
    ScopedNoImplicitAnimation no_actions;
    impl_->cover.hidden = visible;
  }
}

bool PeekNativeLayer::page_visible() const {
  return impl_->page_visible;
}

void PeekNativeLayer::SetPresentation(const gfx::Rect& presented,
                                      float snapshot_alpha) {
  impl_->presented = presented;
  impl_->snapshot_alpha = snapshot_alpha;
  if (!impl_->view) {
    return;
  }
  ScopedNoImplicitAnimation no_actions;
  impl_->SyncLayer();
  impl_->Relayout();
  if (VLOG_IS_ON(2)) {
    const NSRect clip = [impl_->view frame];
    VLOG(2) << "tangent-diag: peek layer applied presented "
            << presented.ToString() << " clip "
            << static_cast<int>(NSMinX(clip)) << ","
            << static_cast<int>(NSMinY(clip)) << " "
            << static_cast<int>(NSWidth(clip)) << "x"
            << static_cast<int>(NSHeight(clip)) << " alpha " << snapshot_alpha;
  }
}

gfx::Rect PeekNativeLayer::FrameInWidget(int superview_height) const {
  if (!impl_->view || !impl_->stage) {
    return gfx::Rect();
  }
  // The SETTLED page's rect: the stage's (untransformed) frame in the
  // content view. NSView frame conversion ignores layer transforms, so this
  // reads the page's real geometry whatever the presentation scale is.
  const NSRect ns_frame = [impl_->view convertRect:[impl_->stage frame]
                                            toView:[impl_->view superview]];
  return gfx::Rect(static_cast<int>(std::lround(NSMinX(ns_frame))),
                   static_cast<int>(std::lround(superview_height -
                                                NSMaxY(ns_frame))),
                   static_cast<int>(std::lround(NSWidth(ns_frame))),
                   static_cast<int>(std::lround(NSHeight(ns_frame))));
}

bool PeekNativeLayer::IsFrontmost() const {
  NSView* superview = impl_->view ? [impl_->view superview] : nil;
  return superview && [[superview subviews] lastObject] == impl_->view;
}

bool PeekNativeLayer::PageViewIsHosted() const {
  return impl_->page_view && [impl_->page_view superview] == impl_->stage &&
         [impl_->stage superview] == impl_->view && [impl_->view window] != nil;
}

}  // namespace tangent
