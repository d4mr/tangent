// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <QuartzCore/CAMetalLayer.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <dlfcn.h>
#include <objc/message.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <string_view>
#include <utility>
#include <vector>

#include "base/apple/bundle_locations.h"
#include "base/check_is_test.h"
#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "tangent/browser/agent/tangent_agent_bridge.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/views/tangent_backdrop_luminance.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent_gpui.h"
#include "ui/base/accelerators/accelerator.h"
#include "ui/base/cursor/cursor.h"
#include "ui/base/cursor/mojom/cursor_type.mojom.h"
#import "ui/base/accelerators/platform_accelerator_cocoa.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/widget/widget.h"


// Based on BlurredView in GPUI (github.com/zed-industries/zed, Apache License
// 2.0), here because Chromium owns this window's AppKit view stack.
// NSVisualEffectView normally adds a material tint, desktop-color chameleon
// layer, and saturation filter around its blur. Strip those layers after every
// AppKit update so Tangent has exactly one colorless gaussian backdrop; GPUI
// alone paints the space tint.
void StripBlurLayerColor(CALayer* layer) {
  if (!layer) {
    return;
  }

  [layer setBackgroundColor:nil];
  if ([[layer className] isEqualToString:@"CAChameleonLayer"]) {
    [layer setHidden:YES];
    return;
  }

  NSArray* filters = [layer filters];
  for (NSUInteger index = 0; index < [filters count]; ++index) {
    if (![[[filters objectAtIndex:index] description]
            containsString:@"Saturat"]) {
      continue;
    }
    NSMutableArray* remaining = [NSMutableArray arrayWithArray:filters];
    [remaining removeObjectAtIndex:index];
    [layer setFilters:remaining];
    break;
  }

  for (CALayer* sublayer in [layer sublayers]) {
    StripBlurLayerColor(sublayer);
  }
}

namespace {

NSString* const kBackdropClampFilterName = @"tangentLuminanceClamp";

// WindowServer honors the matrix only under QuartzCore's own type encoding: a
// value of the same 80 bytes under any other encoding (an anonymous struct,
// say) is stored, reads back intact, and silently does nothing. So the
// encoding is spelled out rather than taken from a local struct's @encode.
constexpr char kCAColorMatrixEncoding[] =
    "{CAColorMatrix=ffffffffffffffffffff}";
static_assert(sizeof(std::array<float, 20>) == 80);

CALayer* FindBackdropLayer(CALayer* layer) {
  if ([[layer className] isEqualToString:@"CABackdropLayer"]) {
    return layer;
  }
  for (CALayer* sublayer in [layer sublayers]) {
    if (CALayer* found = FindBackdropLayer(sublayer)) {
      return found;
    }
  }
  return nil;
}

bool IsBackdropClampFilter(id filter, Class filter_class) {
  return [filter isKindOfClass:filter_class] &&
         [[filter valueForKey:@"name"] isEqual:kBackdropClampFilterName];
}

bool IsGaussian(id filter, Class filter_class) {
  return [filter isKindOfClass:filter_class] &&
         [[[filter valueForKey:@"type"] description]
             isEqualToString:@"gaussianBlur"];
}

// Blurs the desktop as much as a floating card blurs its page. AppKit's own
// radius for this material is about three times that.
void ApplyBackdropBlur(CALayer* backdrop, Class filter_class, float radius) {
  for (id filter in [backdrop filters]) {
    if (!IsGaussian(filter, filter_class) ||
        std::abs([[filter valueForKey:@"inputRadius"] floatValue] - radius) <
            0.01f) {
      continue;
    }
    NSString* path =
        [NSString stringWithFormat:@"filters.%@.inputRadius",
                                   [filter valueForKey:@"name"]];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    [backdrop setValue:@(radius) forKeyPath:path];
    [CATransaction commit];
    return;
  }
}

// Keeps exactly one clamp on the CABackdropLayer, directly after its gaussian
// so it squeezes the blurred output. Idempotent: commits nothing when the right
// matrix is already in place, because this runs on every AppKit layer update.
// Returns true when the backdrop layer exists and holds the requested matrix.
bool ApplyBackdropLuminanceClamp(CALayer* root, float light_weight) {
  CALayer* backdrop = FindBackdropLayer(root);
  if (!backdrop) {
    return false;  // AppKit has not built it yet; the next updateLayer lands here.
  }
  Class filter_class = NSClassFromString(@"CAFilter");
  SEL filter_with_type = NSSelectorFromString(@"filterWithType:");
  if (![filter_class respondsToSelector:filter_with_type]) {
    static bool logged = false;
    LOG_IF(ERROR, !logged) << "CAFilter unavailable: backdrop is unclamped";
    logged = true;
    return true;
  }
  ApplyBackdropBlur(backdrop, filter_class,
                    tangent::BackdropBlurLerp(light_weight));

  const std::array<float, 20> matrix = tangent::BackdropLuminanceMatrix(
      tangent::BackdropLuminanceLerp(light_weight));
  NSValue* matrix_value = [NSValue valueWithBytes:matrix.data()
                                         objCType:kCAColorMatrixEncoding];

  NSArray* current = [backdrop filters];
  NSMutableArray* kept = [NSMutableArray arrayWithCapacity:[current count] + 1];
  for (id filter in current) {
    if (!IsBackdropClampFilter(filter, filter_class)) {
      [kept addObject:filter];
    }
  }
  NSUInteger insert_at = [kept count];
  for (NSUInteger index = 0; index < [kept count]; ++index) {
    id filter = [kept objectAtIndex:index];
    if (IsGaussian(filter, filter_class)) {
      insert_at = index + 1;
    }
  }

  if ([current count] == [kept count] + 1) {
    id placed = [current objectAtIndex:insert_at];
    if (IsBackdropClampFilter(placed, filter_class)) {
      if ([[placed valueForKey:@"inputColorMatrix"] isEqual:matrix_value]) {
        return true;
      }
      // Update the live filter parameter in place so continuous 120Hz swipe
      // travel blends smoothly inside the active CATransaction without tearing
      // down and rebuilding the backdrop filter chain on every frame.
      [CATransaction begin];
      [CATransaction setDisableActions:YES];
      [backdrop setValue:matrix_value
              forKeyPath:@"filters.tangentLuminanceClamp.inputColorMatrix"];
      [CATransaction commit];
      return true;
    }
  }

  id clamp = ((id (*)(Class, SEL, NSString*))objc_msgSend)(
      filter_class, filter_with_type, @"colorMatrix");
  if (!clamp) {
    return true;
  }
  [clamp setValue:kBackdropClampFilterName forKey:@"name"];
  [clamp setValue:matrix_value forKey:@"inputColorMatrix"];
  [kept insertObject:clamp atIndex:insert_at];

  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  [backdrop setFilters:kept];
  [CATransaction commit];
  return true;
}

}  // namespace

@implementation TangentBlurredView

@synthesize backdropLightness = _backdropLightness;

- (instancetype)initWithFrame:(NSRect)frame {
  self = [super initWithFrame:frame];
  if (self) {
    // The material picks the backdrop RECIPE, and only its blur survives
    // updateLayer's strip — so it must be one that carries the full gaussian.
    // GPUI's Selection choice is a within-window highlight material with a
    // near-zero blur radius: behind-window it produced translucency with no
    // frosting, so other windows stayed crisply legible through the frame
    //. UnderWindowBackground is the
    // AppKit material designed for behind-window sampling and carries a real
    // gaussian, whose radius ApplyBackdropBlur sets to the glass's.
    [self setMaterial:NSVisualEffectMaterialUnderWindowBackground];
    [self setState:NSVisualEffectStateActive];
  }
  return self;
}

- (void)setBackdropLightness:(CGFloat)backdropLightness {
  const CGFloat clamped = std::clamp<CGFloat>(backdropLightness, 0.0, 1.0);
  if (std::abs(_backdropLightness - clamped) < 0.0005) {
    return;
  }
  _backdropLightness = clamped;
  // Applied now so continuous swipe/slide luminance travel lands in this
  // commit without waiting for a space commit. Only request a view redraw when
  // AppKit has not constructed its CABackdropLayer yet (avoids 120Hz
  // NSVisualEffectView -updateLayer churn during live swipes).
  if (!ApplyBackdropLuminanceClamp([self layer],
                                   static_cast<float>(_backdropLightness))) {
    [self setNeedsDisplay:YES];
  }
}

- (void)updateLayer {
  [super updateLayer];
  StripBlurLayerColor([self layer]);
  ApplyBackdropLuminanceClamp([self layer], static_cast<float>(_backdropLightness));
}

@end

@implementation TangentOverlayBlurredView

- (instancetype)initWithFrame:(NSRect)frame {
  self = [super initWithFrame:frame];
  if (self) {
    [self setMaterial:NSVisualEffectMaterialHUDWindow];
    [self setBlendingMode:NSVisualEffectBlendingModeWithinWindow];
    [self setState:NSVisualEffectStateActive];
  }
  return self;
}

- (void)updateLayer {
  [super updateLayer];
  StripBlurLayerColor([self layer]);
}

- (NSView*)hitTest:(NSPoint)point {
  (void)point;
  return nil;
}

@end

@implementation TangentOverlayGlassEffectView

- (NSView*)hitTest:(NSPoint)point {
  (void)point;
  return nil;
}

@end

@implementation TangentGpuiUnderlayView

// The SubviewSorter marker. Chromium only asks
// `respondsToSelector:@selector(tangentBelowCompositor)`; the selector NAME is
// the contract, the return value is never read.
- (BOOL)tangentBelowCompositor {
  return YES;
}

// Paint-only: never claims a press. Over the island AppKit walks subviews
// front-to-back and must fall through to the web-content NSViews; over chrome
// BridgedContentView never consults subviews at all (it routes through the
// views tree), so the underlay has no input role anywhere.
- (NSView*)hitTest:(NSPoint)point {
  (void)point;
  return nil;
}

- (BOOL)acceptsFirstResponder {
  return NO;
}

- (BOOL)isOpaque {
  return NO;
}

@end

@implementation TangentGpuiHostView
@synthesize welcomePanel = _welcomePanel;
@synthesize tangentHandle = _tangentHandle;
@synthesize interceptEvents = _interceptEvents;
@synthesize trackingContextMenu = _trackingContextMenu;
@synthesize resizeZoneTopDown = _resizeZoneTopDown;
@synthesize peekClaimOuterTopDown = _peekClaimOuterTopDown;
@synthesize inputClaimsTopDown = _inputClaimsTopDown;
@synthesize columnDividersTopDown = _columnDividersTopDown;
@synthesize rowDividersTopDown = _rowDividersTopDown;
@synthesize dividerDragCursor = _dividerDragCursor;
@synthesize islandFrameSurfaces = _islandFrameSurfaces;
@synthesize islandFrameNext = _islandFrameNext;
@synthesize backdropView = _backdropView;
@synthesize overlayGlassPanel = _overlayGlassPanel;
@synthesize overlayUsesGlassEffect = _overlayUsesGlassEffect;
@synthesize underlayView = _underlayView;
@synthesize tangentEmpty = _tangentEmpty;
@synthesize themeTranslucency = _themeTranslucency;
@synthesize tangentAccessibilityParent = _tangentAccessibilityParent;

// AccessKit's subclass of this view answers children, hit test and focus
// from GPUI's tree; the parent is the one fact it leaves to the view.
- (id)accessibilityParent {
  return self.tangentAccessibilityParent ?: [super accessibilityParent];
}

// `local` is an UNFLIPPED view-local point (the view is not flipped —
// flipping would mirror the hosted Metal layer); the zones are stored
// top-down, so compare against the distance from the view's top.
- (BOOL)tangentHitsResizeZone:(NSPoint)local {
  NSRect zone = self.resizeZoneTopDown;
  if (NSIsEmptyRect(zone)) {
    return NO;
  }
  const CGFloat y_from_top = NSHeight(self.bounds) - local.y;
  return local.x >= NSMinX(zone) && local.x <= NSMaxX(zone) &&
         y_from_top >= NSMinY(zone) && y_from_top <= NSMaxY(zone);
}

- (BOOL)tangentHitsPeekClaim:(NSPoint)local {
  NSRect outer = self.peekClaimOuterTopDown;
  if (NSIsEmptyRect(outer)) {
    return NO;
  }
  const NSPoint top_down =
      NSMakePoint(local.x, NSHeight(self.bounds) - local.y);
  return NSPointInRect(top_down, outer);
}

- (BOOL)tangentHitsInputClaim:(NSPoint)local {
  const NSPoint top_down =
      NSMakePoint(local.x, NSHeight(self.bounds) - local.y);
  for (NSValue* claim in self.inputClaimsTopDown) {
    if (NSPointInRect(top_down, claim.rectValue)) {
      return YES;
    }
  }
  return NO;
}

// Any visible floating overlay glass panel (Theme Picker, Icon Picker, Site
// Menu, etc.) sits visually above the web page even when non-modal
// (`interceptEvents` is NO so outside clicks still pass through). Claim hits
// inside the panel's own rect so overhanging controls never click through to
// Chromium or WebKit web content beneath.
- (BOOL)tangentHitsOverlayGlass:(NSPoint)superviewPoint {
  NSView* panel = self.overlayGlassPanel;
  if (!panel || [panel isHidden]) {
    return NO;
  }
  NSPoint in_panel_super =
      panel.superview ? [panel.superview convertPoint:superviewPoint
                                             fromView:[self superview]]
                      : superviewPoint;
  return NSPointInRect(in_panel_super, panel.frame);
}

// Over the page, AppKit routes clicks and cursor updates around the Views
// tree. Both need the same bounds, including the part of a floating picker
// that extends past the sidebar.
- (BOOL)tangentHitsChromePanel:(NSPoint)local {
  return [self tangentHitsInputClaim:local] ||
         [self tangentHitsOverlayGlass:[self convertPoint:local
                                                  toView:self.superview]];
}

// While GPUI floats a palette or menu over the window (interceptEvents) the
// dividers are under it and show no resize cursor; their cursor rects follow
// the flag.
- (void)setInterceptEvents:(BOOL)interceptEvents {
  if (_interceptEvents == interceptEvents) {
    return;
  }
  _interceptEvents = interceptEvents;
  [self.window invalidateCursorRectsForView:self];
}

// The resize cursor of the DevTools divider under `local` (an UNFLIPPED
// view-local point, as above), or nil, also while a palette or menu is up.
- (NSCursor*)tangentDividerCursorAt:(NSPoint)local {
  if (self.welcomePanel || self.interceptEvents) {
    return nil;
  }
  const NSPoint top_down =
      NSMakePoint(local.x, NSHeight(self.bounds) - local.y);
  for (NSValue* divider in self.columnDividersTopDown) {
    if (NSPointInRect(top_down, divider.rectValue)) {
      return [NSCursor resizeLeftRightCursor];
    }
  }
  for (NSValue* divider in self.rowDividersTopDown) {
    if (NSPointInRect(top_down, divider.rectValue)) {
      return [NSCursor resizeUpDownCursor];
    }
  }
  return nil;
}

// Shows `cursor` unless it already is the app's current cursor (an app-local
// read; never +currentSystemCursor, a WindowServer round trip per event).
- (void)tangentShowCursor:(NSCursor*)cursor {
  if (cursor && [NSCursor currentCursor] != cursor) {
    [cursor set];
  }
}

- (NSRect)tangentUnflippedRect:(NSRect)top_down {
  return NSMakeRect(NSMinX(top_down), NSHeight(self.bounds) - NSMaxY(top_down),
                    NSWidth(top_down), NSHeight(top_down));
}

- (void)tangentEndDividerDrag {
  if (!_dividerDragCursor) {
    return;
  }
  _dividerDragCursor = nil;
  // The drag re-asserted its cursor over whatever it crossed; hand the
  // cursor back to the cursor rects (this view's dividers, the web views'
  // own) as they stand at the release.
  [self.window invalidateCursorRectsForView:self];
}

- (void)viewWillMoveToWindow:(NSWindow*)window {
  [super viewWillMoveToWindow:window];
  _dividerDragCursor = nil;
}

- (NSView*)hitTest:(NSPoint)point {
  if (self.welcomePanel || self.interceptEvents) {
    return [super hitTest:point];
  }
  NSPoint local = [self convertPoint:point fromView:[self superview]];
  // Claim the sidebar-resize handle zone even while otherwise click-through:
  // once the press lands here, AppKit delivers the WHOLE drag (dragged + up)
  // to this view natively, so the gesture works from both sides of the
  // island edge with no dependence on views-tree forwarding.
  if ([self tangentHitsResizeZone:local]) {
    return [super hitTest:point];
  }
  // While a Peek is attached, GPUI owns every island press outside the
  // Peek's page rect (scrim dismiss, Peek bar, margin controls) — same
  // permanent-claim rationale as the resize zone: those presses would
  // otherwise be swallowed by the anchor's web view and the controls could
  // never fire.
  if ([self tangentHitsPeekClaim:local]) {
    return [super hitTest:point];
  }
  if ([self tangentHitsChromePanel:local]) {
    return [super hitTest:point];
  }
  return nil;
}
- (void)resetCursorRects {
  [super resetCursorRects];
  // While any modal overlay intercepts events (Command Palette, Site Menu,
  // History, Extension Popup, About, etc.), neither the sidebar-resize strip
  // nor docked DevTools dividers are reachable under it.
  if (self.welcomePanel || self.interceptEvents) {
    return;
  }
  // The island side of the handle zone never reaches the views tree, so
  // TangentBrowserView::GetCursor cannot answer for it; an AppKit cursor
  // rect shows the resize arrows over the unobstructed portion of the strip,
  // subtracting any visible non-modal floating overlay (Theme Picker, Icon
  // Picker, prompt cards, etc.) so resize arrows never bleed over popovers.
  if (!NSIsEmptyRect(self.resizeZoneTopDown)) {
    const NSRect strip = [self tangentUnflippedRect:self.resizeZoneTopDown];
    std::vector<std::pair<CGFloat, CGFloat>> segments = {
        {NSMinY(strip), NSMaxY(strip)}};
    auto subtract_occluder = [&](NSRect occ) {
      if (NSIsEmptyRect(occ) || NSMaxX(occ) <= NSMinX(strip) ||
          NSMinX(occ) >= NSMaxX(strip)) {
        return;
      }
      const CGFloat o_lo = NSMinY(occ);
      const CGFloat o_hi = NSMaxY(occ);
      std::vector<std::pair<CGFloat, CGFloat>> next;
      next.reserve(segments.size() + 1);
      for (const auto& [lo, hi] : segments) {
        if (o_hi <= lo || o_lo >= hi) {
          next.emplace_back(lo, hi);
        } else {
          if (o_lo > lo) {
            next.emplace_back(lo, o_lo);
          }
          if (o_hi < hi) {
            next.emplace_back(o_hi, hi);
          }
        }
      }
      segments = std::move(next);
    };
    NSView* panel = self.overlayGlassPanel;
    if (panel && ![panel isHidden]) {
      NSRect panel_in_self =
          panel.superview ? [self convertRect:panel.frame
                                     fromView:panel.superview]
                          : panel.frame;
      subtract_occluder(panel_in_self);
    }
    for (NSValue* claim in self.inputClaimsTopDown) {
      subtract_occluder([self tangentUnflippedRect:claim.rectValue]);
    }
    for (const auto& [lo, hi] : segments) {
      if (hi - lo > 0.5) {
        [self addCursorRect:NSMakeRect(NSMinX(strip), lo, NSWidth(strip),
                                       hi - lo)
                     cursor:[NSCursor resizeLeftRightCursor]];
      }
    }
  }
  // The docked DevTools dividers lie wholly inside the island, where the
  // views tree never answers a cursor (see columnDividersTopDown).
  for (NSValue* divider in self.columnDividersTopDown) {
    [self addCursorRect:[self tangentUnflippedRect:divider.rectValue]
                 cursor:[NSCursor resizeLeftRightCursor]];
  }
  for (NSValue* divider in self.rowDividersTopDown) {
    [self addCursorRect:[self tangentUnflippedRect:divider.rectValue]
                 cursor:[NSCursor resizeUpDownCursor]];
  }
}
- (BOOL)acceptsFirstMouse:(NSEvent*)event {
  return YES;
}
- (void)mouseDown:(NSEvent*)event {
  // Window-drag dead zones are NOT claimed here: BridgedContentView's
  // hitTest consults the views layer first and never descends to this view
  // for the chrome region, so an NSView-side claim is unreachable there.
  // The zones live in TangentBrowserView::NonClientHitTest (HTCAPTION),
  // which AppKit turns into a native window drag upstream.
  // A press inside a DevTools divider starts its drag: AppKit now sends every
  // dragged event and the release here, so this view holds the cursor.
  _dividerDragCursor = [self
      tangentDividerCursorAt:[self convertPoint:event.locationInWindow
                                       fromView:nil]];
  tangent::HostViewForwardMouse(self, event, /*kind=*/0, /*button=*/0);
  [self tangentShowCursor:_dividerDragCursor];
}
- (void)mouseUp:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/1, /*button=*/0);
  [self tangentEndDividerDrag];
}
- (void)rightMouseDown:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/0, /*button=*/1);
}
- (void)rightMouseUp:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/1, /*button=*/1);
}
- (void)mouseDragged:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/2, /*button=*/0);
  // Every step: the pages resize under a divider drag, and a web view under
  // the pointer may set its own cursor (a renderer cursor update, a cursor
  // rect crossing) between steps.
  [self tangentShowCursor:_dividerDragCursor];
}
- (void)mouseMoved:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/2, /*button=*/UINT32_MAX);
  // This view's tracking area sees every move in the window. Over a divider,
  // re-assert its cursor after GPUI and the web view the pointer just left
  // (whose exit sets an arrow) have both had their say; the cursor rect
  // alone fires only on entry.
  if (!_dividerDragCursor) {
    NSPoint local = [self convertPoint:event.locationInWindow fromView:nil];
    if (self.window && self.tangentHandle && !self.trackingContextMenu &&
        [self tangentHitsChromePanel:local]) {
      // Native page hosts bypass RootView's cursor query. Consult the
      // same laid-out Secant hit as TangentBrowserView::GetCursor. Only
      // publish inside the claimed card or floating panel.
      auto* widget = views::Widget::GetWidgetForNativeWindow(
          gfx::NativeWindow(self.window));
      if (widget) {
        gfx::Point point(std::floor(local.x),
                         std::floor(NSHeight(self.bounds) - local.y));
        bool link = tangent::PointsAtControlGpuiMac(
            reinterpret_cast<uintptr_t>(self.tangentHandle), point);
        widget->SetCursor(ui::Cursor(link ? ui::mojom::CursorType::kHand
                                          : ui::mojom::CursorType::kPointer));
      }
    } else {
      [self tangentShowCursor:[self tangentDividerCursorAt:local]];
    }
  }
}
- (void)updateTrackingAreas {
  [super updateTrackingAreas];
  // Without a tracking area AppKit never delivers mouseMoved: to this view,
  // so whenever hitTest claims events (palette/menu open, resize zone) hover
  // states and tooltips in the GPUI overlay silently die — clicks worked,
  // moves vanished. InVisibleRect tracks the whole view as it resizes.
  for (NSTrackingArea* area in [self.trackingAreas copy]) {
    [self removeTrackingArea:area];
  }
  NSTrackingArea* tracking = [[NSTrackingArea alloc]
      initWithRect:NSZeroRect
           options:NSTrackingMouseMoved | NSTrackingActiveInKeyWindow |
                   NSTrackingInVisibleRect
             owner:self
          userInfo:nil];
  [self addTrackingArea:tracking];
}
- (void)scrollWheel:(NSEvent*)event {
  // Phase-aware: the intercept path (palette/transient UI open) carries the
  // same scroll-kind encoding as the views-tree OnScrollEvent path,
  // so GPUI sees one gesture grammar regardless of which transport fired.
  tangent::HostViewForwardMouse(self, event,
                                tangent::GpuiScrollKindFromNSEvent(event),
                                /*button=*/UINT32_MAX);
}
@end
