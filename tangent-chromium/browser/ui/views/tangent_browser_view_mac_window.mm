// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The GPUI bridge's window effects: per-window setters that change the host
// NSView, its AppKit siblings or the window's chrome (backdrop, overlay glass,
// traffic lights, resize zone, input claims, the island recede), and the
// per-window FFI setters that sit beside them. Split out of
// tangent_browser_view_mac.mm, which loads the bridge and owns g_host_views.

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"

#import <Cocoa/Cocoa.h>
#import <CoreImage/CoreImage.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>

#include <algorithm>
#include <cmath>
#include <string>
#include <vector>

#include "base/apple/foundation_util.h"
#include "base/files/file_path.h"
#include "base/logging.h"
#include "base/strings/stringprintf.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "tangent_gpui.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

// Native clip container for the extension side panel (`chrome.sidePanel`).
// Sorts in `contentView` above Chromium's `ViewsCompositorSuperview` and
// directly below `TangentGpuiHostView` (the Secant overlay), so it slides in
// and out via Core Animation at 120fps independently of `DisplayCALayerTree`
// while keeping Command Bar, menus, popups, and Peek above it.
@interface TangentExtensionSidePanelLayerView : NSView
@property(nonatomic, strong) NSView* pageView;
@end

@implementation TangentExtensionSidePanelLayerView

@synthesize pageView = _pageView;

- (BOOL)isFlipped {
  return NO;
}

@end

// Resets AppKit's auto-revealing full-screen titlebar the instant it changes
// alpha, so the system strip never flashes over Tangent's own chrome.
@interface TangentFullscreenTitlebarHider : NSObject
@property(nonatomic, assign) BOOL adjusting;
@end

@implementation TangentFullscreenTitlebarHider

- (void)observeValueForKeyPath:(NSString*)keyPath
                      ofObject:(id)object
                        change:(NSDictionary*)change
                       context:(void*)context {
  (void)keyPath;
  (void)change;
  (void)context;
  if (self.adjusting || ![object isKindOfClass:[NSWindow class]]) {
    return;
  }
  NSWindow* window = (NSWindow*)object;
  self.adjusting = YES;
  if (window.alphaValue != 0.0) {
    [window setAlphaValue:0.0];
  }
  if (!window.ignoresMouseEvents) {
    [window setIgnoresMouseEvents:YES];
  }
  self.adjusting = NO;
}

@end

namespace {

TangentFullscreenTitlebarHider* FullscreenTitlebarHider() {
  static TangentFullscreenTitlebarHider* hider =
      [[TangentFullscreenTitlebarHider alloc] init];
  return hider;
}

constexpr CGFloat kFullscreenTrafficLightsLeft = 16.0;
constexpr CGFloat kFullscreenTrafficLightsGap = 23.0;
constexpr CGFloat kFullscreenTrafficLightsDiameter = 14.0;
constexpr CGFloat kFullscreenTrafficLightsCenterY = 26.0;
constexpr CGFloat kFullscreenTrafficLightsHeight = 40.0;
constexpr CGFloat kFullscreenTrafficLightsWidth = 86.0;

NSRect FullscreenTrafficLightCircle(NSInteger index) {
  const CGFloat left = kFullscreenTrafficLightsLeft +
                       index * kFullscreenTrafficLightsGap;
  const CGFloat top = kFullscreenTrafficLightsCenterY -
                      kFullscreenTrafficLightsDiameter / 2.0;
  return NSMakeRect(left, top, kFullscreenTrafficLightsDiameter,
                    kFullscreenTrafficLightsDiameter);
}

NSInteger FullscreenTrafficLightIndex(NSPoint local) {
  for (NSInteger index = 0; index < 3; ++index) {
    const NSRect circle = FullscreenTrafficLightCircle(index);
    if (NSPointInRect(local, NSInsetRect(circle, -2.0, -2.0))) {
      return index;
    }
  }
  return -1;
}

}  // namespace

// The full-screen window controls used in place of AppKit's auto-hiding
// titlebar strip. They live in the GPUI host so they paint above the page at
// the same sidebar inset as the standard window buttons.
@interface TangentFullscreenTrafficLightsView : NSView
@property(nonatomic, weak) NSWindow* targetWindow;
@property(nonatomic, assign) NSInteger hoveredIndex;
@end

@implementation TangentFullscreenTrafficLightsView

- (BOOL)isFlipped {
  return YES;
}

- (BOOL)isOpaque {
  return NO;
}

- (BOOL)acceptsFirstResponder {
  return NO;
}

- (BOOL)acceptsFirstMouse:(NSEvent*)event {
  return YES;
}

- (NSView*)hitTest:(NSPoint)point {
  const NSPoint local = [self convertPoint:point fromView:self.superview];
  return FullscreenTrafficLightIndex(local) >= 0 ? self : nil;
}

- (void)updateTrackingAreas {
  [super updateTrackingAreas];
  for (NSTrackingArea* area in self.trackingAreas) {
    [self removeTrackingArea:area];
  }
  [self addTrackingArea:[[NSTrackingArea alloc]
                           initWithRect:NSZeroRect
                                options:NSTrackingMouseMoved |
                                        NSTrackingMouseEnteredAndExited |
                                        NSTrackingActiveInKeyWindow |
                                        NSTrackingInVisibleRect
                                  owner:self
                               userInfo:nil]];
}

- (void)setHoveredIndex:(NSInteger)index {
  if (_hoveredIndex == index) {
    return;
  }
  _hoveredIndex = index;
  [self setNeedsDisplay:YES];
}

- (void)mouseMoved:(NSEvent*)event {
  const NSPoint local = [self convertPoint:event.locationInWindow fromView:nil];
  [self setHoveredIndex:FullscreenTrafficLightIndex(local)];
}

- (void)mouseExited:(NSEvent*)event {
  (void)event;
  [self setHoveredIndex:-1];
}

- (void)mouseDown:(NSEvent*)event {
  const NSPoint local = [self convertPoint:event.locationInWindow fromView:nil];
  const NSInteger index = FullscreenTrafficLightIndex(local);
  if (index < 0 || !self.targetWindow) {
    return;
  }
  if (index == 0) {
    [self.targetWindow performClose:nil];
  } else if (index == 1) {
    [self.targetWindow miniaturize:nil];
  } else {
    [self.targetWindow toggleFullScreen:nil];
  }
}

- (void)drawRect:(NSRect)dirty {
  (void)dirty;
  NSColor* colors[3] = {
      [NSColor colorWithSRGBRed:1.0 green:0.373 blue:0.341 alpha:1.0],
      [NSColor colorWithSRGBRed:0.996 green:0.737 blue:0.180 alpha:1.0],
      [NSColor colorWithSRGBRed:0.157 green:0.784 blue:0.251 alpha:1.0],
  };
  const BOOL active = self.window.isKeyWindow;
  for (NSInteger index = 0; index < 3; ++index) {
    const NSRect circle = FullscreenTrafficLightCircle(index);
    NSColor* fill = active
        ? colors[index]
        : [NSColor colorWithSRGBRed:0.68 green:0.68 blue:0.69 alpha:1.0];
    [fill setFill];
    [[NSBezierPath bezierPathWithOvalInRect:circle] fill];
    if (self.hoveredIndex == index && active) {
      [[NSColor colorWithWhite:0.0 alpha:0.55] set];
      const CGFloat cx = NSMidX(circle);
      const CGFloat cy = NSMidY(circle);
      if (index == 0) {
        NSBezierPath* glyph = [NSBezierPath bezierPath];
        glyph.lineWidth = 1.3;
        [glyph moveToPoint:NSMakePoint(cx - 2.6, cy - 2.6)];
        [glyph lineToPoint:NSMakePoint(cx + 2.6, cy + 2.6)];
        [glyph moveToPoint:NSMakePoint(cx + 2.6, cy - 2.6)];
        [glyph lineToPoint:NSMakePoint(cx - 2.6, cy + 2.6)];
        [glyph stroke];
      } else if (index == 1) {
        NSBezierPath* glyph = [NSBezierPath bezierPath];
        glyph.lineWidth = 1.3;
        [glyph moveToPoint:NSMakePoint(cx - 3.0, cy)];
        [glyph lineToPoint:NSMakePoint(cx + 3.0, cy)];
        [glyph stroke];
      } else {
        NSBezierPath* glyph = [NSBezierPath bezierPath];
        glyph.lineWidth = 1.3;
        [glyph moveToPoint:NSMakePoint(cx, cy - 3.0)];
        [glyph lineToPoint:NSMakePoint(cx, cy + 3.0)];
        [glyph moveToPoint:NSMakePoint(cx - 3.0, cy)];
        [glyph lineToPoint:NSMakePoint(cx + 3.0, cy)];
        [glyph stroke];
      }
    }
  }
}

@end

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

void WindowSetExtensionSidePanelGpuiMac(uintptr_t handle,
                                        const std::string& extension_id,
                                        const std::string& title,
                                        const std::vector<uint8_t>& icon_png,
                                        float width) {
  CallWindow(handle, &TangentGpuiApi::window_set_extension_side_panel,
             extension_id.empty() ? nullptr : extension_id.c_str(),
             title.c_str(), icon_png.empty() ? nullptr : icon_png.data(),
             icon_png.size(), width);
}

void WindowSetRemoteActiveSnapshotGpuiMac(
    uintptr_t handle,
    const std::string& profile_key,
    const std::string& tab_uuid,
    const std::vector<uint8_t>& snapshot_png) {
  CallWindow(handle, &TangentGpuiApi::window_set_remote_active_snapshot,
             profile_key.c_str(), tab_uuid.c_str(),
             snapshot_png.empty() ? nullptr : snapshot_png.data(),
             snapshot_png.size());
}

std::vector<uint8_t> EncodeIOSurfaceToPngMac(IOSurfaceRef io_surface,
                                             int max_edge) {
  if (!io_surface) {
    return {};
  }
  @autoreleasepool {
    CIImage* image = [CIImage imageWithIOSurface:io_surface];
    if (!image) {
      return {};
    }
    CGRect extent = image.extent;
    if (extent.size.width <= 0 || extent.size.height <= 0) {
      return {};
    }
    const CGFloat longest = std::max(extent.size.width, extent.size.height);
    if (max_edge > 0 && longest > max_edge) {
      const CGFloat scale = static_cast<CGFloat>(max_edge) / longest;
      image = [image
          imageByApplyingTransform:CGAffineTransformMakeScale(scale, scale)];
      extent = image.extent;
    }
    CGImageRef cg_image = [IslandFrameContext() createCGImage:image
                                                     fromRect:extent];
    if (!cg_image) {
      return {};
    }
    NSBitmapImageRep* rep =
        [[NSBitmapImageRep alloc] initWithCGImage:cg_image];
    CGImageRelease(cg_image);
    if (!rep) {
      return {};
    }
    NSData* png = [rep representationUsingType:NSBitmapImageFileTypePNG
                                    properties:@{}];
    if (!png || png.length == 0) {
      return {};
    }
    const base::span<const uint8_t> span = base::apple::NSDataToSpan(png);
    return std::vector<uint8_t>(span.begin(), span.end());
  }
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

void WindowSetThemeBackdropLiveGpuiMac(uintptr_t handle,
                                       double translucency,
                                       double light_weight) {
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
  host_view.backdropView.backdropLightness = std::clamp(light_weight, 0.0, 1.0);
  UpdateBackdropVisibility(host_view);
}

void WindowSetThemeBackdropGpuiMac(uintptr_t handle,
                                   double translucency,
                                   bool is_light) {
  WindowSetThemeBackdropLiveGpuiMac(handle, translucency,
                                    is_light ? 1.0 : 0.0);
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
    const BOOL was_visible = ![panel isHidden];
    [panel setHidden:YES];
    if (was_visible) {
      [host_view.window invalidateCursorRectsForView:host_view];
    }
    return;
  }

  const NSRect host_bounds = [host_view bounds];
  const CGFloat x = NSMinX(host_bounds) + rect_top_down.x();
  const CGFloat y =
      NSMaxY(host_bounds) - rect_top_down.y() - rect_top_down.height();
  const NSRect frame =
      NSMakeRect(x, y, rect_top_down.width(), rect_top_down.height());
  const CGFloat radius = std::max(0.0, corner_radius);
  const BOOL changed = [panel isHidden] || !NSEqualRects([panel frame], frame);
  [panel setFrame:frame];
  [[panel layer] setCornerRadius:radius];
  [[panel layer] setMasksToBounds:YES];
  if (@available(macOS 26.0, *)) {
    if (host_view.overlayUsesGlassEffect) {
      [(NSGlassEffectView*)panel setCornerRadius:radius];
    }
  }
  [panel setHidden:NO];
  if (changed) {
    // Re-evaluate cursor rects so the sidebar-resize strip punches a hole
    // wherever a floating glass panel straddles it.
    [host_view.window invalidateCursorRectsForView:host_view];
  }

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
  if (NSPanel* panel = gpui_bridge_internal::HostViewFor(handle).welcomePanel)
    active = panel.isKeyWindow;
  CallWindow(handle, &TangentGpuiApi::window_set_active, active);
}

bool WindowItselfHasNativeFocusMac(views::Widget* widget) {
  NSWindow* window = widget->GetNativeWindow().GetNativeNSWindow();
  NSResponder* responder = window.firstResponder;
  return window && !window.attachedSheet &&
         (!responder || responder == window || responder == window.contentView);
}

void RestorePageFocusOnActivationMac(views::Widget* widget,
                                     content::WebContents* page) {
  NSWindow* window = widget->GetNativeWindow().GetNativeNSWindow();
  if (!window || window.attachedSheet || !page || page->IsBeingDestroyed()) {
    return;
  }
  NSResponder* responder = window.firstResponder;
  if (WindowItselfHasNativeFocusMac(widget)) {
    // Only the window itself has the keyboard. There is no Views control
    // or native editor to restore, so return it to the attached page.
    FocusPresentedPageMac(widget, page);
    return;
  }
  // AppKit can retain the renderer as first responder across deactivation
  // while Blink loses page focus. WebContents::Focus() alone is a no-op
  // for an existing first responder. Restore Blink without moving DOM focus.
  if (!TangentContentEngine::IsCarrier(page) &&
      responder == page->GetContentNativeView().GetNativeNSView()) {
    if (auto* renderer = page->GetRenderWidgetHostView()) {
      renderer->GetRenderWidgetHost()->Focus();
    }
  }
}

void FocusPresentedPageMac(views::Widget* widget, content::WebContents* page) {
  NSWindow* window = widget->GetNativeWindow().GetNativeNSWindow();
  if (!window || window.attachedSheet || !page || page->IsBeingDestroyed()) {
    return;
  }
  TangentContentEngine::FocusPresentedSurface(page);
  // AppKit makes [window makeFirstResponder:] a no-op when the renderer view
  // is already first responder, even if Blink lost page focus. Restore Blink
  // directly without moving DOM focus.
  if (!TangentContentEngine::IsCarrier(page) &&
      window.firstResponder ==
          page->GetContentNativeView().GetNativeNSView()) {
    if (auto* renderer = page->GetRenderWidgetHostView()) {
      renderer->GetRenderWidgetHost()->Focus();
    }
  }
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

namespace {

NSMutableDictionary<NSValue*, NSNumber*>* g_traffic_light_clips = nil;

NSHashTable<NSWindow*>* FullscreenTitlebarWindows() {
  static NSHashTable<NSWindow*>* windows =
      [NSHashTable weakObjectsHashTable];
  return windows;
}

NSTimer* g_fullscreen_titlebar_timer = nil;

// AppKit's auto-revealing full-screen toolbar window is the system bar we do
// not want: keep it transparent and click-through while the native content
// cluster is ours.
void SuppressFullscreenTitlebar(NSWindow* titlebar_window) {
  if (!titlebar_window) {
    return;
  }
  [titlebar_window setAlphaValue:0.0];
  [titlebar_window setIgnoresMouseEvents:YES];
  NSHashTable<NSWindow*>* windows = FullscreenTitlebarWindows();
  [windows addObject:titlebar_window];
  [titlebar_window addObserver:FullscreenTitlebarHider()
                    forKeyPath:@"alphaValue"
                       options:NSKeyValueObservingOptionNew
                       context:nil];
  if (!g_fullscreen_titlebar_timer) {
    g_fullscreen_titlebar_timer = [NSTimer
        timerWithTimeInterval:0.05
                       repeats:YES
                         block:^(NSTimer* timer) {
                           (void)timer;
                           for (NSWindow* window in
                                [FullscreenTitlebarWindows() allObjects]) {
                             if (window.alphaValue != 0.0) {
                               [window setAlphaValue:0.0];
                             }
                             if (!window.ignoresMouseEvents) {
                               [window setIgnoresMouseEvents:YES];
                             }
                           }
                         }];
    [[NSRunLoop mainRunLoop] addTimer:g_fullscreen_titlebar_timer
                              forMode:NSRunLoopCommonModes];
  }
}

void ReleaseFullscreenTitlebar(NSWindow* titlebar_window) {
  if (!titlebar_window) {
    return;
  }
  NSHashTable<NSWindow*>* windows = FullscreenTitlebarWindows();
  [windows removeObject:titlebar_window];
  [titlebar_window removeObserver:FullscreenTitlebarHider()
                       forKeyPath:@"alphaValue"];
  [titlebar_window setIgnoresMouseEvents:NO];
  if (!windows.count && g_fullscreen_titlebar_timer) {
    [g_fullscreen_titlebar_timer invalidate];
    g_fullscreen_titlebar_timer = nil;
  }
}

void ShowFullscreenTrafficLights(TangentGpuiHostView* host_view,
                                 NSWindow* window) {
  if (!host_view || !window) {
    return;
  }
  TangentFullscreenTrafficLightsView* lights =
      (TangentFullscreenTrafficLightsView*)host_view.fullscreenTrafficLights;
  if (!lights) {
    lights = [[TangentFullscreenTrafficLightsView alloc]
        initWithFrame:NSZeroRect];
    host_view.fullscreenTrafficLights = lights;
    [host_view addSubview:lights];
  }
  lights.targetWindow = window;
  lights.hidden = NO;
  const NSRect host_bounds = host_view.bounds;
  [lights
      setFrame:NSMakeRect(0.0,
                          NSHeight(host_bounds) - kFullscreenTrafficLightsHeight,
                          kFullscreenTrafficLightsWidth,
                          kFullscreenTrafficLightsHeight)];
  [lights setAutoresizingMask:NSViewMaxXMargin | NSViewMinYMargin];
  host_view.trafficLightsRectTopDown =
      NSMakeRect(0.0, 0.0, kFullscreenTrafficLightsWidth,
                 kFullscreenTrafficLightsHeight);
  [lights setNeedsDisplay:YES];
}

void HideFullscreenTrafficLights(TangentGpuiHostView* host_view) {
  if (!host_view) {
    return;
  }
  NSView* lights = host_view.fullscreenTrafficLights;
  if (lights) {
    [lights removeFromSuperview];
    host_view.fullscreenTrafficLights = nil;
  }
  host_view.trafficLightsRectTopDown = NSZeroRect;
}

void ApplyTrafficLightsClip(uintptr_t handle,
                            NSWindow* window,
                            double clip_right_x) {
  if (!window) {
    return;
  }
  NSButton* close_button = [window standardWindowButton:NSWindowCloseButton];
  NSButton* miniaturize_button =
      [window standardWindowButton:NSWindowMiniaturizeButton];
  NSButton* zoom_button = [window standardWindowButton:NSWindowZoomButton];
  if (!close_button || !miniaturize_button || !zoom_button) {
    return;
  }
  NSArray<NSButton*>* buttons =
      @[ close_button, miniaturize_button, zoom_button ];
  TangentGpuiHostView* host_view = HostViewFor(handle);

  const bool fullscreen =
      (window.styleMask & NSWindowStyleMaskFullScreen) != 0;
  if (fullscreen) {
    // Never let AppKit's bar appear; the sidebar owns the controls instead.
    for (NSButton* button in buttons) {
      if (button.layer.mask) {
        button.layer.mask = nil;
      }
      [button setHidden:YES];
    }
    if (clip_right_x > 0.0) {
      ShowFullscreenTrafficLights(host_view, window);
      NSView* container = close_button.superview.superview;
      NSWindow* titlebar_window = container ? container.window : nil;
      if (titlebar_window && titlebar_window != window) {
        SuppressFullscreenTitlebar(titlebar_window);
      }
    } else {
      HideFullscreenTrafficLights(host_view);
    }
    return;
  }

  HideFullscreenTrafficLights(host_view);
  NSView* container = close_button.superview.superview;
  if (container && container.window && container.window != window) {
    ReleaseFullscreenTitlebar(container.window);
  }

  const bool fully_collapsed = clip_right_x <= 8.0;
  if (fully_collapsed) {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (NSButton* button in buttons) {
      if (button.layer.mask) {
        button.layer.mask = nil;
      }
      [button setHidden:YES];
    }
    [CATransaction commit];
    return;
  }

  // Always re-verify alignment before measuring: AppKit can reset the cluster
  // on title updates or layout passes even while visible (no-op when aligned).
  PositionTrafficLights(window);

  const CGFloat edge_x = static_cast<CGFloat>(clip_right_x);
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  for (NSButton* button in buttons) {
    const NSRect bounds = button.bounds;
    const CGFloat button_w = NSWidth(bounds);
    const NSRect in_window = [button convertRect:bounds toView:nil];
    const CGFloat visible_w =
        std::clamp<CGFloat>(edge_x - NSMinX(in_window), 0.0, button_w);
    if (visible_w <= 0.5) {
      if (button.layer.mask) {
        button.layer.mask = nil;
      }
      [button setHidden:YES];
    } else if (visible_w >= button_w - 0.5) {
      if (button.layer.mask) {
        button.layer.mask = nil;
      }
      [button setHidden:NO];
    } else {
      [button setWantsLayer:YES];
      [button setHidden:NO];
      CALayer* layer = button.layer;
      if (layer) {
        CALayer* mask = layer.mask;
        if (!mask) {
          mask = [CALayer layer];
          mask.backgroundColor = CGColorGetConstantColor(kCGColorBlack);
          layer.mask = mask;
        }
        const CGRect layer_bounds = layer.bounds;
        mask.frame =
            CGRectMake(0.0, 0.0, visible_w, CGRectGetHeight(layer_bounds));
      }
    }
  }
  [CATransaction commit];
}

}  // namespace

void SetTrafficLightsClipGpuiMac(uintptr_t handle, double clip_right_x) {
  if (!g_traffic_light_clips) {
    g_traffic_light_clips = [NSMutableDictionary dictionary];
  }
  g_traffic_light_clips[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]] = @(clip_right_x);
  TangentGpuiHostView* host_view = HostViewFor(handle);
  ApplyTrafficLightsClip(handle, host_view.window, clip_right_x);
}

void RefreshTrafficLightsClipGpuiMac(uintptr_t handle) {
  NSNumber* stored = g_traffic_light_clips[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  if (!stored) {
    return;
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  ApplyTrafficLightsClip(handle, host_view.window, stored.doubleValue);
}

void SetTrafficLightsHiddenGpuiMac(uintptr_t handle, bool hidden) {
  SetTrafficLightsClipGpuiMac(handle, hidden ? 0.0 : 10000.0);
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
                         uint32_t pane_count,
                         float split_ratio,
                         uint32_t devtools_mask,
                         bool split_stacked) {
  CallWindow(handle, &TangentGpuiApi::window_set_page_panes, pane_count,
             split_ratio, devtools_mask, split_stacked);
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
  [host_view.window invalidateCursorRectsForView:host_view];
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

void SetIslandClipGpuiMac(uintptr_t handle,
                          const gfx::Rect& island_top_down,
                          int corner_radius,
                          std::optional<int> content_anchor_x) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSView* superview = CompositorSuperviewFor(host_view);
  CALayer* root_layer = [superview layer];
  if (!root_layer) {
    return;
  }
  // DisplayCALayerTree creates one flipped sublayer (`maybe_flipped_layer_`)
  // holding Chromium's `CALayerHost` at (0, 0) in top-down DIP. Shifting its
  // `position` and `bounds.origin` with `masksToBounds = YES` clips the remote
  // page with a hardware scissor rect (zero CALayer.mask offscreen pass) while
  // leaving `root_layer` untouched for `SetIslandRecedeGpuiMac`.
  CALayer* clip_layer = root_layer.sublayers.firstObject;
  if (!clip_layer || !clip_layer.geometryFlipped) {
    return;
  }

  const CGRect root_bounds = root_layer.bounds;
  const CGFloat root_w = CGRectGetWidth(root_bounds);
  const CGFloat root_h = CGRectGetHeight(root_bounds);
  const NSRect frame = [superview frame];
  const CGFloat parent_h = NSHeight([[superview superview] bounds]);
  const CGFloat ix = island_top_down.x() - NSMinX(frame);
  const CGFloat iy = island_top_down.y() - (parent_h - NSMaxY(frame));
  const CGFloat iw = island_top_down.width();
  const CGFloat ih = island_top_down.height();
  const CGFloat bx = content_anchor_x.has_value()
                         ? (*content_anchor_x - NSMinX(frame))
                         : ix;
  const CGFloat radius = static_cast<CGFloat>(std::max(0, corner_radius));

  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  if (island_top_down.IsEmpty() ||
      (!content_anchor_x.has_value() && radius == 0.0 && ix <= 0.0 &&
       iy <= 0.0 && iw >= root_w && ih >= root_h)) {
    clip_layer.anchorPoint = CGPointZero;
    clip_layer.position = CGPointZero;
    clip_layer.bounds = CGRectMake(0.0, 0.0, root_w, root_h);
    clip_layer.masksToBounds = NO;
    clip_layer.cornerRadius = 0.0;
  } else {
    // In `root_layer`'s unflipped coords, `clip_layer`'s bottom-left sits at
    // (ix, root_h - (iy + ih)). Its flipped bounds origin (bx, iy) aligns with
    // the top-left of that frame at (ix, root_h - iy):
    // - When `bx == ix` (settled): every sublayer pixel stays stationary.
    // - When `bx == anchor_x` (live sidebar drag): the frozen page's left edge
    //   at `anchor_x` glides 1:1 with `ix`, cropping short on the right when
    //   narrowing and revealing the URL-bar-colored underlay on the right when
    //   widening — at locked 120fps with zero Blink reflows.
    const CGFloat frame_y = root_h - (iy + ih);
    clip_layer.anchorPoint = CGPointZero;
    clip_layer.position = CGPointMake(ix, frame_y);
    clip_layer.bounds = CGRectMake(bx, iy, iw, ih);
    clip_layer.masksToBounds = YES;
    clip_layer.cornerRadius = radius;
    // In Sidebar URL Bar mode there is no top bar above the island (`y == 8`
    // vs `y == 44` with a top bar), so the page owns all four rounded corners.
    const bool frameless_top = island_top_down.y() <= 12;
    clip_layer.maskedCorners =
        frameless_top
            ? (kCALayerMinXMinYCorner | kCALayerMaxXMinYCorner |
               kCALayerMinXMaxYCorner | kCALayerMaxXMaxYCorner)
            : (kCALayerMinXMaxYCorner | kCALayerMaxXMaxYCorner);
  }
  [CATransaction commit];
}

namespace {

NSString* const kPageCardsLayer = @"tangent-page-cards";

CALayer* PageCardsLayerIn(CALayer* root_layer) {
  for (CALayer* layer in root_layer.sublayers) {
    if ([layer.name isEqualToString:kPageCardsLayer]) {
      return layer;
    }
  }
  return nil;
}

}  // namespace

void SetPageCardsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiPageCard>& cards) {
  NSView* superview = CompositorSuperviewFor(HostViewFor(handle));
  CALayer* root_layer = [superview layer];
  CALayer* clip_layer = root_layer.sublayers.firstObject;
  if (!clip_layer || !clip_layer.geometryFlipped) {
    return;
  }
  CALayer* backing = PageCardsLayerIn(root_layer);
  if (cards.empty() && !clip_layer.mask && !backing) {
    return;
  }
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  if (cards.empty()) {
    clip_layer.mask = nil;
    [backing removeFromSuperlayer];
    [CATransaction commit];
    return;
  }
  const NSRect frame = [superview frame];
  const CGFloat dx = NSMinX(frame);
  const CGFloat dy = NSHeight([[superview superview] bounds]) - NSMaxY(frame);
  // One layer per card, in the flipped coordinates the pages are drawn in.
  const auto place = [&](CALayer* layer, const gfx::Rect& rect,
                         const GpuiPageCard& card, CGColorRef color) {
    layer.anchorPoint = CGPointZero;
    layer.position = CGPointMake(rect.x() - dx, rect.y() - dy);
    layer.bounds = CGRectMake(0, 0, rect.width(), rect.height());
    layer.backgroundColor = color;
    // A corner is round where `rect` ends at the card's own corner.
    CACornerMask round = 0;
    layer.cornerRadius = 0;
    const auto corner = [&](float radius, bool at_corner, CACornerMask bit) {
      if (radius > 0 && at_corner) {
        layer.cornerRadius = radius;
        round |= bit;
      }
    };
    const bool left = rect.x() == card.card.x();
    const bool right = rect.right() == card.card.right();
    const bool top = rect.y() == card.card.y();
    const bool bottom = rect.bottom() == card.card.bottom();
    corner(card.corners.upper_left(), left && top, kCALayerMinXMinYCorner);
    corner(card.corners.upper_right(), right && top, kCALayerMaxXMinYCorner);
    corner(card.corners.lower_left(), left && bottom, kCALayerMinXMaxYCorner);
    corner(card.corners.lower_right(), right && bottom, kCALayerMaxXMaxYCorner);
    layer.maskedCorners = round;
  };
  const auto fit = [&](CALayer* layer) {
    while (layer.sublayers.count > cards.size()) {
      [layer.sublayers.lastObject removeFromSuperlayer];
    }
    while (layer.sublayers.count < cards.size()) {
      [layer addSublayer:[CALayer layer]];
    }
  };

  CALayer* mask = clip_layer.mask;
  if (!mask) {
    mask = [CALayer layer];
    mask.anchorPoint = CGPointZero;
    clip_layer.mask = mask;
  }
  // The clip's own origin moves with the island, so the mask takes it each
  // time: a card's place is then the same in both.
  mask.position = clip_layer.bounds.origin;
  mask.bounds = clip_layer.bounds;
  fit(mask);

  if (!backing) {
    backing = [CALayer layer];
    backing.name = kPageCardsLayer;
    backing.geometryFlipped = YES;
    backing.anchorPoint = CGPointZero;
    // Under the pages, without taking their place as the first sublayer.
    backing.zPosition = -1;
    [root_layer addSublayer:backing];
  }
  backing.position = CGPointZero;
  backing.bounds = CGRectMake(0, 0, CGRectGetWidth(root_layer.bounds),
                              CGRectGetHeight(root_layer.bounds));
  backing.hidden = clip_layer.hidden;
  fit(backing);

  CGColorRef solid = CGColorGetConstantColor(kCGColorBlack);
  for (size_t i = 0; i < cards.size(); ++i) {
    const GpuiPageCard& card = cards[i];
    place(mask.sublayers[i], card.own, card, solid);
    CGColorRef background = nullptr;
    if (card.background) {
      background = CGColorCreateSRGB(SkColorGetR(*card.background) / 255.0,
                                     SkColorGetG(*card.background) / 255.0,
                                     SkColorGetB(*card.background) / 255.0, 1);
    }
    place(backing.sublayers[i], card.card, card, background);
    CGColorRelease(background);
  }
  [CATransaction commit];
}

void SetIslandHiddenGpuiMac(uintptr_t handle, bool hidden) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSView* superview = CompositorSuperviewFor(host_view);
  CALayer* root_layer = [superview layer];
  if (!root_layer) {
    return;
  }
  CALayer* clip_layer = root_layer.sublayers.firstObject;
  if (!clip_layer || !clip_layer.geometryFlipped) {
    return;
  }
  const BOOL target = hidden ? YES : NO;
  PageCardsLayerIn(root_layer).hidden = target;
  if (clip_layer.hidden == target) {
    return;
  }
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  clip_layer.hidden = target;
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

void PickUnpackedExtensionDirGpuiMac(
    uintptr_t handle,
    base::OnceCallback<void(base::FilePath)> callback) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSWindow* window = host_view ? [host_view window] : nil;
  NSOpenPanel* panel = [NSOpenPanel openPanel];
  panel.canChooseFiles = NO;
  panel.canChooseDirectories = YES;
  panel.allowsMultipleSelection = NO;
  panel.prompt = @"Select";
  panel.message = @"Choose the unpacked extension directory containing manifest.json";
  __block base::OnceCallback<void(base::FilePath)> cb = std::move(callback);
  auto finish = ^(NSModalResponse result) {
    if (result == NSModalResponseOK && panel.URL && panel.URL.fileURL) {
      NSString* path = panel.URL.path;
      if (path.length > 0 && cb) {
        std::move(cb).Run(base::FilePath(path.UTF8String));
        return;
      }
    }
    cb.Reset();
  };
  if (window) {
    [panel beginSheetModalForWindow:window completionHandler:finish];
  } else {
    [panel beginWithCompletionHandler:finish];
  }
}

namespace {

NSMutableDictionary<NSValue*, TangentExtensionSidePanelLayerView*>*
SidePanelLayers() {
  static NSMutableDictionary<NSValue*, TangentExtensionSidePanelLayerView*>*
      layers = [[NSMutableDictionary alloc] init];
  return layers;
}

}  // namespace

void PlaceExtensionSidePanelLayerGpuiMac(uintptr_t handle,
                                         views::Widget* widget,
                                         gfx::NativeView page_view,
                                         const gfx::Rect& clip_bounds,
                                         int content_width,
                                         float corner_radius) {
  if (!handle || !widget) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  NSMutableDictionary<NSValue*, TangentExtensionSidePanelLayerView*>* layers =
      SidePanelLayers();
  TangentExtensionSidePanelLayerView* clip_view = layers[key];
  NSView* content = widget->GetNativeView().GetNativeNSView();
  NSView* page = page_view ? page_view.GetNativeNSView() : nil;
  if (!content || !page) {
    if (clip_view) {
      [CATransaction begin];
      [CATransaction setDisableActions:YES];
      clip_view.hidden = YES;
      [CATransaction commit];
    }
    return;
  }

  if (!clip_view) {
    clip_view = [[TangentExtensionSidePanelLayerView alloc]
        initWithFrame:NSZeroRect];
    clip_view.wantsLayer = YES;
    clip_view.autoresizingMask = NSViewNotSizable;
    layers[key] = clip_view;
  }

  TangentGpuiHostView* overlay = HostViewFor(handle);
  const CGFloat root_h =
      widget->GetRootView() ? widget->GetRootView()->height()
                            : NSHeight(content.bounds);

  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  if (overlay && overlay.superview == content) {
    NSUInteger overlay_idx = [content.subviews indexOfObjectIdenticalTo:overlay];
    NSUInteger clip_idx = [content.subviews indexOfObjectIdenticalTo:clip_view];
    if (clip_idx == NSNotFound || clip_idx > overlay_idx) {
      [content addSubview:clip_view
               positioned:NSWindowBelow
               relativeTo:overlay];
    }
  } else if (clip_view.superview != content) {
    [content addSubview:clip_view];
  }

  if (page.superview != clip_view) {
    if (clip_view.pageView && clip_view.pageView != page) {
      [clip_view.pageView removeFromSuperview];
    }
    [page removeFromSuperview];
    [clip_view addSubview:page];
    page.autoresizingMask = NSViewNotSizable;
    clip_view.pageView = page;
  }

  if (clip_bounds.IsEmpty()) {
    clip_view.hidden = YES;
    if (content_width > 0 && root_h > 44.0) {
      const NSRect prewarm = NSMakeRect(0, 0, content_width, root_h - 52.0);
      if (NSWidth(page.frame) <= 0.0 || NSHeight(page.frame) <= 0.0) {
        page.frame = prewarm;
      }
    }
  } else {
    clip_view.hidden = NO;
    const NSRect clip_frame = NSMakeRect(
        clip_bounds.x(), root_h - clip_bounds.bottom(), clip_bounds.width(),
        clip_bounds.height());
    if (!NSEqualRects(clip_view.frame, clip_frame)) {
      clip_view.frame = clip_frame;
    }
    const CGFloat web_w = std::max(content_width, clip_bounds.width());
    const NSRect page_frame = NSMakeRect(0, 0, web_w, clip_bounds.height());
    if (!NSEqualRects(page.frame, page_frame)) {
      page.frame = page_frame;
    }
    if (CALayer* layer = clip_view.layer) {
      layer.masksToBounds = YES;
      layer.cornerRadius = corner_radius;
      layer.maskedCorners = kCALayerMinXMinYCorner | kCALayerMaxXMinYCorner;
    }
  }
  [CATransaction commit];
}

void RemoveExtensionSidePanelLayerGpuiMac(uintptr_t handle) {
  if (!handle) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  NSMutableDictionary<NSValue*, TangentExtensionSidePanelLayerView*>* layers =
      SidePanelLayers();
  TangentExtensionSidePanelLayerView* clip_view = layers[key];
  if (!clip_view) {
    return;
  }
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  if (clip_view.pageView) {
    [clip_view.pageView removeFromSuperview];
    clip_view.pageView = nil;
  }
  [clip_view removeFromSuperview];
  [CATransaction commit];
  [layers removeObjectForKey:key];
}

bool ReadClipboardImageMac(ClipboardImageData* out) {
  if (!out) {
    return false;
  }
  @autoreleasepool {
    NSPasteboard* board = [NSPasteboard generalPasteboard];
    if (!board) {
      return false;
    }

    NSImage* image = nil;
    // Prefer a single copied image file URL from Finder (reads the real file
    // contents rather than Finder's generic file-icon TIFF).
    NSArray<NSURL*>* urls = [board
        readObjectsForClasses:@[ [NSURL class] ]
                      options:@{
                        NSPasteboardURLReadingFileURLsOnlyKey : @YES,
                      }];
    if (urls.count > 1) {
      return false;
    }
    if (urls.count == 1) {
      NSURL* file_url = urls[0];
      if (!file_url.isFileURL) {
        return false;
      }
      NSString* ext = file_url.pathExtension.lowercaseString;
      static NSSet<NSString*>* const kImageExts = [NSSet
          setWithObjects:@"png", @"jpg", @"jpeg", @"webp", @"gif", @"bmp",
                         @"tif", @"tiff", @"heic", @"heif", @"avif", nil];
      if (!ext || ![kImageExts containsObject:ext]) {
        return false;
      }
      image = [[NSImage alloc] initWithContentsOfURL:file_url];
    } else {
      @try {
        if (NSData* png = [board dataForType:NSPasteboardTypePNG]) {
          image = [[NSImage alloc] initWithData:png];
        }
        if (!image) {
          image = [[NSImage alloc] initWithPasteboard:board];
        }
      } @catch (NSException*) {
        image = nil;
      }
    }

    if (!image || image.representations.count == 0) {
      return false;
    }

    CGImageRef cg_image =
        [image CGImageForProposedRect:nullptr context:nil hints:nil];
    if (!cg_image) {
      return false;
    }

    const int orig_w = static_cast<int>(CGImageGetWidth(cg_image));
    const int orig_h = static_cast<int>(CGImageGetHeight(cg_image));
    if (orig_w <= 0 || orig_h <= 0) {
      return false;
    }

    constexpr int kMaxEdge = 1000;
    int target_w = orig_w;
    int target_h = orig_h;
    if (orig_w > kMaxEdge || orig_h > kMaxEdge) {
      const double scale =
          static_cast<double>(kMaxEdge) / std::max(orig_w, orig_h);
      target_w = std::max(1, static_cast<int>(std::lround(orig_w * scale)));
      target_h = std::max(1, static_cast<int>(std::lround(orig_h * scale)));
    }

    std::vector<uint8_t> rgba(
        static_cast<size_t>(target_w) * static_cast<size_t>(target_h) * 4u, 0);
    CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!srgb) {
      return false;
    }
    CGContextRef cg_ctx = CGBitmapContextCreate(
        rgba.data(), static_cast<size_t>(target_w),
        static_cast<size_t>(target_h), 8, static_cast<size_t>(target_w) * 4u,
        srgb,
        static_cast<uint32_t>(kCGImageAlphaPremultipliedLast) |
            static_cast<uint32_t>(kCGBitmapByteOrder32Big));
    CGColorSpaceRelease(srgb);
    if (!cg_ctx) {
      return false;
    }
    CGContextSetInterpolationQuality(cg_ctx, kCGInterpolationHigh);
    CGContextDrawImage(cg_ctx, CGRectMake(0, 0, target_w, target_h), cg_image);

    bool has_transparency = false;
    for (size_t i = 3; i < rgba.size(); i += 4) {
      if (rgba[i] < 255) {
        has_transparency = true;
        break;
      }
    }

    CGImageRef scaled_cg = CGBitmapContextCreateImage(cg_ctx);
    CGContextRelease(cg_ctx);
    if (!scaled_cg) {
      return false;
    }
    NSBitmapImageRep* rep = [[NSBitmapImageRep alloc] initWithCGImage:scaled_cg];
    CGImageRelease(scaled_cg);
    if (!rep) {
      return false;
    }

    NSData* encoded = nil;
    std::string content_type;
    if (!has_transparency) {
      encoded = [rep representationUsingType:NSBitmapImageFileTypeJPEG
                                  properties:@{
                                    NSImageCompressionFactor : @0.85,
                                  }];
      content_type = "image/jpeg";
    }
    if (!encoded) {
      encoded = [rep representationUsingType:NSBitmapImageFileTypePNG
                                  properties:@{}];
      content_type = "image/png";
    }
    if (!encoded || encoded.length == 0) {
      return false;
    }

    const base::span<const uint8_t> span = base::apple::NSDataToSpan(encoded);
    out->bytes.assign(span.begin(), span.end());
    out->content_type = std::move(content_type);
    out->original_size = gfx::Size(orig_w, orig_h);
    out->downscaled_size = gfx::Size(target_w, target_h);
    return true;
  }
}

}  // namespace tangent
