// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The GPUI bridge's window effects: per-window setters that change the host
// NSView, its AppKit siblings or the window's chrome (backdrop, overlay glass,
// traffic lights, resize zone, input claims, the island recede), and the
// per-window FFI setters that sit beside them. Split out of
// tangent_browser_view_mac.mm, which loads the bridge and owns g_host_views.

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"

#import <Cocoa/Cocoa.h>
#import <CoreImage/CoreImage.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>

#include <algorithm>
#include <cmath>
#include <string>
#include <vector>

#include "base/logging.h"
#include "base/strings/stringprintf.h"
#include "tangent_gpui.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"

#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

namespace tangent {

using gpui_bridge_internal::CallWindow;
using gpui_bridge_internal::HostViewFor;
using gpui_bridge_internal::LogContentViewOrder;
using gpui_bridge_internal::PositionTrafficLights;
using gpui_bridge_internal::TangentGpuiApi;
using gpui_bridge_internal::g_api;

namespace {

// One visibility law for the behind-window material: Landing always shows it;
// a non-empty window keeps it only while the space theme has glass. Floating
// overlays have their own within-window panel and never rely on this desktop
// backdrop.
void UpdateBackdropVisibility(TangentGpuiHostView* host_view) {
  if (!host_view) {
    return;
  }
  const bool wanted =
      host_view.tangentEmpty || host_view.themeTranslucency > 0.0;
  [host_view.backdropView setHidden:!wanted];
}

// The island composite runs on CoreImage over IOSurface-backed CoreVideo
// buffers: both come re-exported by QuartzCore, which the browser already
// links (Metal and IOSurface.framework are not linked into it).
//
// One context for every window: GPU-backed, no color management (the
// composite moves pixels, it does not convert them) and nothing cached
// between frames.
CIContext* IslandFrameContext() {
  static CIContext* context = [CIContext contextWithOptions:@{
    kCIContextWorkingColorSpace : [NSNull null],
    kCIContextOutputColorSpace : [NSNull null],
    kCIContextUseSoftwareRenderer : @NO,
    kCIContextCacheIntermediates : @NO,
  }];
  return context;
}

// The pool's next buffer at `width` x `height` (BGRA, IOSurface-backed),
// rebuilt on a size change. Three: GPUI displays the newest, its predecessor
// may still be read by GPU work already submitted (TangentContentFrameCapturer
// keeps two of viz's for the same reason), and the third is drawn into.
CVPixelBufferRef NextIslandFrameBuffer(TangentGpuiHostView* host_view,
                                       size_t width,
                                       size_t height) {
  constexpr NSUInteger kPoolSize = 3;
  NSArray* pool = host_view.islandFrameSurfaces;
  CVPixelBufferRef first =
      pool.count ? (__bridge CVPixelBufferRef)pool.firstObject : nullptr;
  if (pool.count != kPoolSize || CVPixelBufferGetWidth(first) != width ||
      CVPixelBufferGetHeight(first) != height) {
    NSDictionary* attributes = @{
      (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
      (id)kCVPixelBufferMetalCompatibilityKey : @YES,
    };
    NSMutableArray* fresh = [NSMutableArray arrayWithCapacity:kPoolSize];
    for (NSUInteger i = 0; i < kPoolSize; ++i) {
      CVPixelBufferRef buffer = nullptr;
      if (CVPixelBufferCreate(kCFAllocatorDefault, width, height,
                              kCVPixelFormatType_32BGRA,
                              (__bridge CFDictionaryRef)attributes,
                              &buffer) != kCVReturnSuccess ||
          !CVPixelBufferGetIOSurface(buffer)) {
        if (buffer) {
          CVPixelBufferRelease(buffer);
        }
        return nullptr;
      }
      [fresh addObject:(__bridge_transfer id)buffer];
    }
    host_view.islandFrameSurfaces = fresh;
    host_view.islandFrameNext = 0;
    pool = fresh;
  }
  const NSUInteger index = host_view.islandFrameNext % kPoolSize;
  host_view.islandFrameNext = index + 1;
  return (__bridge CVPixelBufferRef)pool[index];
}

}  // namespace

void WindowSetRemoteActiveGpuiMac(uintptr_t handle,
                                  const std::string& profile_key,
                                  const std::string& tab_uuid,
                                  const std::string& title,
                                  const std::vector<uint8_t>& favicon_png) {
  CallWindow(handle, &TangentGpuiApi::window_set_remote_active,
             profile_key.c_str(), tab_uuid.c_str(), title.c_str(),
             favicon_png.empty() ? nullptr : favicon_png.data(),
             favicon_png.size());
}

void WindowClearGhostGpuiMac(uintptr_t handle) {
  CallWindow(handle, &TangentGpuiApi::window_clear_ghost);
}

void WindowSetEmptyGpuiMac(uintptr_t handle, bool empty) {
  if (handle) {
    g_api.window_set_empty(reinterpret_cast<void*>(handle), empty);
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  host_view.tangentEmpty = empty;
  UpdateBackdropVisibility(host_view);
}

void WindowSetThemeBackdropGpuiMac(uintptr_t handle,
                                   double translucency,
                                   bool is_light) {
  if (!handle) {
    return;
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  const CGFloat clamped = std::clamp(translucency, 0.0, 1.0);
  host_view.themeTranslucency = clamped;
  // Set even at zero glass: Landing shows the backdrop regardless.
  host_view.backdropView.lightBackdrop = is_light;
  UpdateBackdropVisibility(host_view);
}

void WindowSetOverlayGlassGpuiMac(uintptr_t handle,
                                  bool visible,
                                  const gfx::RectF& rect_top_down,
                                  double corner_radius) {
  if (!handle) {
    return;
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  NSView* panel = host_view.overlayGlassPanel;
  if (!panel) {
    return;
  }
  const bool valid_geometry =
      std::isfinite(rect_top_down.x()) && std::isfinite(rect_top_down.y()) &&
      std::isfinite(rect_top_down.width()) &&
      std::isfinite(rect_top_down.height()) && std::isfinite(corner_radius) &&
      rect_top_down.width() > 0.0f && rect_top_down.height() > 0.0f;
  if (!visible || !valid_geometry) {
    [panel setHidden:YES];
    return;
  }

  const NSRect host_bounds = [host_view bounds];
  const CGFloat x = NSMinX(host_bounds) + rect_top_down.x();
  const CGFloat y =
      NSMaxY(host_bounds) - rect_top_down.y() - rect_top_down.height();
  const NSRect frame =
      NSMakeRect(x, y, rect_top_down.width(), rect_top_down.height());
  const CGFloat radius = std::max(0.0, corner_radius);
  [panel setFrame:frame];
  [[panel layer] setCornerRadius:radius];
  [[panel layer] setMasksToBounds:YES];
  if (@available(macOS 26.0, *)) {
    if (host_view.overlayUsesGlassEffect) {
      [(NSGlassEffectView*)panel setCornerRadius:radius];
    }
  }
  [panel setHidden:NO];

  // Chromium's renderer is hosted through a remote CAContext/CALayerHost.
  // AppKit may decline to sample that remote layer; this diagnostic
  // distinguishes a platform sampling failure from bad geometry.
  VLOG(1) << "Overlay glass show path="
          << (host_view.overlayUsesGlassEffect ? "glassEffect"
                                               : "withinWindow fallback")
          << " rect_top_down=(" << rect_top_down.x() << "," << rect_top_down.y()
          << " " << rect_top_down.width() << "x" << rect_top_down.height()
          << ") radius=" << radius;
}

void WindowSetActiveGpuiMac(uintptr_t handle, bool active) {
  CallWindow(handle, &TangentGpuiApi::window_set_active, active);
}

void WindowSetAppearanceGpuiMac(uintptr_t handle, bool dark) {
  CallWindow(handle, &TangentGpuiApi::window_set_appearance, dark);
}

void WindowSetContentFrameGpuiMac(uintptr_t handle,
                                  IOSurfaceRef io_surface,
                                  const gfx::RectF& page_in_window,
                                  const gfx::Rect& content_rect) {
  if (handle) {
    // The IOSurfaceRef is borrowed for the duration of the call; the Rust
    // side retains it for as long as the frame is displayed.
    g_api.window_set_content_frame(
        reinterpret_cast<void*>(handle),
        const_cast<void*>(static_cast<const void*>(io_surface)),
        page_in_window.x(), page_in_window.y(), page_in_window.width(),
        page_in_window.height(), content_rect.x(), content_rect.y(),
        content_rect.width(), content_rect.height());
  }
}

void WindowSetIslandFrameGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiIslandFrameSource>& sources) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view || !host_view.window || sources.empty()) {
    return;
  }
  gfx::RectF island;
  for (const GpuiIslandFrameSource& source : sources) {
    island.Union(source.rect_in_window);
  }
  const CGFloat scale = host_view.window.backingScaleFactor;
  const long width = std::lround(std::ceil(island.width() * scale));
  const long height = std::lround(std::ceil(island.height() * scale));
  if (island.IsEmpty() || width <= 0 || height <= 0) {
    return;
  }
  CVPixelBufferRef target = NextIslandFrameBuffer(host_view, width, height);
  if (!target) {
    LOG(ERROR) << "tangent-diag: island frame buffer unavailable";
    return;
  }
  // CoreImage space is bottom-up; the rects are top-down. Start from clear
  // over the whole buffer, so the gaps between cards (dividers, the split
  // gap) blur nothing, as the glass did outside a single page.
  const CGRect target_extent = CGRectMake(0, 0, width, height);
  CIImage* composite = [[CIImage imageWithColor:[CIColor clearColor]]
      imageByCroppingToRect:target_extent];
  // Back to front, each buffer's content rect at 1:1 where its view sits.
  for (const GpuiIslandFrameSource& source : sources) {
    if (!source.io_surface) {
      continue;
    }
    CIImage* image = [CIImage imageWithIOSurface:source.io_surface];
    const CGFloat source_height = image.extent.size.height;
    const gfx::Rect& content = source.content_rect;
    const CGRect crop =
        CGRectMake(content.x(), source_height - content.bottom(),
                   content.width(), content.height());
    const CGFloat dst_x = std::round(
        (source.rect_in_window.x() - island.x()) * scale);
    const CGFloat dst_top = std::round(
        (source.rect_in_window.y() - island.y()) * scale);
    const CGFloat dst_y = height - dst_top - content.height();
    CIImage* placed = [[image imageByCroppingToRect:crop]
        imageByApplyingTransform:CGAffineTransformMakeTranslation(
                                     dst_x - crop.origin.x,
                                     dst_y - crop.origin.y)];
    composite = [placed imageByCompositingOverImage:composite];
  }
  composite = [composite imageByCroppingToRect:target_extent];
  CIRenderDestination* destination =
      [[CIRenderDestination alloc] initWithPixelBuffer:target];
  destination.colorSpace = nil;
  NSError* error = nil;
  CIRenderTask* task = [IslandFrameContext() startTaskToRender:composite
                                                 toDestination:destination
                                                         error:&error];
  // GPUI samples the buffer on its own queue, which nothing orders after
  // CoreImage's: the frame is handed over only once drawn. A few small
  // copies; the sources stay retained by their capturers until then.
  if (!task || ![task waitUntilCompletedAndReturnError:&error]) {
    LOG(ERROR) << "tangent-diag: island frame composite failed: "
               << (error ? error.localizedDescription.UTF8String : "no task");
    return;
  }
  WindowSetContentFrameGpuiMac(handle, CVPixelBufferGetIOSurface(target),
                               island, gfx::Rect(0, 0, width, height));
}

void SetTrafficLightsHiddenGpuiMac(uintptr_t handle, bool hidden) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSWindow* window = host_view.window;
  if (!window) {
    return;
  }
  [[window standardWindowButton:NSWindowCloseButton] setHidden:hidden];
  [[window standardWindowButton:NSWindowMiniaturizeButton] setHidden:hidden];
  [[window standardWindowButton:NSWindowZoomButton] setHidden:hidden];
  if (!hidden) {
    // Re-pin on reveal: AppKit may have re-derived the frames while hidden
    // (fullscreen round-trips land here).
    PositionTrafficLights(window);
  }
}

void SetSidebarResizeZoneGpuiMac(uintptr_t handle,
                                 const gfx::Rect& zone_top_down) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  host_view.resizeZoneTopDown =
      NSMakeRect(zone_top_down.x(), zone_top_down.y(), zone_top_down.width(),
                 zone_top_down.height());
  // Re-evaluate cursor rects so the resize arrows track the new edge.
  [host_view.window invalidateCursorRectsForView:host_view];
}

void SetDevToolsDividersGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiDevToolsDivider>& dividers) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  NSMutableArray<NSValue*>* columns = [NSMutableArray array];
  NSMutableArray<NSValue*>* rows = [NSMutableArray array];
  for (const GpuiDevToolsDivider& divider : dividers) {
    if (divider.rect.IsEmpty()) {
      continue;
    }
    [divider.column ? columns : rows
        addObject:[NSValue valueWithRect:NSMakeRect(divider.rect.x(),
                                                    divider.rect.y(),
                                                    divider.rect.width(),
                                                    divider.rect.height())]];
  }
  host_view.columnDividersTopDown = columns;
  host_view.rowDividersTopDown = rows;
  // Re-evaluate cursor rects so the resize arrows follow the dividers (every
  // step of a divider drag moves them).
  [host_view.window invalidateCursorRectsForView:host_view];
}

std::optional<bool> DevToolsDividerDragGpuiMac(uintptr_t handle) {
  NSCursor* cursor = HostViewFor(handle).dividerDragCursor;
  if (!cursor) {
    return std::nullopt;
  }
  return cursor == [NSCursor resizeLeftRightCursor];
}

void SetPagePanesGpuiMac(uintptr_t handle,
                         bool split,
                         float split_ratio,
                         bool devtools0,
                         bool devtools1,
                         bool split_stacked) {
  CallWindow(handle, &TangentGpuiApi::window_set_page_panes, split,
             split_ratio, devtools0, devtools1, split_stacked);
}

void RestoreDevToolsDockGpuiMac(uintptr_t handle,
                                uint32_t side,
                                float width,
                                float height) {
  CallWindow(handle, &TangentGpuiApi::window_restore_devtools_dock, side,
             width, height);
}

void ChooseDevToolsDockSideGpuiMac(uintptr_t handle, uint32_t side) {
  CallWindow(handle, &TangentGpuiApi::window_choose_devtools_dock_side, side);
}

uint32_t DevToolsDockSideGpuiMac(uintptr_t handle) {
  return handle ? g_api.window_devtools_dock_side(
                      reinterpret_cast<void*>(handle))
                : UINT32_MAX;
}

void SetInputClaimsGpuiMac(uintptr_t handle,
                          const std::vector<gfx::RectF>& claims_top_down) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  NSMutableArray<NSValue*>* claims =
      [NSMutableArray arrayWithCapacity:claims_top_down.size()];
  for (const gfx::RectF& rect : claims_top_down) {
    [claims addObject:[NSValue valueWithRect:NSMakeRect(rect.x(), rect.y(),
                                                        rect.width(),
                                                        rect.height())]];
  }
  host_view.inputClaimsTopDown = claims;
}

void SetPeekInputClaimGpuiMac(uintptr_t handle,
                              const gfx::Rect& outer_top_down) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  const BOOL was_claimed = !NSIsEmptyRect(host_view.peekClaimOuterTopDown);
  host_view.peekClaimOuterTopDown =
      NSMakeRect(outer_top_down.x(), outer_top_down.y(), outer_top_down.width(),
                 outer_top_down.height());
  // The claim's first non-empty push follows the Peek's native attach, i.e.
  // runs after the Peek page layer was inserted (and after any SortSubviews
  // re-sort the attach triggered): the receipt that the underlay stayed below
  // the compositor and the Peek layer landed ABOVE this overlay
  // ("[peek]" last). Edge-only (claim appears / clears) — the same claim is re-pushed
  // per frame while the Peek grows or the sidebar drags, and a receipt never
  // logs at interaction rate.
  const BOOL now_claimed = !NSIsEmptyRect(host_view.peekClaimOuterTopDown);
  if (was_claimed != now_claimed) {
    LogContentViewOrder([host_view superview],
                        now_claimed ? "peek-claim" : "peek-clear");
  }
}

namespace {

// Chromium's views compositor superview (remote_cocoa's
// ViewsCompositorSuperview, private to remote_cocoa — matched by class name,
// as LogContentViewOrder does): the content-view sibling whose CALayer tree
// is everything the views compositor draws.
NSView* CompositorSuperviewFor(TangentGpuiHostView* host_view) {
  for (NSView* subview in [[host_view superview] subviews]) {
    if ([NSStringFromClass([subview class])
            isEqualToString:@"ViewsCompositorSuperview"]) {
      return subview;
    }
  }
  return nil;
}

// The recede as an affine map in the superview's own (unflipped) layer
// coordinates: x' = sx*x + tx, y' = sy*y + ty, where the island content rect
// (widget top-down DIP, made relative to the superview's origin) is inset by
// `inset` on every edge. AppKit places a layer-backed view's anchor wherever
// it likes, so the layer transform is expressed about that anchor:
// p' = A + T(p - A) + d equals S p + t exactly when d = t - A(1 - S).
struct RecedeAffine {
  CGFloat sx = 1, sy = 1, tx = 0, ty = 0;
  bool identity = true;
};

RecedeAffine RecedeAffineFor(NSView* superview,
                             const gfx::Rect& island_top_down,
                             float inset) {
  RecedeAffine out;
  if (!superview || inset <= 0.0f || island_top_down.width() <= 0 ||
      island_top_down.height() <= 0) {
    return out;
  }
  const NSRect frame = [superview frame];
  const CGFloat superview_height = NSHeight([[superview superview] bounds]);
  // Island in the superview's unflipped coordinates.
  const CGFloat ix = island_top_down.x() - NSMinX(frame);
  const CGFloat iw = island_top_down.width();
  const CGFloat ih = island_top_down.height();
  const CGFloat iy =
      (superview_height - island_top_down.bottom()) - NSMinY(frame);
  out.sx = std::max<CGFloat>(0.0, (iw - 2.0 * inset) / iw);
  out.sy = std::max<CGFloat>(0.0, (ih - 2.0 * inset) / ih);
  // Every edge moves in by `inset`: the left edge lands at ix + inset, the
  // bottom edge at iy + inset.
  out.tx = ix * (1.0 - out.sx) + inset;
  out.ty = iy * (1.0 - out.sy) + inset;
  out.identity = false;
  return out;
}

CATransform3D LayerTransformFor(CALayer* layer, const RecedeAffine& affine) {
  if (affine.identity) {
    return CATransform3DIdentity;
  }
  const CGRect bounds = layer.bounds;
  const CGPoint anchor = layer.anchorPoint;
  const CGFloat ax = anchor.x * CGRectGetWidth(bounds);
  const CGFloat ay = anchor.y * CGRectGetHeight(bounds);
  const CGFloat dx = affine.tx - ax * (1.0 - affine.sx);
  const CGFloat dy = affine.ty - ay * (1.0 - affine.sy);
  return CATransform3DConcat(CATransform3DMakeScale(affine.sx, affine.sy, 1),
                             CATransform3DMakeTranslation(dx, dy, 0));
}

}  // namespace

void SetIslandRecedeGpuiMac(uintptr_t handle,
                            const gfx::Rect& island_top_down,
                            float inset) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSView* superview = CompositorSuperviewFor(host_view);
  CALayer* layer = [superview layer];
  if (!layer) {
    return;
  }
  const RecedeAffine affine =
      RecedeAffineFor(superview, island_top_down, inset);
  const NSPoint origin = [superview frame].origin;
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  layer.transform = LayerTransformFor(layer, affine);
  // A WebKit surface is the compositor's sibling, so it takes the same map
  // expressed in their shared parent's coordinates.
  webkit::SetWebKitSurfacesRecede([superview superview], affine.sx, affine.sy,
                                  affine.tx + origin.x * (1.0 - affine.sx),
                                  affine.ty + origin.y * (1.0 - affine.sy),
                                  affine.identity);
  [CATransaction commit];
}

namespace {

struct ClipCard {
  CGRect frame;
  CGFloat radius = 0;
  CACornerMask corners = 0;
};

ClipCard MakeClipCard(NSView* superview,
                      BOOL flipped,
                      const gfx::Rect& rect_top_down,
                      int corner_radius,
                      uint32_t corner_bits) {
  const NSRect frame = [superview frame];
  const CGFloat superview_height = NSHeight([[superview superview] bounds]);
  const CGFloat x = rect_top_down.x() - NSMinX(frame);
  const CGFloat y = flipped
                        ? (rect_top_down.y() - NSMinY(frame))
                        : ((superview_height - rect_top_down.bottom()) -
                           NSMinY(frame));
  CACornerMask corners = 0;
  if (corner_bits & GpuiPaneLayout::kCornerBottomLeft) {
    corners |= flipped ? kCALayerMinXMaxYCorner : kCALayerMinXMinYCorner;
  }
  if (corner_bits & GpuiPaneLayout::kCornerBottomRight) {
    corners |= flipped ? kCALayerMaxXMaxYCorner : kCALayerMaxXMinYCorner;
  }
  const CGFloat radius =
      corners ? static_cast<CGFloat>(std::max(0, corner_radius)) : 0.0;
  return ClipCard{
      .frame = CGRectMake(x, y, rect_top_down.width(), rect_top_down.height()),
      .radius = radius,
      .corners = corners,
  };
}

void ConfigureClipLayer(CALayer* clip, const ClipCard& card) {
  clip.anchorPoint = CGPointMake(0.5, 0.5);
  clip.frame = card.frame;
  clip.cornerRadius = card.radius;
  clip.maskedCorners = card.corners;
  clip.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
}

}  // namespace

void SetIslandClipGpuiMac(uintptr_t handle,
                          const GpuiPageLayout& layout,
                          bool clip_to_whole_island) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSView* superview = CompositorSuperviewFor(host_view);
  CALayer* layer = [superview layer];
  if (!layer) {
    return;
  }
  [CATransaction begin];
  [CATransaction setDisableActions:YES];

  if (layout.island.IsEmpty()) {
    layer.mask = nil;
    [CATransaction commit];
    return;
  }

  const BOOL flipped = [layer isGeometryFlipped];
  std::vector<ClipCard> cards;
  cards.reserve(4);
  if (clip_to_whole_island) {
    cards.push_back(MakeClipCard(
        superview, flipped, layout.island, layout.corner_radius,
        GpuiPaneLayout::kCornerBottomLeft |
            GpuiPaneLayout::kCornerBottomRight));
  } else {
    for (const GpuiPaneLayout& pane : layout.panes) {
      if (!pane.page.IsEmpty()) {
        cards.push_back(MakeClipCard(superview, flipped, pane.page,
                                     layout.corner_radius, pane.page_corners));
      }
      if (!pane.devtools.IsEmpty()) {
        cards.push_back(MakeClipCard(superview, flipped, pane.devtools,
                                     layout.corner_radius,
                                     pane.devtools_corners));
      }
    }
    if (cards.empty()) {
      cards.push_back(MakeClipCard(
          superview, flipped, layout.island, layout.corner_radius,
          GpuiPaneLayout::kCornerBottomLeft |
              GpuiPaneLayout::kCornerBottomRight));
    }
  }

  // Fullscreen single unrounded card covering the entire layer needs no mask.
  if (cards.size() == 1 && cards[0].radius == 0.0 &&
      CGRectEqualToRect(cards[0].frame, layer.bounds)) {
    layer.mask = nil;
    [CATransaction commit];
    return;
  }

  if (cards.size() == 1) {
    CALayer* mask = layer.mask;
    if (!mask || mask.sublayers.count > 0) {
      mask = [CALayer layer];
      layer.mask = mask;
    }
    ConfigureClipLayer(mask, cards[0]);
  } else {
    CALayer* container = layer.mask;
    if (!container || container.backgroundColor != nil) {
      container = [CALayer layer];
      container.backgroundColor = nil;
      layer.mask = container;
    }
    container.anchorPoint = CGPointZero;
    container.position = CGPointZero;
    container.bounds = layer.bounds;

    NSMutableArray<CALayer*>* sublayers =
        [NSMutableArray arrayWithCapacity:cards.size()];
    NSArray<CALayer*>* existing = container.sublayers;
    for (size_t i = 0; i < cards.size(); ++i) {
      CALayer* child =
          i < existing.count ? existing[i] : [CALayer layer];
      ConfigureClipLayer(child, cards[i]);
      [sublayers addObject:child];
    }
    container.sublayers = sublayers;
  }

  [CATransaction commit];
}

void FlushCoreAnimationGpuiMac() {
  [CATransaction flush];
}

bool VerifyIslandRecedeGpuiMac(uintptr_t handle,
                               const gfx::Rect& island_top_down,
                               float inset,
                               std::string* mismatch) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSView* superview = CompositorSuperviewFor(host_view);
  CALayer* layer = [superview layer];
  if (!layer) {
    if (mismatch) {
      *mismatch = "no compositor superview layer";
    }
    return false;
  }
  const RecedeAffine affine =
      RecedeAffineFor(superview, island_top_down, inset);
  const CATransform3D expected = LayerTransformFor(layer, affine);
  const CATransform3D actual = layer.transform;
  constexpr CGFloat kTolerance = 0.01;
  const bool ok = std::abs(actual.m11 - expected.m11) <= kTolerance &&
                  std::abs(actual.m22 - expected.m22) <= kTolerance &&
                  std::abs(actual.m41 - expected.m41) <= kTolerance &&
                  std::abs(actual.m42 - expected.m42) <= kTolerance &&
                  std::abs(actual.m12) <= kTolerance &&
                  std::abs(actual.m21) <= kTolerance;
  if (!ok && mismatch) {
    *mismatch = base::StringPrintf(
        "compositor superview transform actual=[%.4f %.4f %.2f %.2f] "
        "expected=[%.4f %.4f %.2f %.2f]",
        actual.m11, actual.m22, actual.m41, actual.m42, expected.m11,
        expected.m22, expected.m41, expected.m42);
  }
  const NSPoint origin = [superview frame].origin;
  return webkit::VerifyWebKitSurfacesRecede(
             [superview superview], affine.sx, affine.sy,
             affine.tx + origin.x * (1.0 - affine.sx),
             affine.ty + origin.y * (1.0 - affine.sy), affine.identity,
             ok ? mismatch : nullptr) &&
         ok;
}

void SetGpuiMouseInterceptMac(uintptr_t handle, bool intercept) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  host_view.interceptEvents = intercept;
}

}  // namespace tangent
