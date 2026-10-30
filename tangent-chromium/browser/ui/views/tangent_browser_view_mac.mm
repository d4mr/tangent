// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <QuartzCore/CAMetalLayer.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <dlfcn.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <string_view>
#include <utility>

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
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent_gpui.h"
#include "ui/base/accelerators/accelerator.h"
#import "ui/base/accelerators/platform_accelerator_cocoa.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/widget/widget.h"

// GPUI's macOS BlurredView, ported here because Chromium owns this window's
// AppKit view stack. NSVisualEffectView normally adds a material tint,
// desktop-color chameleon layer, and saturation filter around its blur. Strip
// those layers after every AppKit update so Tangent has exactly one colorless
// gaussian backdrop; GPUI alone paints the space tint.
static void StripBlurLayerColor(CALayer* layer) {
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

@interface TangentBlurredView : NSVisualEffectView
@end

@implementation TangentBlurredView

- (instancetype)initWithFrame:(NSRect)frame {
  self = [super initWithFrame:frame];
  if (self) {
    // The material picks the backdrop RECIPE, and only its blur survives
    // updateLayer's strip — so it must be one that carries the full gaussian.
    // GPUI's Selection choice is a within-window highlight material with a
    // near-zero blur radius: behind-window it produced translucency with no
    // frosting, so other windows stayed crisply legible through the frame
    //. UnderWindowBackground is the
    // AppKit material designed for behind-window sampling and carries the
    // standard heavy blur.
    [self setMaterial:NSVisualEffectMaterialUnderWindowBackground];
    [self setState:NSVisualEffectStateActive];
  }
  return self;
}

- (void)updateLayer {
  [super updateLayer];
  StripBlurLayerColor([self layer]);
}

@end

// Pre-macOS-26 within-window fallback for floating panels. HUD Window is a
// full gaussian material; Selection is intentionally not used because it is
// a near-zero-blur highlight recipe (see TangentBlurredView above).
@interface TangentOverlayBlurredView : NSVisualEffectView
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

API_AVAILABLE(macos(26.0))
@interface TangentOverlayGlassEffectView : NSGlassEffectView
@end

@implementation TangentOverlayGlassEffectView

- (NSView*)hitTest:(NSPoint)point {
  (void)point;
  return nil;
}

@end

// Hosts the GPUI UNDERLAY's CAMetalLayer: the paint-only second GPUI surface
// of the sandwich, slot 2 of
// [backdrop] < underlay < views compositor (every page) < GPUI overlay.
// Chromium's SubviewSorter (components/remote_cocoa/app_shim/
// native_widget_ns_window_bridge.mm, IsTangentUnderlayView — patched in by
// tangent-chromium/patches/apply-wiring.py) sorts any NSView answering
// -tangentBelowCompositor BELOW ViewsCompositorSuperview and ABOVE the
// background effect views, so the underlay keeps its slot across every
// native-view attach that re-sorts the content view. It paints only what sits
// behind web content (frame fill, island plate and shadow); the overlay
// (TangentGpuiHostView, unaffiliated and therefore frontmost) keeps every
// input claim. Distinct class on purpose: the marker selector must never be
// reachable from the overlay host, or the sorter would sink it too.
@interface TangentGpuiUnderlayView : NSView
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

// Hosts GPUI's CAMetalLayer at the FRONT of the window's content view, above
// Chrome's compositor and the web-content NSView. All chrome pixels are drawn
// by GPUI; the web-content region is a transparent hole.
//
// Normally the view is fully click-through: input reaches GPUI through the
// views tree (TangentBrowserView::OnMouseEvent / OnKeyEvent forward over
// FFI), never through AppKit hit-testing, so events fall through to the
// views below. While the palette overlay is open (`interceptEvents`), the
// web-content NSView underneath would otherwise swallow clicks on the
// overlay, so the view captures mouse events itself and forwards them raw.
@interface TangentGpuiHostView : NSView
@property(nonatomic, assign) void* tangentHandle;
@property(nonatomic, assign) BOOL interceptEvents;
// Sidebar-resize handle zone in TOP-DOWN view coordinates (x, y-from-top,
// w, h), straddling BOTH sides of the content island's left edge. Unlike the
// all-or-nothing `interceptEvents`, this rect is claimed by hitTest
// permanently: presses on the island side would otherwise fall through to
// the web-content NSView and a resize drag could never start there. Empty
// while the sidebar is collapsed. Set via SetSidebarResizeZoneGpuiMac.
@property(nonatomic, assign) NSRect resizeZoneTopDown;
// Peek input claim in TOP-DOWN view coordinates. While a Peek page is
// attached, hitTest claims every press inside `peekClaimOuterTopDown` (the
// content island): the scrim, the Peek bar, and the margin promote/dismiss
// controls are GPUI paint over the island, and without the claim those
// presses fall through to the web-content NSView underneath and every Peek
// control is dead. The Peek PAGE needs no hole: its native layer is in FRONT
// of this view, so AppKit hit-tests it before this one.
// Empty while no Peek is attached. Set via SetPeekInputClaimGpuiMac.
@property(nonatomic, assign) NSRect peekClaimOuterTopDown;
// Input claims GPUI publishes for interactive paint over web content, TOP-DOWN view coordinates.
// GPUI derives them from what it laid out and pushes them only on change
// (HostEvent::InputClaims), so a control GPUI paints over the page can never
// be dead the way the Peek controls once were. Empty array: no claims.
@property(nonatomic, copy) NSArray<NSValue*>* inputClaimsTopDown;
// The docked DevTools dividers GPUI draws between pages and their DevTools
// (TOP-DOWN view coordinates): claimed in hitTest like the resize zone, so
// the press reaches GPUI and the whole drag follows it natively; columns
// show the left/right resize cursor, rows the up/down one. Set via
// SetDevToolsDividersGpuiMac.
@property(nonatomic, copy) NSArray<NSValue*>* dividerColumnsTopDown;
@property(nonatomic, copy) NSArray<NSValue*>* dividerRowsTopDown;
// Colorless blur backdrop for Landing and whole-frame space glass. Lives at
// the BACK of the same content view (below this host view and web content), so
// it only ever shows through GPUI transparency (and Landing's transparent
// content layer) — never over live web content. Weak: the content view owns it.
@property(nonatomic, weak) NSVisualEffectView* backdropView;
// Colorless, click-through backdrop for the frontmost floating GPUI overlay.
// It is a sibling immediately below this Metal host and above web content.
@property(nonatomic, weak) NSView* overlayGlassPanel;
@property(nonatomic, assign) BOOL overlayUsesGlassEffect;
// The paint-only GPUI underlay host (sandwich slot 2: above the backdrop,
// below the views compositor). Weak: the content view owns it; this view
// only remembers it for symmetric teardown in DestroyGpuiBridgeMac.
@property(nonatomic, weak) TangentGpuiUnderlayView* underlayView;
@property(nonatomic, assign) BOOL tangentEmpty;
@property(nonatomic, assign) CGFloat themeTranslucency;
// The accessible object of the views node standing for this view in
// Chromium's accessibility tree (TangentChromePane's parent). AppKit would
// answer with the superview, Chromium's content view, which the tree never
// passes through; an assistive client walking up from a GPUI control must
// reach the node it walked down from. Weak: the views tree owns it.
@property(nonatomic, weak) id tangentAccessibilityParent;
@end

namespace tangent {
namespace {
void HostViewForwardMouse(TangentGpuiHostView* view,
                          NSEvent* event,
                          uint32_t kind,
                          uint32_t button);
uint32_t GpuiScrollKindFromNSEvent(NSEvent* event);
}  // namespace
}  // namespace tangent

@implementation TangentGpuiHostView
@synthesize tangentHandle = _tangentHandle;
@synthesize interceptEvents = _interceptEvents;
@synthesize resizeZoneTopDown = _resizeZoneTopDown;
@synthesize peekClaimOuterTopDown = _peekClaimOuterTopDown;
@synthesize inputClaimsTopDown = _inputClaimsTopDown;
@synthesize dividerColumnsTopDown = _dividerColumnsTopDown;
@synthesize dividerRowsTopDown = _dividerRowsTopDown;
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
  for (NSArray<NSValue*>* claims in
       @[ self.inputClaimsTopDown ?: @[], self.dividerColumnsTopDown ?: @[],
          self.dividerRowsTopDown ?: @[] ]) {
    for (NSValue* claim in claims) {
      if (NSPointInRect(top_down, claim.rectValue)) {
        return YES;
      }
    }
  }
  return NO;
}

- (NSView*)hitTest:(NSPoint)point {
  if (self.interceptEvents) {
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
  if ([self tangentHitsInputClaim:local]) {
    return [super hitTest:point];
  }
  return nil;
}
- (void)resetCursorRects {
  [super resetCursorRects];
  // The island side of the handle zone never reaches the views tree, so
  // TangentBrowserView::GetCursor cannot answer for it; an AppKit cursor
  // rect shows the resize arrows over the full zone instead.
  if (!NSIsEmptyRect(self.resizeZoneTopDown)) {
    NSRect zone = self.resizeZoneTopDown;
    NSRect flipped =
        NSMakeRect(NSMinX(zone), NSHeight(self.bounds) - NSMaxY(zone),
                   NSWidth(zone), NSHeight(zone));
    [self addCursorRect:flipped cursor:[NSCursor resizeLeftRightCursor]];
  }
  // The DevTools dividers are claimed too, so their cursor is answered here
  // the same way.
  const auto add_divider_rects = [self](NSArray<NSValue*>* zones,
                                        NSCursor* cursor) {
    for (NSValue* value in zones) {
      const NSRect zone = value.rectValue;
      [self addCursorRect:NSMakeRect(NSMinX(zone),
                                     NSHeight(self.bounds) - NSMaxY(zone),
                                     NSWidth(zone), NSHeight(zone))
                   cursor:cursor];
    }
  };
  add_divider_rects(self.dividerColumnsTopDown,
                    [NSCursor resizeLeftRightCursor]);
  add_divider_rects(self.dividerRowsTopDown, [NSCursor resizeUpDownCursor]);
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
  tangent::HostViewForwardMouse(self, event, /*kind=*/0, /*button=*/0);
}
- (void)mouseUp:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/1, /*button=*/0);
}
- (void)rightMouseDown:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/0, /*button=*/1);
}
- (void)rightMouseUp:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/1, /*button=*/1);
}
- (void)mouseDragged:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/2, /*button=*/0);
}
- (void)mouseMoved:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/2, /*button=*/UINT32_MAX);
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
  // same 3/5/6/7 scroll-kind encoding as the views-tree OnScrollEvent path,
  // so GPUI sees one gesture grammar regardless of which transport fired.
  tangent::HostViewForwardMouse(self, event,
                                tangent::GpuiScrollKindFromNSEvent(event),
                                /*button=*/UINT32_MAX);
}
@end

// Runtime receipt for the sandwich's NSView order: the content view's subviews
// BACK->FRONT by class name, with the three slots the design depends on marked.
// Logged at init and after every Peek claim update (which follows a Peek
// attach, i.e. after Chromium's SortSubviews has re-sorted the content view —
// exactly the moment an unpatched sorter would raise the underlay above the
// pages). VLOG(1) only; a receipt, never a gate. ViewsCompositorSuperview is
// private to remote_cocoa, so it is matched by class name.
static void LogContentViewOrder(NSView* content_view, const char* tag) {
  if (!VLOG_IS_ON(1) || !content_view) {
    return;
  }
  std::string order;
  for (NSView* subview in [content_view subviews]) {
    if (!order.empty()) {
      order += " < ";
    }
    NSString* class_name = NSStringFromClass([subview class]);
    order += [class_name UTF8String];
    if ([subview isKindOfClass:[TangentGpuiHostView class]]) {
      order += "[overlay]";
    } else if ([subview isKindOfClass:[TangentGpuiUnderlayView class]]) {
      order += "[underlay]";
    } else if ([class_name isEqualToString:@"ViewsCompositorSuperview"]) {
      order += "[compositor]";
    } else if ([subview respondsToSelector:NSSelectorFromString(
                                               @"tangentAboveOverlay")]) {
      order += "[peek]";
    }
    if ([subview isHidden]) {
      order += "(hidden)";
    }
  }
  VLOG(1) << "tangent-diag: content-view order[" << tag
          << "] back->front: " << order;
}

namespace tangent {

namespace {

template <typename T>
struct AbiFingerprintType;

#define TANGENT_ABI_TYPE_TAG(type, tag)    \
  template <>                              \
  struct AbiFingerprintType<type> {        \
    static constexpr uint64_t value = tag; \
  }
TANGENT_ABI_TYPE_TAG(uint8_t[16], 1);
TANGENT_ABI_TYPE_TAG(const char*, 2);
TANGENT_ABI_TYPE_TAG(const uint8_t*, 3);
TANGENT_ABI_TYPE_TAG(size_t, 4);
TANGENT_ABI_TYPE_TAG(bool, 5);
TANGENT_ABI_TYPE_TAG(uint32_t, 6);
TANGENT_ABI_TYPE_TAG(float, 7);
TANGENT_ABI_TYPE_TAG(uint8_t, 8);
TANGENT_ABI_TYPE_TAG(int64_t, 9);
TANGENT_ABI_TYPE_TAG(uint32_t[3], 10);
TANGENT_ABI_TYPE_TAG(uint64_t, 11);
TANGENT_ABI_TYPE_TAG(int32_t, 12);
TANGENT_ABI_TYPE_TAG(const TangentSurfaceItem*, 13);
TANGENT_ABI_TYPE_TAG(uint16_t, 14);
#undef TANGENT_ABI_TYPE_TAG

// The dylib's resolved function-pointer surface: one member per exported
// symbol, each named after its symbol minus the "tangent_gpui_" prefix
// (kApiSymbols in LoadGpuiBridgeDylib relies on this). Every symbol is part of
// one exact-version ABI; the loader rejects the whole bridge if any is absent.
struct TangentGpuiApi {
#define TANGENT_GPUI_API_MEMBER(name) \
  decltype(&tangent_gpui_##name) name = nullptr
  TANGENT_GPUI_API_MEMBER(init);
  TANGENT_GPUI_API_MEMBER(create_window);
  TANGENT_GPUI_API_MEMBER(destroy_window);
  TANGENT_GPUI_API_MEMBER(window_on_frame);
  TANGENT_GPUI_API_MEMBER(window_handle_mouse);
  TANGENT_GPUI_API_MEMBER(window_handle_key);
  TANGENT_GPUI_API_MEMBER(set_spaces);
  TANGENT_GPUI_API_MEMBER(set_profiles);
  TANGENT_GPUI_API_MEMBER(profile_deletion_refused);
  TANGENT_GPUI_API_MEMBER(extension_refused);
  TANGENT_GPUI_API_MEMBER(window_catalog_unavailable);
  TANGENT_GPUI_API_MEMBER(window_set_tabs);
  TANGENT_GPUI_API_MEMBER(window_set_saved_tabs);
  TANGENT_GPUI_API_MEMBER(window_set_peek);
  TANGENT_GPUI_API_MEMBER(window_set_peek_bounds_callback);
  TANGENT_GPUI_API_MEMBER(window_set_peek_presentation_callback);
  TANGENT_GPUI_API_MEMBER(window_set_pane_layout_callback);
  TANGENT_GPUI_API_MEMBER(window_set_page_panes);
  TANGENT_GPUI_API_MEMBER(window_restore_devtools_dock);
  TANGENT_GPUI_API_MEMBER(window_choose_devtools_dock_side);
  TANGENT_GPUI_API_MEMBER(window_attach_underlay);
  TANGENT_GPUI_API_MEMBER(window_set_reading_list);
  TANGENT_GPUI_API_MEMBER(window_set_active_space);
  TANGENT_GPUI_API_MEMBER(window_seal_to_space);
  TANGENT_GPUI_API_MEMBER(window_set_space_selection_request_result);
  TANGENT_GPUI_API_MEMBER(window_set_space_draft_result);
  TANGENT_GPUI_API_MEMBER(window_open_profile_creation);
  TANGENT_GPUI_API_MEMBER(window_set_profile_creation_result);
  TANGENT_GPUI_API_MEMBER(window_set_sidebar_width);
  TANGENT_GPUI_API_MEMBER(window_set_nav_state);
  TANGENT_GPUI_API_MEMBER(window_set_displayed_loading);
  TANGENT_GPUI_API_MEMBER(window_set_zoom);
  TANGENT_GPUI_API_MEMBER(window_set_site_controls);
  TANGENT_GPUI_API_MEMBER(window_set_local_hour);
  TANGENT_GPUI_API_MEMBER(window_set_url_bar_color);
  TANGENT_GPUI_API_MEMBER(window_set_fullscreen);
  TANGENT_GPUI_API_MEMBER(window_set_download);
  TANGENT_GPUI_API_MEMBER(window_resized);
  TANGENT_GPUI_API_MEMBER(window_set_scale);
  TANGENT_GPUI_API_MEMBER(window_set_active);
  TANGENT_GPUI_API_MEMBER(window_set_appearance);
  TANGENT_GPUI_API_MEMBER(version);
  TANGENT_GPUI_API_MEMBER(abi_fingerprint);
  TANGENT_GPUI_API_MEMBER(window_set_active_tab);
  TANGENT_GPUI_API_MEMBER(window_set_page);
  TANGENT_GPUI_API_MEMBER(window_begin_space_rename);
  TANGENT_GPUI_API_MEMBER(window_begin_space_icon_picker);
  TANGENT_GPUI_API_MEMBER(window_begin_saved_folder_icon_picker);
  TANGENT_GPUI_API_MEMBER(window_confirm_saved_folder_delete);
  TANGENT_GPUI_API_MEMBER(window_confirm);
  TANGENT_GPUI_API_MEMBER(withdraw_confirm);
  TANGENT_GPUI_API_MEMBER(window_open_theme_picker);
  TANGENT_GPUI_API_MEMBER(window_begin_tab_rename);
  TANGENT_GPUI_API_MEMBER(window_begin_saved_folder_rename);
  TANGENT_GPUI_API_MEMBER(window_begin_saved_tab_rename);
  TANGENT_GPUI_API_MEMBER(window_open_palette);
  TANGENT_GPUI_API_MEMBER(window_close_palette);
  TANGENT_GPUI_API_MEMBER(command_binding_count);
  TANGENT_GPUI_API_MEMBER(command_binding_at);
  TANGENT_GPUI_API_MEMBER(window_run_command);
  TANGENT_GPUI_API_MEMBER(window_set_extension_popup);
  TANGENT_GPUI_API_MEMBER(window_set_remote_active);
  TANGENT_GPUI_API_MEMBER(window_clear_ghost);
  TANGENT_GPUI_API_MEMBER(window_set_empty);
  TANGENT_GPUI_API_MEMBER(window_set_content_frame);
  TANGENT_GPUI_API_MEMBER(window_set_palette_suggestions);
  TANGENT_GPUI_API_MEMBER(window_set_extension_actions);
  TANGENT_GPUI_API_MEMBER(window_set_media);
  TANGENT_GPUI_API_MEMBER(window_set_history);
  TANGENT_GPUI_API_MEMBER(window_set_downloads);
  TANGENT_GPUI_API_MEMBER(window_set_surfaces);
  TANGENT_GPUI_API_MEMBER(agent_start);
  TANGENT_GPUI_API_MEMBER(agent_set_tabs);
  TANGENT_GPUI_API_MEMBER(agent_attached);
  TANGENT_GPUI_API_MEMBER(agent_message);
  TANGENT_GPUI_API_MEMBER(agent_detached);
  TANGENT_GPUI_API_MEMBER(agent_opened);
  TANGENT_GPUI_API_MEMBER(agent_closed);
  TANGENT_GPUI_API_MEMBER(agent_answer_pairing);
  TANGENT_GPUI_API_MEMBER(agent_pending_prompt);
  TANGENT_GPUI_API_MEMBER(agent_selection);
  TANGENT_GPUI_API_MEMBER(agent_indicators);
  TANGENT_GPUI_API_MEMBER(window_set_chrome_keyboard);
#undef TANGENT_GPUI_API_MEMBER
};

void* g_dylib_handle = nullptr;
TangentGpuiApi g_api;

// Has the bridge loaded? This is NOT the question the old per-symbol null
// checks asked. Those asked "does this dylib carry this symbol", which the
// handshake makes unanswerable-in-the-negative: a bridged dylib matched the
// exact version string AND the exact ABI fingerprint, so it is the build this
// binary was compiled against and every symbol is present.
//
// But a dylib that FAILS that handshake is a real, reachable state -- the
// loader zeroes `g_api`, closes the image, and the browser carries on with the
// stock BrowserView. Every per-WINDOW entry point is already safe, because a
// non-zero window handle can only exist after a successful load. The
// process-global entry points have no handle to stand in for that, so they ask
// here instead. One predicate, one question, asked the same way by all of them.
bool GpuiBridgeReady() {
  return g_dylib_handle != nullptr;
}

// One per-window FFI call; a zero handle (no bridge) makes it a no-op.
template <typename Fn, typename... Args>
void CallWindow(uintptr_t handle, Fn TangentGpuiApi::* fn, Args&&... args) {
  if (handle) {
    (g_api.*fn)(reinterpret_cast<void*>(handle), std::forward<Args>(args)...);
  }
}

// Observers tests install on the bridge's pushes; empty outside tests.
template <typename Sig>
using TestHook = base::NoDestructor<base::RepeatingCallback<Sig>>;
template <typename Sig, typename... Args>
void RunTestHook(const TestHook<Sig>& hook, Args&&... args) {
  if (*hook) {
    hook->Run(std::forward<Args>(args)...);
  }
}
template <typename Sig>
void InstallTestHook(TestHook<Sig>& hook,
                     base::RepeatingCallback<Sig> callback) {
  CHECK_IS_TEST();
  *hook = std::move(callback);
}

TestHook<void(double)> g_backing_scale_callback_for_testing;
TestHook<void(size_t)> g_tabs_push_callback_for_testing;
TestHook<void(const std::vector<GpuiSavedTabInfo>&)>
    g_saved_tabs_push_callback_for_testing;
TestHook<void(size_t)> g_spaces_push_callback_for_testing;
TestHook<void(size_t)> g_profiles_push_callback_for_testing;
TestHook<void(const std::string&, ProfileDeletionRefusal)>
    g_profile_deletion_refused_push_callback_for_testing;
TestHook<void(const ExtensionRefusalFact&)>
    g_extension_refused_push_callback_for_testing;
TestHook<void(uintptr_t)> g_seal_push_callback_for_testing;
TestHook<void(uintptr_t, const std::string&, uint8_t)>
    g_page_push_callback_for_testing;
TestHook<void(uintptr_t, int, bool)> g_run_command_callback_for_testing;
TestHook<void(uintptr_t, int, bool)> g_zoom_push_callback_for_testing;
TestHook<void(uintptr_t, const std::vector<GpuiSurfaceInfo>&)>
    g_surfaces_push_callback_for_testing;
TestHook<void(uintptr_t, const GpuiSiteControls&)>
    g_site_controls_push_callback_for_testing;

// GPUI window handle -> host NSView, for palette-time mouse interception.
NSMutableDictionary<NSValue*, TangentGpuiHostView*>* g_host_views = nil;

TangentGpuiHostView* HostViewFor(uintptr_t handle) {
  return g_host_views[
      [NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
}

uint32_t GpuiModifiersFromNSFlags(NSEventModifierFlags flags) {
  uint32_t modifiers = 0;
  if (flags & NSEventModifierFlagControl) {
    modifiers |= 1;
  }
  if (flags & NSEventModifierFlagOption) {
    modifiers |= 2;
  }
  if (flags & NSEventModifierFlagShift) {
    modifiers |= 4;
  }
  if (flags & NSEventModifierFlagCommand) {
    modifiers |= 8;
  }
  if (flags & NSEventModifierFlagFunction) {
    modifiers |= 16;
  }
  return modifiers;
}

void HostViewForwardMouse(TangentGpuiHostView* view,
                          NSEvent* event,
                          uint32_t kind,
                          uint32_t button) {
  void* handle = [view tangentHandle];
  if (!handle) {
    return;
  }
  NSPoint local = [view convertPoint:[event locationInWindow] fromView:nil];
  // FFI wants view-local logical points with a TOP-LEFT origin; the view is
  // not flipped (flipping would mirror the hosted Metal layer).
  double x = local.x;
  double y = [view bounds].size.height - local.y;
  uint32_t click_count = 0;
  double delta_x = 0;
  double delta_y = 0;
  if (kind == TANGENT_MOUSE_DOWN || kind == TANGENT_MOUSE_UP) {
    click_count = static_cast<uint32_t>([event clickCount]);
  } else if (kind == TANGENT_MOUSE_MOVE && button != UINT32_MAX) {
    click_count = 1;  // drag: tells GPUI which button is held
  } else if (kind == TANGENT_MOUSE_SCROLL || kind == kGpuiScrollKindBegan ||
             kind == kGpuiScrollKindEnded || kind == kGpuiScrollKindMomentum) {
    delta_x = [event scrollingDeltaX];
    delta_y = [event scrollingDeltaY];
  }
  g_api.window_handle_mouse(handle, kind, x, y, button,
                            GpuiModifiersFromNSFlags([event modifierFlags]),
                            click_count, delta_x, delta_y);
}

// FFI scroll kind for a raw AppKit scroll event, from its NSEvent
// phase/momentumPhase — the same 3/5/6/7 encoding
// TangentBrowserView::OnScrollEvent derives from ui::ScrollEvent, so both
// scroll transports produce one gesture grammar. Momentum wins over phase
// (AppKit never combines them): momentum Began/Changed are fling ticks,
// momentum Ended/Cancelled closes the momentum stream (a second ENDED after
// the fingers-lift one — begins/ends carry zero deltas so it is inert for
// phase-blind listeners). Phaseless events are plain mouse-wheel ticks.
uint32_t GpuiScrollKindFromNSEvent(NSEvent* event) {
  const NSEventPhase momentum = [event momentumPhase];
  if (momentum & (NSEventPhaseBegan | NSEventPhaseChanged)) {
    return kGpuiScrollKindMomentum;
  }
  if (momentum & (NSEventPhaseEnded | NSEventPhaseCancelled)) {
    return kGpuiScrollKindEnded;
  }
  const NSEventPhase phase = [event phase];
  if (phase & (NSEventPhaseBegan | NSEventPhaseMayBegin)) {
    return kGpuiScrollKindBegan;
  }
  if (phase & (NSEventPhaseEnded | NSEventPhaseCancelled)) {
    return kGpuiScrollKindEnded;
  }
  // NSEventPhaseChanged updates and phaseless mouse-wheel ticks.
  return kGpuiScrollKindUpdate;
}

bool LoadGpuiBridgeDylib() {
  if (g_dylib_handle) {
    return true;
  }

  std::vector<std::string> search_paths;
#if !defined(OFFICIAL_BUILD)
  // Development override for fast iteration: point --tangent-dylib=PATH at a
  // freshly built libtangent_ui.dylib (scripts/run-tangent.sh passes this). A
  // normal install falls through to the bundle-adjacent copies below. Official
  // builds omit this path entirely so a command-line flag cannot inject an
  // arbitrary dylib into the browser process.
  const std::string dev_dylib =
      base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(
          switches::kTangentDylib);
  if (!dev_dylib.empty()) {
    search_paths.push_back(dev_dylib);
  }
#endif
  // The framework's concrete Versions/<version> directory is the atomic
  // update boundary. Loading from it means an already-running process keeps
  // its old GPUI image mmapped while an updater installs and selects a new
  // version; a loose Contents/Frameworks dylib could instead be replaced
  // underneath the process and fault it with SIGBUS.
  const base::FilePath framework_bundle = base::apple::FrameworkBundlePath();
  if (!framework_bundle.empty()) {
    search_paths.push_back(framework_bundle.Append("Libraries")
                               .Append("libtangent_ui.dylib")
                               .value());
  }

  base::FilePath exe_dir;
  if (base::PathService::Get(base::DIR_EXE, &exe_dir)) {
    // Keep the pre-versioned bundle location and executable-adjacent paths as
    // development fallbacks for existing local builds.
    search_paths.push_back(exe_dir.DirName()
                               .Append("Frameworks")
                               .Append("libtangent_ui.dylib")
                               .value());
    search_paths.push_back(exe_dir.Append("libtangent_ui.dylib").value());
    search_paths.push_back(
        exe_dir.Append("Frameworks/libtangent_ui.dylib").value());
  }

  for (const auto& path : search_paths) {
    g_dylib_handle = dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (g_dylib_handle) {
      VLOG(1) << "Loaded GPUI bridge from: " << path;
      break;
    }
  }
  if (!g_dylib_handle) {
    LOG(ERROR) << "Failed to load libtangent_ui.dylib: " << dlerror();
    return false;
  }

  // One row per required dylib symbol: name and typed store into g_api.
  // Member names match the symbol minus the "tangent_gpui_" prefix, so the
  // macro derives the name from the member token.
  struct ApiSymbol {
    const char* name;
    void (*store)(TangentGpuiApi& api, void* fn);
  };
#define TANGENT_GPUI_SYMBOL(member)                                \
  {                                                                \
    "tangent_gpui_" #member,                                       \
        [](TangentGpuiApi& api, void* fn) {                        \
          api.member = reinterpret_cast<decltype(api.member)>(fn); \
        }                                                          \
  }
  static constexpr ApiSymbol kApiSymbols[] = {
      TANGENT_GPUI_SYMBOL(init),
      TANGENT_GPUI_SYMBOL(create_window),
      TANGENT_GPUI_SYMBOL(destroy_window),
      TANGENT_GPUI_SYMBOL(window_on_frame),
      TANGENT_GPUI_SYMBOL(window_handle_mouse),
      TANGENT_GPUI_SYMBOL(window_handle_key),
      TANGENT_GPUI_SYMBOL(set_spaces),
      TANGENT_GPUI_SYMBOL(set_profiles),
      TANGENT_GPUI_SYMBOL(profile_deletion_refused),
      TANGENT_GPUI_SYMBOL(extension_refused),
      TANGENT_GPUI_SYMBOL(window_catalog_unavailable),
      TANGENT_GPUI_SYMBOL(window_set_tabs),
      TANGENT_GPUI_SYMBOL(window_set_saved_tabs),
      TANGENT_GPUI_SYMBOL(window_set_peek),
      TANGENT_GPUI_SYMBOL(window_set_peek_bounds_callback),
      TANGENT_GPUI_SYMBOL(window_set_peek_presentation_callback),
      TANGENT_GPUI_SYMBOL(window_set_pane_layout_callback),
      TANGENT_GPUI_SYMBOL(window_set_page_panes),
      TANGENT_GPUI_SYMBOL(window_restore_devtools_dock),
      TANGENT_GPUI_SYMBOL(window_choose_devtools_dock_side),
      TANGENT_GPUI_SYMBOL(window_attach_underlay),
      TANGENT_GPUI_SYMBOL(window_set_reading_list),
      TANGENT_GPUI_SYMBOL(window_set_active_space),
      TANGENT_GPUI_SYMBOL(window_seal_to_space),
      TANGENT_GPUI_SYMBOL(window_set_space_selection_request_result),
      TANGENT_GPUI_SYMBOL(window_set_space_draft_result),
      TANGENT_GPUI_SYMBOL(window_open_profile_creation),
      TANGENT_GPUI_SYMBOL(window_set_profile_creation_result),
      TANGENT_GPUI_SYMBOL(window_set_sidebar_width),
      TANGENT_GPUI_SYMBOL(window_set_nav_state),
      TANGENT_GPUI_SYMBOL(window_set_displayed_loading),
      TANGENT_GPUI_SYMBOL(window_set_zoom),
      TANGENT_GPUI_SYMBOL(window_set_site_controls),
      TANGENT_GPUI_SYMBOL(window_set_local_hour),
      TANGENT_GPUI_SYMBOL(window_set_url_bar_color),
      TANGENT_GPUI_SYMBOL(window_set_fullscreen),
      TANGENT_GPUI_SYMBOL(window_set_download),
      TANGENT_GPUI_SYMBOL(window_resized),
      TANGENT_GPUI_SYMBOL(window_set_scale),
      TANGENT_GPUI_SYMBOL(window_set_active),
      TANGENT_GPUI_SYMBOL(window_set_appearance),
      TANGENT_GPUI_SYMBOL(version),
      TANGENT_GPUI_SYMBOL(abi_fingerprint),
      TANGENT_GPUI_SYMBOL(window_set_active_tab),
      TANGENT_GPUI_SYMBOL(window_set_page),
      TANGENT_GPUI_SYMBOL(window_begin_space_rename),
      TANGENT_GPUI_SYMBOL(window_begin_space_icon_picker),
      TANGENT_GPUI_SYMBOL(window_begin_saved_folder_icon_picker),
      TANGENT_GPUI_SYMBOL(window_confirm_saved_folder_delete),
      TANGENT_GPUI_SYMBOL(window_confirm),
      TANGENT_GPUI_SYMBOL(withdraw_confirm),
      TANGENT_GPUI_SYMBOL(window_open_theme_picker),
      TANGENT_GPUI_SYMBOL(window_begin_tab_rename),
      TANGENT_GPUI_SYMBOL(window_begin_saved_folder_rename),
      TANGENT_GPUI_SYMBOL(window_begin_saved_tab_rename),
      TANGENT_GPUI_SYMBOL(window_open_palette),
      TANGENT_GPUI_SYMBOL(window_close_palette),
      TANGENT_GPUI_SYMBOL(command_binding_count),
      TANGENT_GPUI_SYMBOL(command_binding_at),
      TANGENT_GPUI_SYMBOL(window_run_command),
      TANGENT_GPUI_SYMBOL(window_set_extension_popup),
      TANGENT_GPUI_SYMBOL(window_set_remote_active),
      TANGENT_GPUI_SYMBOL(window_clear_ghost),
      TANGENT_GPUI_SYMBOL(window_set_empty),
      TANGENT_GPUI_SYMBOL(window_set_content_frame),
      TANGENT_GPUI_SYMBOL(window_set_palette_suggestions),
      TANGENT_GPUI_SYMBOL(window_set_extension_actions),
      TANGENT_GPUI_SYMBOL(window_set_media),
      TANGENT_GPUI_SYMBOL(window_set_history),
      TANGENT_GPUI_SYMBOL(window_set_downloads),
      TANGENT_GPUI_SYMBOL(window_set_surfaces),
      TANGENT_GPUI_SYMBOL(agent_start),
      TANGENT_GPUI_SYMBOL(agent_set_tabs),
      TANGENT_GPUI_SYMBOL(agent_attached),
      TANGENT_GPUI_SYMBOL(agent_message),
      TANGENT_GPUI_SYMBOL(agent_detached),
      TANGENT_GPUI_SYMBOL(agent_opened),
      TANGENT_GPUI_SYMBOL(agent_closed),
      TANGENT_GPUI_SYMBOL(agent_answer_pairing),
      TANGENT_GPUI_SYMBOL(agent_pending_prompt),
      TANGENT_GPUI_SYMBOL(agent_selection),
      TANGENT_GPUI_SYMBOL(agent_indicators),
      TANGENT_GPUI_SYMBOL(window_set_chrome_keyboard),
  };
#undef TANGENT_GPUI_SYMBOL

  // Every failed check below leaves the browser as if no dylib existed.
  const auto fail = [] {
    g_api = TangentGpuiApi();
    dlclose(g_dylib_handle);
    g_dylib_handle = nullptr;
    return false;
  };
  bool all_symbols_resolved = true;
  for (const ApiSymbol& symbol : kApiSymbols) {
    void* fn = dlsym(g_dylib_handle, symbol.name);
    symbol.store(g_api, fn);
    if (fn) {
      continue;
    }
    LOG(ERROR) << "GPUI bridge missing required symbol: " << symbol.name;
    all_symbols_resolved = false;
  }

  if (!all_symbols_resolved) {
    return fail();
  }

  // The version is part of the fail-closed handshake, not diagnostics: a
  // stale image can preserve the core symbols while changing behavioral
  // contracts that the layout fingerprint does not encode.
  constexpr std::string_view kExpectedVersion = "0.14.0";
  const char* dylib_version = g_api.version();
  if (!dylib_version || dylib_version != kExpectedVersion) {
    LOG(ERROR) << "GPUI bridge version mismatch: dylib reports "
               << (dylib_version ? dylib_version : "(null)")
               << ", browser expects " << kExpectedVersion
               << " (stale libtangent_ui.dylib?); refusing to bridge.";
    return fail();
  }
  VLOG(1) << "GPUI bridge version " << dylib_version;

  // ABI fingerprint handshake: source-schema goldens plus actual named-field
  // offsets/type tags detect same-size semantic drift as well as stride drift.
  // A mismatched pair refuses to bridge before its first state push.
  {
    constexpr uint64_t kAbiSourceSchemaHashes[] = {
        0x947057b623e4ede3ull, 0xe1c1c4cf4dc1627cull,
        0x58ec19c998dff9baull, 0x5bd3d2c980abd40eull,
    };
    uint64_t expected = 0xcbf29ce484222325ull;
    const auto fold = [&expected](uint64_t value) {
      expected ^= value;
      expected *= 0x00000100000001b3ull;
    };
    fold(4);
    for (uint64_t schema_hash : kAbiSourceSchemaHashes) {
      fold(schema_hash);
    }
#define TANGENT_ABI_STRUCT(type) \
  fold(sizeof(type));            \
  fold(alignof(type))
#define TANGENT_ABI_FIELD(type, field) \
  fold(offsetof(type, field));         \
  fold(AbiFingerprintType<decltype(type::field)>::value)
    TANGENT_ABI_STRUCT(TangentTabInfo);
    TANGENT_ABI_FIELD(TangentTabInfo, id);
    TANGENT_ABI_FIELD(TangentTabInfo, title);
    TANGENT_ABI_FIELD(TangentTabInfo, url);
    TANGENT_ABI_FIELD(TangentTabInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentTabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentTabInfo, is_loading);
    TANGENT_ABI_FIELD(TangentTabInfo, is_audible);
    TANGENT_ABI_FIELD(TangentTabInfo, is_muted);
    TANGENT_ABI_FIELD(TangentTabInfo, split_group);
    TANGENT_ABI_FIELD(TangentTabInfo, space_id);
    TANGENT_ABI_FIELD(TangentTabInfo, profile_key);
    TANGENT_ABI_STRUCT(TangentSpaceInfo);
    TANGENT_ABI_FIELD(TangentSpaceInfo, id);
    TANGENT_ABI_FIELD(TangentSpaceInfo, name);
    TANGENT_ABI_FIELD(TangentSpaceInfo, icon);
    TANGENT_ABI_FIELD(TangentSpaceInfo, profile_id);
    TANGENT_ABI_FIELD(TangentSpaceInfo, seed_colors);
    TANGENT_ABI_FIELD(TangentSpaceInfo, grain);
    TANGENT_ABI_FIELD(TangentSpaceInfo, appearance);
    TANGENT_ABI_FIELD(TangentSpaceInfo, translucency);
    TANGENT_ABI_STRUCT(TangentSavedTabInfo);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, title);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, url);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, space_id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, tab_id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, is_favorite);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favorite_index);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, is_folder);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, depth);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, icon);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, profile_key);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, has_peek);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_is_loading);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_favicon_png);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_favicon_png_len);
    TANGENT_ABI_STRUCT(TangentPeekInfo);
    TANGENT_ABI_FIELD(TangentPeekInfo, generation);
    TANGENT_ABI_FIELD(TangentPeekInfo, anchor_tab_id);
    TANGENT_ABI_FIELD(TangentPeekInfo, peek_tab_id);
    TANGENT_ABI_FIELD(TangentPeekInfo, profile_key);
    TANGENT_ABI_FIELD(TangentPeekInfo, title);
    TANGENT_ABI_FIELD(TangentPeekInfo, url);
    TANGENT_ABI_FIELD(TangentPeekInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentPeekInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_loading);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_audible);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_muted);
    TANGENT_ABI_FIELD(TangentPeekInfo, can_go_back);
    TANGENT_ABI_FIELD(TangentPeekInfo, can_go_forward);
    TANGENT_ABI_FIELD(TangentPeekInfo, has_origin);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_x);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_y);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_width);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_height);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_opening);
    TANGENT_ABI_FIELD(TangentPeekInfo, strip_color_rgba);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_snapshot_png);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_snapshot_png_len);
    TANGENT_ABI_FIELD(TangentPeekInfo, security_level);
    TANGENT_ABI_STRUCT(TangentReadingListEntryInfo);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, url);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, title);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, is_read);
    TANGENT_ABI_STRUCT(TangentPaletteSuggestion);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, title);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, url);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, kind);
    TANGENT_ABI_STRUCT(TangentExtensionActionInfo);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, id);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, title);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, icon_png);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, icon_png_len);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, badge);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, pinned);
    TANGENT_ABI_STRUCT(TangentHistoryEntryInfo);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, url);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, title);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, host);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, visit_time_unix_sec);
    TANGENT_ABI_STRUCT(TangentDownloadRowInfo);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, filename);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, kind);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, host);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, time_unix_sec);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, id);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, icon_png);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, icon_png_len);
    TANGENT_ABI_STRUCT(TangentProfileInfo);
    TANGENT_ABI_FIELD(TangentProfileInfo, key);
    TANGENT_ABI_FIELD(TangentProfileInfo, name);
    TANGENT_ABI_STRUCT(TangentSurfaceItem);
    TANGENT_ABI_FIELD(TangentSurfaceItem, kind);
    TANGENT_ABI_FIELD(TangentSurfaceItem, flags);
    TANGENT_ABI_FIELD(TangentSurfaceItem, key);
    TANGENT_ABI_FIELD(TangentSurfaceItem, text);
    TANGENT_ABI_STRUCT(TangentSurfaceInfo);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, id);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, pane);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, kind);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, flags);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, origin);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, secondary_origin);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, title);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, primary_label);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, secondary_label);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, items);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, item_count);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, icon_png);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, icon_png_len);
    TANGENT_ABI_STRUCT(TangentCommandBindingInfo);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, command);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, key_code);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, modifiers);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, menu);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, title);
#undef TANGENT_ABI_FIELD
#undef TANGENT_ABI_STRUCT
    const uint64_t actual = g_api.abi_fingerprint();
    if (actual != expected) {
      LOG(ERROR) << "GPUI bridge ABI fingerprint mismatch: dylib reports 0x"
                 << std::hex << actual << ", browser expects 0x" << expected
                 << " — struct layouts disagree (stale libtangent_ui.dylib or "
                    "stale browser build); refusing to bridge.";
      return fail();
    }
    VLOG(1) << "GPUI bridge ABI fingerprint OK";
  }

  if (int32_t result = g_api.init(); result != 0) {
    LOG(ERROR) << "GPUI init failed: " << result;
    return fail();
  }
  // The agent endpoint lives in the dylib, so it starts with the bridge;
  // posted, so a window's creation never runs it re-entrantly.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([] {
        if (!TangentAgentSessions::GetInstance()->Start()) {
          LOG(ERROR) << "Tangent agent endpoint is not running";
        }
      }));
  return true;
}

// Callbacks: user_data is the owning TangentBrowserView.
void OnGpuiEvent(void* user_data, const char* event_json) {
  if (user_data && event_json) {
    static_cast<TangentBrowserView*>(user_data)->OnGpuiEvent(
        std::string(event_json));
  }
}

void OnContentBoundsChanged(void* user_data,
                            int32_t x,
                            int32_t y,
                            int32_t width,
                            int32_t height,
                            int32_t corner_radius) {
  if (user_data) {
    static_cast<TangentBrowserView*>(user_data)->SetGpuiContentBounds(
        gfx::Rect(x, y, width, height), corner_radius);
  }
}

void OnPeekBoundsChanged(void* user_data,
                         int32_t x,
                         int32_t y,
                         int32_t width,
                         int32_t height,
                         int32_t corner_radius) {
  if (!user_data) {
    return;
  }
  static_cast<TangentBrowserView*>(user_data)->SetGpuiPeekBounds(
      gfx::Rect(x, y, width, height), corner_radius);
}

// One pane's page | divider | DevTools placement (tangent-ui
// devtools_dock.rs). A pure re-typing; the view places what it is told.
void OnPaneLayoutChanged(void* user_data,
                         uint32_t pane,
                         const TangentPaneLayout* layout) {
  if (!user_data || !layout || pane > 1) {
    return;
  }
  GpuiPaneLayout typed;
  typed.page =
      gfx::Rect(layout->page_x, layout->page_y, layout->page_w, layout->page_h);
  typed.devtools = gfx::Rect(layout->devtools_x, layout->devtools_y,
                             layout->devtools_w, layout->devtools_h);
  typed.divider = gfx::Rect(layout->divider_x, layout->divider_y,
                            layout->divider_w, layout->divider_h);
  typed.page_corners = layout->page_corners;
  typed.devtools_corners = layout->devtools_corners;
  typed.divider_is_column = layout->side != 1;
  static_cast<TangentBrowserView*>(user_data)->SetGpuiPaneLayout(
      static_cast<int>(pane), typed);
}

// The Peek's live presentation facts: GPUI owns the recede/growth clocks and
// reports per tick; the host applies layer effects and never interprets. argb
// -> SkColor is a pure re-typing.
void OnPeekPresentationChanged(void* user_data,
                               float recede,
                               uint32_t scrim_argb,
                               int32_t present_x,
                               int32_t present_y,
                               int32_t present_width,
                               int32_t present_height,
                               float snapshot_alpha,
                               uint32_t plate_argb) {
  if (!user_data) {
    return;
  }
  static_cast<TangentBrowserView*>(user_data)->SetGpuiPeekPresentation(
      recede, static_cast<SkColor>(scrim_argb),
      gfx::Rect(present_x, present_y, present_width, present_height),
      snapshot_alpha, static_cast<SkColor>(plate_argb));
}

uint32_t ModifiersFromEventFlags(int flags) {
  uint32_t modifiers = 0;
  if (flags & ui::EF_CONTROL_DOWN) {
    modifiers |= 1;
  }
  if (flags & ui::EF_ALT_DOWN) {
    modifiers |= 2;
  }
  if (flags & ui::EF_SHIFT_DOWN) {
    modifiers |= 4;
  }
  if (flags & ui::EF_COMMAND_DOWN) {
    modifiers |= 8;
  }
  if (flags & ui::EF_FUNCTION_DOWN) {
    modifiers |= 16;
  }
  return modifiers;
}

uint32_t ButtonFromEvent(const ui::MouseEvent& event) {
  if (event.IsRightMouseButton()) {
    return 1;
  }
  if (event.IsMiddleMouseButton()) {
    return 2;
  }
  if (event.IsLeftMouseButton()) {
    return 0;
  }
  return UINT32_MAX;
}

// gpui key name for a key event: named keys for specials, otherwise the
// lowercased base character. Empty string = don't forward.
std::string GpuiKeyName(const ui::KeyEvent& event) {
  switch (event.key_code()) {
    case ui::VKEY_RETURN:
      return "enter";
    case ui::VKEY_ESCAPE:
      return "escape";
    case ui::VKEY_BACK:
      return "backspace";
    case ui::VKEY_TAB:
      return "tab";
    case ui::VKEY_SPACE:
      return "space";
    case ui::VKEY_DELETE:
      return "delete";
    case ui::VKEY_LEFT:
      return "left";
    case ui::VKEY_RIGHT:
      return "right";
    case ui::VKEY_UP:
      return "up";
    case ui::VKEY_DOWN:
      return "down";
    case ui::VKEY_HOME:
      return "home";
    case ui::VKEY_END:
      return "end";
    case ui::VKEY_PRIOR:
      return "pageup";
    case ui::VKEY_NEXT:
      return "pagedown";
    default:
      break;
  }
  if (event.key_code() >= ui::VKEY_F1 && event.key_code() <= ui::VKEY_F12) {
    return "f" + std::to_string(event.key_code() - ui::VKEY_F1 + 1);
  }

  char16_t character = event.GetCharacter();
  if (character < 0x20 || character == 0x7F) {
    return std::string();
  }
  // gpui keys are the base (lowercase) character; shift travels as a modifier.
  std::u16string key(1, character);
  std::string utf8 = base::UTF16ToUTF8(key);
  std::transform(utf8.begin(), utf8.end(), utf8.begin(), ::tolower);
  return utf8;
}

// Renders a download row's file-type icon to 32x32 PNG bytes. Uses the concrete
// file's icon (iconForFile:) when it still exists on disk; else the generic
// per-extension icon. Cached: existing files by full path, missing files by
// lowercased extension, so a 200-row push renders only a few distinct icons.
// Returns empty on failure.
std::vector<uint8_t> DownloadRowIconPng(const std::string& path_utf8) {
  if (path_utf8.empty()) {
    return {};
  }
  NSString* path = [NSString stringWithUTF8String:path_utf8.c_str()];
  if (!path) {
    return {};
  }
  NSString* ext = [path pathExtension];
  BOOL exists = [[NSFileManager defaultManager] fileExistsAtPath:path];
  NSString* cache_key =
      exists ? path : [@"ext:" stringByAppendingString:[ext lowercaseString]];

  // Image files render a real THUMBNAIL (the Library's Media grid draws
  // these at tile size); everything else keeps the file-type icon. Thumbs
  // cache per path like existing-file icons.
  static NSSet<NSString*>* image_exts = [NSSet setWithArray:@[
    @"png", @"jpg", @"jpeg", @"gif", @"webp", @"heic", @"bmp", @"tiff"
  ]];
  BOOL thumbnail = exists && [image_exts containsObject:[ext lowercaseString]];
  int side = thumbnail ? 96 : 32;

  static NSMutableDictionary<NSString*, NSData*>* cache =
      [[NSMutableDictionary alloc] init];
  NSData* png = cache[cache_key];
  if (!png) {
    NSImage* icon = nil;
    if (thumbnail) {
      icon = [[NSImage alloc] initWithContentsOfFile:path];
    }
    if (!icon) {
      side = 32;
      if (exists) {
        icon = [[NSWorkspace sharedWorkspace] iconForFile:path];
      } else if (UTType* content_type =
                     [UTType typeWithFilenameExtension:ext]) {
        icon = [[NSWorkspace sharedWorkspace] iconForContentType:content_type];
      }
    }
    NSBitmapImageRep* rep = [[NSBitmapImageRep alloc]
        initWithBitmapDataPlanes:NULL
                      pixelsWide:side
                      pixelsHigh:side
                   bitsPerSample:8
                 samplesPerPixel:4
                        hasAlpha:YES
                        isPlanar:NO
                  colorSpaceName:NSCalibratedRGBColorSpace
                     bytesPerRow:0
                    bitsPerPixel:0];
    NSGraphicsContext* ctx =
        [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
    [NSGraphicsContext saveGraphicsState];
    [NSGraphicsContext setCurrentContext:ctx];
    [icon drawInRect:NSMakeRect(0, 0, side, side)
            fromRect:NSZeroRect
           operation:NSCompositingOperationSourceOver
            fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];
    png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    // Cache even an empty result so a broken icon isn't re-rendered per row.
    cache[cache_key] = png ? png : [NSData data];
  }
  if (png.length == 0) {
    return {};
  }
  std::vector<uint8_t> bytes(png.length);
  [png getBytes:bytes.data() length:bytes.size()];
  return bytes;
}

// GPUI window handle -> observer tokens re-pinning the traffic lights after
// AppKit re-derives their frames (resize / key / fullscreen-exit passes).
NSMutableDictionary<NSValue*, NSArray*>* g_traffic_light_observers = nil;

// The traffic lights sit on the GPUI chrome's control axis: the top bar's
// sidebar-collapse button is a 26px box at y = 5 — y-center 18. The left
// inset is the sidebar's CONTENT axis (16px — where the sidebar rows' text
// begins), not the frame's 8px edge rhythm, so the lights align with the
// column's content instead of hugging the window edge. The collapse button
// (frame.rs "sidebar-toggle") sits just right of the zoom button at x = 84
// (cluster right edge ≤ 78 at this inset); keep the three constants in
// sync. While the sidebar is collapsed the lights are hidden entirely
// (SetTrafficLightsHiddenGpuiMac, driven by content bounds x <= 8 in
// TangentBrowserView::SetGpuiContentBounds).
constexpr CGFloat kTrafficLightsLeftInset = 16.0;
constexpr CGFloat kTrafficLightsCenterY = 18.0;

// Translates the button cluster so its leading (close) button starts at the
// 8px frame inset and every button centers on y = 18 from the window's top,
// preserving AppKit's own button sizes and inter-button spacing. Idempotent —
// safe to re-apply on every notification.
void PositionTrafficLights(NSWindow* window) {
  NSButton* close_button = [window standardWindowButton:NSWindowCloseButton];
  NSButton* miniaturize_button =
      [window standardWindowButton:NSWindowMiniaturizeButton];
  NSButton* zoom_button = [window standardWindowButton:NSWindowZoomButton];
  if (!close_button || !miniaturize_button || !zoom_button) {
    return;
  }
  NSView* container = close_button.superview;
  if (!container || miniaturize_button.superview != container ||
      zoom_button.superview != container) {
    return;
  }
  // Close is the leading button (LTR); translate the cluster as one unit.
  const CGFloat delta_x = kTrafficLightsLeftInset - NSMinX(close_button.frame);
  for (NSButton* button in @[ close_button, miniaturize_button, zoom_button ]) {
    NSRect frame = button.frame;
    frame.origin.x += delta_x;
    // The container (titlebar view) is anchored to the window's top edge, so
    // a y-center measured from the top converts through its own height when
    // its coordinates are unflipped.
    frame.origin.y = container.isFlipped
                         ? kTrafficLightsCenterY - NSHeight(frame) / 2
                         : NSHeight(container.bounds) - kTrafficLightsCenterY -
                               NSHeight(frame) / 2;
    [button setFrameOrigin:frame.origin];
  }
}

void PushBackingScale(void* handle, NSWindow* window) {
  if (!handle || !window) {
    return;
  }
  const double scale = [window backingScaleFactor];
  g_api.window_set_scale(handle, scale);
  RunTestHook(g_backing_scale_callback_for_testing, scale);
}

void InstallTrafficLightPositioner(void* handle, NSWindow* ns_window) {
  PositionTrafficLights(ns_window);
  if (!g_traffic_light_observers) {
    g_traffic_light_observers = [NSMutableDictionary dictionary];
  }
  NSMutableArray* tokens = [NSMutableArray array];
  for (NSNotificationName name in @[
         NSWindowDidResizeNotification, NSWindowDidBecomeKeyNotification,
         NSWindowDidExitFullScreenNotification,
         NSWindowDidChangeBackingPropertiesNotification
       ]) {
    id token = [NSNotificationCenter.defaultCenter
        addObserverForName:name
                    object:ns_window
                     queue:nil
                usingBlock:^(NSNotification* notification) {
                  NSWindow* window = notification.object;
                  if (!window) {
                    return;
                  }
                  if ([notification.name
                          isEqualToString:
                              NSWindowDidChangeBackingPropertiesNotification]) {
                    // The opaque GPUI handle is not an Objective-C owner, so
                    // capturing it cannot retain the window.
                    PushBackingScale(handle, window);
                  } else {
                    PositionTrafficLights(window);
                  }
                }];
    [tokens addObject:token];
  }
  g_traffic_light_observers[[NSValue valueWithPointer:handle]] = tokens;
}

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

}  // namespace

uintptr_t InitGpuiBridgeMac(TangentBrowserView* browser_view,
                            views::View* gpui_host) {
  if (!LoadGpuiBridgeDylib() || !browser_view || !gpui_host) {
    return 0;
  }

  views::Widget* widget = gpui_host->GetWidget();
  if (!widget) {
    LOG(ERROR) << "Widget not available yet";
    return 0;
  }

  NSWindow* ns_window = widget->GetNativeWindow().GetNativeNSWindow();
  NSView* content_view = [ns_window contentView];
  if (!content_view) {
    LOG(ERROR) << "Content view not available";
    return 0;
  }

  NSRect frame = [content_view frame];

  // The content view must be layer-backed: it hosts the layer-backed GPUI
  // Metal view and the empty-state NSVisualEffectView backdrop, whose
  // within-window compositing requires a layer-backed common ancestor.
  const BOOL content_view_was_layer_backed = [content_view wantsLayer];
  [content_view setWantsLayer:YES];
  VLOG(1) << "Tangent content-view layer backing before="
          << content_view_was_layer_backed
          << " after=" << [content_view wantsLayer];

  // Colorless blur backdrop for Landing and themed window glass, inserted at
  // the BACK of the content view (below web content and the GPUI host view
  // added below). behindWindow blending samples the desktop behind the whole
  // window and blurs it, so the empty island reads as frosted glass instead of
  // a raw transparent hole (the window is already setOpaque:NO / clear
  // background for the desktop show-through, which behindWindow blending
  // requires).
  //
  // View-order invariant: this MUST stay at the bottom of the stack. It is
  // only visible where everything above it is transparent — translucent GPUI
  // chrome, or the GPUI hole + Landing content layer
  // (SetBackgroundVisible(false)). Real web content is opaque above it, so the
  // effect never sits over page pixels.
  NSVisualEffectView* backdrop_view =
      [[TangentBlurredView alloc] initWithFrame:[content_view bounds]];
  [backdrop_view setBlendingMode:NSVisualEffectBlendingModeBehindWindow];
  [backdrop_view
      setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  // Hidden until the window enters Landing or its active space enables glass;
  // the corresponding setters toggle it. Web content remains opaque above it.
  [backdrop_view setHidden:YES];
  [content_view addSubview:backdrop_view
                positioned:NSWindowBelow
                relativeTo:nil];

  // The GPUI UNDERLAY host: sandwich slot 2 of
  // [backdrop] < underlay < views compositor (every page) < GPUI overlay.
  // Inserted directly above the backdrop — the same slot Chromium's
  // SubviewSorter assigns it on every later re-sort, because the view answers
  // -tangentBelowCompositor (apply-wiring.py patch to
  // native_widget_ns_window_bridge.mm); a plain NSView here would instead be
  // popped above the pages on the first native-view attach. Per-view setup
  // mirrors the overlay host below (autoresizing + layer-backed): its frame
  // tracks the content view by autoresizing and the Rust side sizes its own
  // surface from the shared window handle's resize pushes, so nothing else
  // host-side ever sizes it. Attached to the GPUI window once create_window
  // has returned a handle (below).
  TangentGpuiUnderlayView* underlay_view =
      [[TangentGpuiUnderlayView alloc] initWithFrame:[content_view bounds]];
  [underlay_view
      setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  [underlay_view setWantsLayer:YES];
  [content_view addSubview:underlay_view
                positioned:NSWindowAbove
                relativeTo:backdrop_view];
  VLOG(1) << "GPUI underlay view inserted above the backdrop";

  // Dedicated host view for GPUI's CAMetalLayer (wgpu attaches its layer to
  // the view we hand it — giving it the contentView itself would fight the
  // window's own layer). Inserted at the FRONT: GPUI draws all browser
  // chrome above Chrome's compositor and the web-content NSView, leaving a
  // transparent hole where web content shows through. It is click-through
  // (hitTest returns nil); input reaches GPUI via the views tree.
  NSView* gpui_view =
      [[TangentGpuiHostView alloc] initWithFrame:[content_view bounds]];
  [gpui_view setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  [gpui_view setWantsLayer:YES];
  [content_view addSubview:gpui_view positioned:NSWindowAbove relativeTo:nil];
  VLOG(1) << "GPUI host view inserted at FRONT of content view";

  // One native overlay backdrop per window, directly below GPUI (which draws
  // the panel tint/content) and above Chromium's web-content NSView. Hidden
  // until Rust publishes the frontmost panel's real laid-out bounds.
  NSView* overlay_glass_panel = nil;
  BOOL overlay_uses_glass_effect = NO;
  if (@available(macOS 26.0, *)) {
    TangentOverlayGlassEffectView* glass =
        [[TangentOverlayGlassEffectView alloc] initWithFrame:NSZeroRect];
    // Deliberately do not set tintColor: GPUI is the sole color authority.
    overlay_glass_panel = glass;
    overlay_uses_glass_effect = YES;
  } else {
    overlay_glass_panel =
        [[TangentOverlayBlurredView alloc] initWithFrame:NSZeroRect];
  }
  [overlay_glass_panel setWantsLayer:YES];
  [[overlay_glass_panel layer] setMasksToBounds:YES];
  [overlay_glass_panel setHidden:YES];
  [content_view addSubview:overlay_glass_panel
                positioned:NSWindowBelow
                relativeTo:gpui_view];

  void* handle = g_api.create_window(
      (__bridge void*)gpui_view, frame.size.width, frame.size.height,
      [ns_window backingScaleFactor],
      browser_view->browser()->GetProfile()->IsOffTheRecord(), browser_view,
      OnGpuiEvent, OnContentBoundsChanged);
  if (!handle) {
    LOG(ERROR) << "Failed to create GPUI window";
    [overlay_glass_panel removeFromSuperview];
    [gpui_view removeFromSuperview];
    [underlay_view removeFromSuperview];
    [backdrop_view removeFromSuperview];
    [content_view setWantsLayer:content_view_was_layer_backed];
    return 0;
  }

  // tangent-ui bootstraps its wgpu device with a throwaway probe surface on
  // this view before creating the real renderer, leaving a stale opaque
  // CAMetalLayer UNDER the renderer's layer (added last). Drop everything but
  // the renderer's layer or the transparent web-content hole shows the stale
  // black layer instead of the content behind the view.
  NSArray<CALayer*>* gpui_sublayers = [[gpui_view layer] sublayers];
  while ([gpui_sublayers count] > 1) {
    [[gpui_sublayers objectAtIndex:0] removeFromSuperlayer];
    gpui_sublayers = [[gpui_view layer] sublayers];
  }

  // Attach the paint-only underlay surface to the same GPUI window (shared
  // state, no input, destroyed with the window). Then repeat the probe-layer
  // hygiene above for THIS view: the renderer's CAMetalLayer must be the only
  // sublayer, or a stale opaque probe layer under it would show through the
  // window's transparent regions. A no-op when the process-wide wgpu device
  // was already bootstrapped by create_window (no second probe) and while the
  // Rust attach is still the logged stub (no sublayers at all).
  g_api.window_attach_underlay(handle, (__bridge void*)underlay_view);
  NSArray<CALayer*>* underlay_sublayers = [[underlay_view layer] sublayers];
  while ([underlay_sublayers count] > 1) {
    [[underlay_sublayers objectAtIndex:0] removeFromSuperlayer];
    underlay_sublayers = [[underlay_view layer] sublayers];
  }

  const char* present_env = getenv("TANGENT_PRESENT_WITH_TRANSACTION");
  const bool present_with_transaction =
      !present_env || std::string_view(present_env) != "0";
  int metal_layers = 0;
  for (NSView* surface_view in @[ gpui_view, underlay_view ]) {
    for (CALayer* layer in [[surface_view layer] sublayers]) {
      if ([layer isKindOfClass:[CAMetalLayer class]]) {
        static_cast<CAMetalLayer*>(layer).presentsWithTransaction =
            present_with_transaction;
        ++metal_layers;
      }
    }
  }
  VLOG(1) << "GPUI Metal layers present with the CA transaction: "
          << present_with_transaction << " (" << metal_layers
          << " CAMetalLayer(s) found; the overlay's must be one of them)";
  if (metal_layers == 0) {
    LOG(ERROR) << "GPUI overlay: no CAMetalLayer under the host view at "
                  "bridge init; presentsWithTransaction NOT applied";
  }

  TangentGpuiHostView* host_view = static_cast<TangentGpuiHostView*>(gpui_view);
  host_view.tangentHandle = handle;
  g_api.window_set_peek_bounds_callback(handle, OnPeekBoundsChanged);
  g_api.window_set_peek_presentation_callback(handle,
                                              OnPeekPresentationChanged);
  g_api.window_set_pane_layout_callback(handle, OnPaneLayoutChanged);
  host_view.backdropView = backdrop_view;
  host_view.overlayGlassPanel = overlay_glass_panel;
  host_view.overlayUsesGlassEffect = overlay_uses_glass_effect;
  host_view.underlayView = underlay_view;
  host_view.tangentEmpty = NO;
  host_view.themeTranslucency = 0.0;
  if (!g_host_views) {
    g_host_views = [NSMutableDictionary dictionary];
  }
  g_host_views[[NSValue valueWithPointer:handle]] = host_view;

  [ns_window setOpaque:NO];
  [ns_window setBackgroundColor:[NSColor clearColor]];

  // GPUI owns the whole chrome; hide the native title text and titlebar
  // material (traffic lights stay).
  [ns_window setTitleVisibility:NSWindowTitleHidden];
  [ns_window setTitlebarAppearsTransparent:YES];

  // Pin the traffic lights onto the GPUI top bar's control axis (aligned
  // with the sidebar-collapse button) and keep them pinned across AppKit
  // re-layout passes.
  InstallTrafficLightPositioner(handle, ns_window);

  LogContentViewOrder(content_view, "init");

  return reinterpret_cast<uintptr_t>(handle);
}

void DestroyGpuiBridgeMac(uintptr_t handle) {
  if (!handle) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  for (id token in g_traffic_light_observers[key]) {
    [NSNotificationCenter.defaultCenter removeObserver:token];
  }
  [g_traffic_light_observers removeObjectForKey:key];
  TangentGpuiHostView* host_view = g_host_views[key];
  if (host_view) {
    [host_view.overlayGlassPanel removeFromSuperview];
    host_view.overlayGlassPanel = nil;
    host_view.tangentHandle = nullptr;
    [g_host_views removeObjectForKey:key];
  }
  g_api.destroy_window(reinterpret_cast<void*>(handle));
  // Symmetric with InitGpuiBridgeMac (insert, then create/attach): the overlay
  // host and the underlay each carry a GPUI-owned CAMetalLayer, so they leave
  // the content view only AFTER destroy_window has dropped those renderers.
  // The backdrop goes with them; the content view then holds nothing of ours.
  if (host_view) {
    [host_view.underlayView removeFromSuperview];
    host_view.underlayView = nil;
    [host_view.backdropView removeFromSuperview];
    host_view.backdropView = nil;
    [host_view removeFromSuperview];
  }
}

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

void WindowSetThemeTranslucencyGpuiMac(uintptr_t handle, double translucency) {
  if (!handle) {
    return;
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  const CGFloat clamped = std::clamp(translucency, 0.0, 1.0);
  host_view.themeTranslucency = clamped;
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
  // AppKit may decline to sample that remote layer; keep this diagnostic so
  // live QA can distinguish a platform sampling failure from bad geometry.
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

void SetDevToolsDividersGpuiMac(uintptr_t handle,
                                const std::vector<gfx::Rect>& columns,
                                const std::vector<gfx::Rect>& rows) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  if (!host_view) {
    return;
  }
  const auto to_values = [](const std::vector<gfx::Rect>& rects) {
    NSMutableArray<NSValue*>* values =
        [NSMutableArray arrayWithCapacity:rects.size()];
    for (const gfx::Rect& rect : rects) {
      [values addObject:[NSValue valueWithRect:NSMakeRect(rect.x(), rect.y(),
                                                          rect.width(),
                                                          rect.height())]];
    }
    return values;
  };
  host_view.dividerColumnsTopDown = to_values(columns);
  host_view.dividerRowsTopDown = to_values(rows);
  [host_view.window invalidateCursorRectsForView:host_view];
}

void SetPagePanesGpuiMac(uintptr_t handle,
                         bool split,
                         float split_ratio,
                         bool devtools0,
                         bool devtools1) {
  CallWindow(handle, &TangentGpuiApi::window_set_page_panes, split,
             split_ratio, devtools0, devtools1);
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
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  layer.transform = LayerTransformFor(
      layer, RecedeAffineFor(superview, island_top_down, inset));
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
  const CATransform3D expected = LayerTransformFor(
      layer, RecedeAffineFor(superview, island_top_down, inset));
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
  return ok;
}

void SetGpuiMouseInterceptMac(uintptr_t handle, bool intercept) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  host_view.interceptEvents = intercept;
}

bool FrameTickGpuiMac(uintptr_t handle) {
  if (!handle) {
    return false;
  }
  return g_api.window_on_frame(reinterpret_cast<void*>(handle));
}

bool ForwardMouseEventGpuiMac(uintptr_t handle, const ui::MouseEvent& event) {
  if (handle == 0) {
    return false;
  }

  uint32_t kind;
  double delta_x = 0;
  double delta_y = 0;
  uint32_t click_count = static_cast<uint32_t>(event.GetClickCount());
  switch (event.type()) {
    case ui::EventType::kMousePressed:
      kind = TANGENT_MOUSE_DOWN;
      break;
    case ui::EventType::kMouseReleased:
      kind = TANGENT_MOUSE_UP;
      break;
    case ui::EventType::kMouseDragged:
      // GetClickCount() is only filled for press/release; the Rust side
      // reads (button, click_count>0) as "this button is HELD during the
      // move". Without this a drag forwards as a buttonless hover move and
      // GPUI can never track it. (The Obj-C palette path already does this.)
      kind = TANGENT_MOUSE_MOVE;
      click_count = 1;
      break;
    case ui::EventType::kMouseMoved:
      kind = TANGENT_MOUSE_MOVE;
      break;
    case ui::EventType::kMousewheel: {
      kind = TANGENT_MOUSE_SCROLL;
      const ui::MouseWheelEvent& wheel = *event.AsMouseWheelEvent();
      delta_x = wheel.x_offset();
      delta_y = wheel.y_offset();
      break;
    }
    case ui::EventType::kMouseExited:
      kind = TANGENT_MOUSE_EXITED;
      break;
    default:
      return false;
  }

  return g_api.window_handle_mouse(
      reinterpret_cast<void*>(handle), kind, event.location().x(),
      event.location().y(), ButtonFromEvent(event),
      ModifiersFromEventFlags(event.flags()), click_count, delta_x, delta_y);
}

bool ForwardScrollEventGpuiMac(uintptr_t handle,
                               uint32_t kind,
                               float x,
                               float y,
                               float dx,
                               float dy,
                               int event_flags) {
  if (handle == 0) {
    return false;
  }
  // Same marshalling as ForwardMouseEventGpuiMac's wheel case: buttonless
  // (UINT32_MAX), click_count 0, deltas in the trailing pair; only the kind
  // differs — it carries the gesture phase (kGpuiScrollKind*).
  return g_api.window_handle_mouse(reinterpret_cast<void*>(handle), kind, x, y,
                                   UINT32_MAX,
                                   ModifiersFromEventFlags(event_flags),
                                   /*click_count=*/0, dx, dy);
}

bool ForwardKeyEventGpuiMac(uintptr_t handle, const ui::KeyEvent& event) {
  if (handle == 0) {
    return false;
  }
  if (event.type() != ui::EventType::kKeyPressed &&
      event.type() != ui::EventType::kKeyReleased) {
    return false;
  }

  std::string key = GpuiKeyName(event);
  if (key.empty()) {
    return false;
  }

  // Text the key would type: printable characters without command/control.
  std::string key_char;
  char16_t character = event.GetCharacter();
  bool is_chord =
      (event.flags() & (ui::EF_COMMAND_DOWN | ui::EF_CONTROL_DOWN)) != 0;
  if (!is_chord && character >= 0x20 && character != 0x7F) {
    key_char = base::UTF16ToUTF8(std::u16string(1, character));
  }

  return g_api.window_handle_key(
      reinterpret_cast<void*>(handle),
      event.type() == ui::EventType::kKeyPressed, key.c_str(),
      key_char.empty() ? nullptr : key_char.c_str(),
      ModifiersFromEventFlags(event.flags()), event.is_repeat());
}

void ResizeGpuiBridgeMac(uintptr_t handle,
                         views::Widget* widget,
                         double width,
                         double height) {
  if (handle) {
    g_api.window_resized(reinterpret_cast<void*>(handle), width, height);
  }
  // Keep the resize path as an eager refresh; same-size display moves arrive
  // independently through NSWindowDidChangeBackingPropertiesNotification.
  if (handle && widget) {
    NSWindow* ns_window = widget->GetNativeWindow().GetNativeNSWindow();
    PushBackingScale(reinterpret_cast<void*>(handle), ns_window);
  }
}

void SetBackingScaleCallbackForTesting(
    base::RepeatingCallback<void(double)> callback) {
  InstallTestHook(g_backing_scale_callback_for_testing, std::move(callback));
}

void SetTabsPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_tabs_push_callback_for_testing, std::move(callback));
}

void SetSavedTabsPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiSavedTabInfo>&)>
        callback) {
  InstallTestHook(g_saved_tabs_push_callback_for_testing, std::move(callback));
}

void SetSpacesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_spaces_push_callback_for_testing, std::move(callback));
}

void SetProfilesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_profiles_push_callback_for_testing, std::move(callback));
}

void SetProfileDeletionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const std::string&, ProfileDeletionRefusal)>
        callback) {
  InstallTestHook(g_profile_deletion_refused_push_callback_for_testing,
                  std::move(callback));
}

void SetExtensionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const ExtensionRefusalFact&)> callback) {
  InstallTestHook(g_extension_refused_push_callback_for_testing,
                  std::move(callback));
}

void SetSealPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t)> callback) {
  InstallTestHook(g_seal_push_callback_for_testing, std::move(callback));
}

void SetPagePushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const std::string&, uint8_t)>
        callback) {
  InstallTestHook(g_page_push_callback_for_testing, std::move(callback));
}

void SetZoomPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback) {
  InstallTestHook(g_zoom_push_callback_for_testing, std::move(callback));
}

void SetSurfacesPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t,
                                 const std::vector<GpuiSurfaceInfo>&)>
        callback) {
  InstallTestHook(g_surfaces_push_callback_for_testing, std::move(callback));
}

void SetSiteControlsPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const GpuiSiteControls&)>
        callback) {
  InstallTestHook(g_site_controls_push_callback_for_testing,
                  std::move(callback));
}

void SetRunCommandCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback) {
  InstallTestHook(g_run_command_callback_for_testing, std::move(callback));
}

void SetTabsGpuiMac(uintptr_t handle, const std::vector<GpuiTabInfo>& tabs) {
  if (!handle) {
    return;
  }
  RunTestHook(g_tabs_push_callback_for_testing, tabs.size());

  // Every pointer below points into `tabs`, which outlives the synchronous
  // g_api.window_set_tabs call; Rust copies the bytes during the call.
  std::vector<TangentTabInfo> ffi_tabs;
  ffi_tabs.reserve(tabs.size());
  for (const auto& tab : tabs) {
    CHECK(!tab.profile_key.empty());
    TangentTabInfo ffi_tab;
    std::copy(tab.id.begin(), tab.id.end(), ffi_tab.id);
    ffi_tab.title = tab.title.c_str();
    ffi_tab.url = tab.url.c_str();
    ffi_tab.favicon_png =
        tab.favicon_png.empty() ? nullptr : tab.favicon_png.data();
    ffi_tab.favicon_png_len = tab.favicon_png.size();
    ffi_tab.is_loading = tab.is_loading;
    ffi_tab.is_audible = tab.is_audible;
    ffi_tab.is_muted = tab.is_muted;
    ffi_tab.split_group = tab.split_group;
    std::copy(tab.space_id.begin(), tab.space_id.end(), ffi_tab.space_id);
    ffi_tab.profile_key = tab.profile_key.c_str();
    ffi_tabs.push_back(ffi_tab);
  }

  g_api.window_set_tabs(reinterpret_cast<void*>(handle),
                        ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                        ffi_tabs.size());
}

void SetSpacesGpuiMac(const std::vector<GpuiSpaceInfo>& spaces) {
  // The catalog pushes process-globally, with no window handle to imply a
  // successful load. A rejected dylib leaves `g_api` zeroed, so calling
  // through it would be a null function-pointer call, not a no-op.
  if (!GpuiBridgeReady()) {
    return;
  }
  std::vector<TangentSpaceInfo> ffi_spaces;
  ffi_spaces.reserve(spaces.size());
  for (const auto& space : spaces) {
    TangentSpaceInfo ffi_space;
    std::copy(space.id.begin(), space.id.end(), ffi_space.id);
    ffi_space.name = space.name.c_str();
    ffi_space.icon = space.icon.c_str();
    ffi_space.profile_id = space.profile_id.c_str();
    std::copy(space.seed_colors.begin(), space.seed_colors.end(),
              ffi_space.seed_colors);
    ffi_space.grain = space.grain;
    ffi_space.appearance = space.appearance;
    ffi_space.translucency = space.translucency;
    ffi_spaces.push_back(ffi_space);
  }

  g_api.set_spaces(ffi_spaces.empty() ? nullptr : ffi_spaces.data(),
                   ffi_spaces.size());
  RunTestHook(g_spaces_push_callback_for_testing, spaces.size());
}

void SetProfilesGpuiMac(const std::vector<GpuiProfileInfo>& profiles,
                        const std::string& default_profile_key) {
  // Profile storage can notify before any window has attempted bridge
  // initialization. This is a process-lifecycle guard, not ABI vintage -- and
  // it asks that through the same predicate the catalog push uses, rather than
  // by testing one symbol for null and leaving its siblings to be noticed
  // individually.
  if (!GpuiBridgeReady()) {
    return;
  }
  std::vector<TangentProfileInfo> ffi_profiles;
  ffi_profiles.reserve(profiles.size());
  for (const auto& profile : profiles) {
    ffi_profiles.push_back({profile.key.c_str(), profile.name.c_str()});
  }
  g_api.set_profiles(ffi_profiles.empty() ? nullptr : ffi_profiles.data(),
                     ffi_profiles.size(), default_profile_key.c_str());
  RunTestHook(g_profiles_push_callback_for_testing, profiles.size());
}

static_assert(
    static_cast<uint8_t>(ProfileDeletionRefusal::kNoProfileForSpaces) ==
    TANGENT_PROFILE_DELETION_REFUSED_NO_PROFILE_FOR_SPACES);
static_assert(
    static_cast<uint8_t>(ProfileDeletionRefusal::kSpaceCouldNotMove) ==
    TANGENT_PROFILE_DELETION_REFUSED_SPACE_COULD_NOT_MOVE);

void ProfileDeletionRefusedGpuiMac(const std::string& profile_key,
                                   ProfileDeletionRefusal reason) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.profile_deletion_refused(profile_key.c_str(),
                                 static_cast<uint8_t>(reason));
  RunTestHook(g_profile_deletion_refused_push_callback_for_testing, profile_key,
              reason);
}

static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kNewWindow) ==
              TANGENT_EXTENSION_REFUSED_NEW_WINDOW);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kIncognitoWindow) ==
              TANGENT_EXTENSION_REFUSED_INCOGNITO_WINDOW);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kPopupTakesTab) ==
              TANGENT_EXTENSION_REFUSED_POPUP_TAKES_TAB);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kSplit) ==
              TANGENT_EXTENSION_REFUSED_SPLIT);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kMultiSelection) ==
              TANGENT_EXTENSION_REFUSED_MULTI_SELECTION);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kGroups) ==
              TANGENT_EXTENSION_REFUSED_GROUPS);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kInsertion) ==
              TANGENT_EXTENSION_REFUSED_INSERTION);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kDisplayedDiscard) ==
              TANGENT_EXTENSION_REFUSED_DISPLAYED_DISCARD);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kFavoriteOrPeek) ==
              TANGENT_EXTENSION_REFUSED_FAVORITE_OR_PEEK);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kMove) ==
              TANGENT_EXTENSION_REFUSED_MOVE);
static_assert(static_cast<uint8_t>(ExtensionRefusalKind::kUnresolved) ==
              TANGENT_EXTENSION_REFUSED_UNRESOLVED);

void ExtensionRefusedGpuiMac(const ExtensionRefusalFact& fact) {
  if (*g_extension_refused_push_callback_for_testing) {
    g_extension_refused_push_callback_for_testing->Run(fact);
    return;
  }
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.extension_refused(
      static_cast<uint8_t>(fact.kind), fact.extension_id.c_str(),
      fact.extension_name.c_str(), fact.extension_version.c_str(),
      fact.api.c_str(), fact.arguments_json.c_str(),
      fact.tangent_version.c_str(), fact.user_data_dir.value().c_str());
}

void CatalogUnavailableGpuiMac(uintptr_t handle) {
  CallWindow(handle, &TangentGpuiApi::window_catalog_unavailable);
}

void SetSavedTabsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiSavedTabInfo>& tabs) {
  if (!handle) {
    return;
  }
  RunTestHook(g_saved_tabs_push_callback_for_testing, tabs);

  // Point the FFI structs into `tabs`, which outlives the synchronous call
  // (Rust copies during it).
  std::vector<TangentSavedTabInfo> ffi_tabs;
  ffi_tabs.reserve(tabs.size());
  for (const auto& tab : tabs) {
    CHECK(!tab.profile_key.empty());
    TangentSavedTabInfo ffi_tab;
    std::copy(tab.id.begin(), tab.id.end(), ffi_tab.id);
    ffi_tab.title = tab.title.c_str();
    ffi_tab.url = tab.url.c_str();
    ffi_tab.favicon_png =
        tab.favicon_png.empty() ? nullptr : tab.favicon_png.data();
    ffi_tab.favicon_png_len = tab.favicon_png.size();
    std::copy(tab.space_id.begin(), tab.space_id.end(), ffi_tab.space_id);
    std::copy(tab.tab_id.begin(), tab.tab_id.end(), ffi_tab.tab_id);
    ffi_tab.is_favorite = tab.is_favorite;
    ffi_tab.favorite_index = tab.favorite_index;
    ffi_tab.is_folder = tab.is_folder;
    ffi_tab.depth = tab.depth;
    ffi_tab.icon = tab.icon.c_str();
    ffi_tab.profile_key = tab.profile_key.c_str();
    ffi_tab.has_peek = tab.has_peek;
    ffi_tab.peek_is_loading = tab.peek_is_loading;
    ffi_tab.peek_favicon_png =
        tab.peek_favicon_png.empty() ? nullptr : tab.peek_favicon_png.data();
    ffi_tab.peek_favicon_png_len = tab.peek_favicon_png.size();
    ffi_tabs.push_back(ffi_tab);
  }

  g_api.window_set_saved_tabs(reinterpret_cast<void*>(handle),
                              ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                              ffi_tabs.size());
}

void SetPeekGpuiMac(uintptr_t handle,
                    const std::optional<GpuiPeekInfo>& peek) {
  if (!handle) {
    return;
  }
  if (!peek) {
    g_api.window_set_peek(reinterpret_cast<void*>(handle), nullptr);
    return;
  }
  CHECK_NE(peek->generation, 0u);
  CHECK(!peek->profile_key.empty());
  TangentPeekInfo ffi{};
  ffi.generation = peek->generation;
  std::copy(peek->anchor_tab_id.begin(), peek->anchor_tab_id.end(),
            ffi.anchor_tab_id);
  std::copy(peek->peek_tab_id.begin(), peek->peek_tab_id.end(),
            ffi.peek_tab_id);
  ffi.profile_key = peek->profile_key.c_str();
  ffi.title = peek->title.c_str();
  ffi.url = peek->url.c_str();
  ffi.favicon_png =
      peek->favicon_png.empty() ? nullptr : peek->favicon_png.data();
  ffi.favicon_png_len = peek->favicon_png.size();
  ffi.is_loading = peek->is_loading;
  ffi.is_audible = peek->is_audible;
  ffi.is_muted = peek->is_muted;
  ffi.can_go_back = peek->can_go_back;
  ffi.can_go_forward = peek->can_go_forward;
  ffi.has_origin = peek->origin.has_value();
  if (peek->origin) {
    ffi.origin_x = peek->origin->x();
    ffi.origin_y = peek->origin->y();
    ffi.origin_width = peek->origin->width();
    ffi.origin_height = peek->origin->height();
  }
  ffi.is_opening = peek->is_opening;
  ffi.strip_color_rgba = peek->strip_color_rgba;
  ffi.origin_snapshot_png = peek->origin_snapshot_png.empty()
                                ? nullptr
                                : peek->origin_snapshot_png.data();
  ffi.origin_snapshot_png_len = peek->origin_snapshot_png.size();
  ffi.security_level = peek->security_level;
  g_api.window_set_peek(reinterpret_cast<void*>(handle), &ffi);
}

void SetReadingListGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiReadingListEntryInfo>& entries) {
  if (!handle) {
    return;
  }
  // Points into `entries`, which outlives the call (Rust copies during it).
  std::vector<TangentReadingListEntryInfo> ffi_entries;
  ffi_entries.reserve(entries.size());
  for (const auto& entry : entries) {
    TangentReadingListEntryInfo ffi_entry;
    ffi_entry.url = entry.url.c_str();
    ffi_entry.title = entry.title.c_str();
    ffi_entry.is_read = entry.is_read;
    ffi_entries.push_back(ffi_entry);
  }
  g_api.window_set_reading_list(
      reinterpret_cast<void*>(handle),
      ffi_entries.empty() ? nullptr : ffi_entries.data(), ffi_entries.size());
}

void SetActiveSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id) {
  CallWindow(handle, &TangentGpuiApi::window_set_active_space, space_id);
}

void WindowSealToSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id) {
  if (!handle || !space_id) {
    return;
  }
  g_api.window_seal_to_space(reinterpret_cast<void*>(handle), space_id);
  RunTestHook(g_seal_push_callback_for_testing, handle);
}

void WindowSetSpaceSelectionRequestResultGpuiMac(
    uintptr_t handle,
    const std::string& space_id,
    SpaceSelectionRequestOutcome outcome) {
  CallWindow(handle, &TangentGpuiApi::window_set_space_selection_request_result,
             space_id.c_str(), static_cast<uint8_t>(outcome));
}

void SetNavStateGpuiMac(uintptr_t handle,
                        bool can_go_back,
                        bool can_go_forward) {
  CallWindow(handle, &TangentGpuiApi::window_set_nav_state, can_go_back,
             can_go_forward);
}

void WindowSetDisplayedLoadingGpuiMac(uintptr_t handle,
                                      bool loading,
                                      bool is_reload) {
  CallWindow(handle, &TangentGpuiApi::window_set_displayed_loading, loading,
             is_reload);
}

void SetZoomGpuiMac(uintptr_t handle, int percent, bool on_peek) {
  if (!handle) {
    return;
  }
  RunTestHook(g_zoom_push_callback_for_testing, handle, percent, on_peek);
  g_api.window_set_zoom(reinterpret_cast<void*>(handle),
                        static_cast<int32_t>(percent), on_peek);
}

void SetSiteControlsGpuiMac(uintptr_t handle,
                            const GpuiSiteControls& controls) {
  if (!handle) {
    return;
  }
  RunTestHook(g_site_controls_push_callback_for_testing, handle, controls);
  // Points into `controls`, which outlives the call (Rust copies during it).
  std::vector<TangentSitePermissionInfo> rows;
  rows.reserve(controls.permissions.size());
  for (const GpuiSitePermission& permission : controls.permissions) {
    TangentSitePermissionInfo row;
    row.kind = permission.kind;
    row.flags = (permission.on ? TANGENT_SITE_PERMISSION_ON : 0u) |
                (permission.settable ? TANGENT_SITE_PERMISSION_SETTABLE : 0u) |
                (permission.in_use ? TANGENT_SITE_PERMISSION_IN_USE : 0u);
    row.title = permission.title.c_str();
    row.state = permission.state.c_str();
    rows.push_back(row);
  }
  TangentSiteControlsInfo info;
  info.generation = controls.generation;
  info.site = controls.site.c_str();
  info.permissions = rows.empty() ? nullptr : rows.data();
  info.permission_count = rows.size();
  info.cookie_sites_allowed = controls.cookie_sites_allowed;
  info.security_level = controls.security_level;
  info.cookies = static_cast<uint8_t>(controls.cookies);
  info.cookies_enforced = controls.cookies_enforced;
  g_api.window_set_site_controls(reinterpret_cast<void*>(handle), &info);
}

void EndSiteControlsGpuiMac(uintptr_t handle) {
  CallWindow(handle, &TangentGpuiApi::window_set_site_controls,
             static_cast<const TangentSiteControlsInfo*>(nullptr));
}

void SetLocalHourGpuiMac(uintptr_t handle, uint8_t hour) {
  CallWindow(handle, &TangentGpuiApi::window_set_local_hour, hour);
}

void WindowSetUrlBarColorGpuiMac(uintptr_t handle, uint32_t rgba) {
  CallWindow(handle, &TangentGpuiApi::window_set_url_bar_color, rgba);
}

void WindowSetFullscreenGpuiMac(uintptr_t handle, bool fullscreen) {
  CallWindow(handle, &TangentGpuiApi::window_set_fullscreen, fullscreen);
}

void WindowSetDownloadGpuiMac(uintptr_t handle,
                              const std::string& filename,
                              float progress,
                              uint8_t state) {
  CallWindow(handle, &TangentGpuiApi::window_set_download, filename.c_str(),
             progress, state);
}

void WindowSetMediaGpuiMac(uintptr_t handle,
                           const std::array<uint8_t, 16>* tab_id,
                           const std::string& profile_key,
                           const std::string& title,
                           bool playing,
                           bool can_previous,
                           bool can_next,
                           const std::vector<uint8_t>& artwork_png) {
  if (!handle) {
    return;
  }
  CHECK(!tab_id || !profile_key.empty());
  g_api.window_set_media(
      reinterpret_cast<void*>(handle), tab_id ? tab_id->data() : nullptr,
      profile_key.c_str(), title.c_str(), playing, can_previous, can_next,
      artwork_png.empty() ? nullptr : artwork_png.data(), artwork_png.size());
}

void WindowSetActiveTabGpuiMac(uintptr_t handle,
                               const uint8_t* tab_id,
                               const std::string& profile_key) {
  if (handle) {
    CHECK(!tab_id || !profile_key.empty());
    g_api.window_set_active_tab(reinterpret_cast<void*>(handle), tab_id,
                                tab_id ? profile_key.c_str() : nullptr);
  }
}

void WindowSetPageGpuiMac(uintptr_t handle,
                          const std::string& url,
                          uint8_t security_level) {
  if (!handle) {
    return;
  }
  RunTestHook(g_page_push_callback_for_testing, handle, url, security_level);
  g_api.window_set_page(reinterpret_cast<void*>(handle), url.c_str(),
                        security_level);
}

void BeginSpaceRenameGpuiMac(uintptr_t handle, const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_begin_space_rename,
             space_id.c_str());
}

void WindowSetSpaceDraftResultGpuiMac(uintptr_t handle,
                                      uint64_t generation,
                                      const std::string* error) {
  CallWindow(handle, &TangentGpuiApi::window_set_space_draft_result, generation,
             error ? error->c_str() : nullptr);
}

void WindowOpenProfileCreationGpuiMac(uintptr_t handle,
                                      const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_open_profile_creation,
             space_id.c_str());
}

void WindowSetProfileCreationResultGpuiMac(uintptr_t handle,
                                           uint64_t generation,
                                           const std::string* profile_key,
                                           const std::string* profile_name,
                                           const std::string* error) {
  CallWindow(handle, &TangentGpuiApi::window_set_profile_creation_result,
             generation, profile_key ? profile_key->c_str() : nullptr,
             profile_name ? profile_name->c_str() : nullptr,
             error ? error->c_str() : nullptr);
}

void BeginTabRenameGpuiMac(uintptr_t handle,
                           const std::string& tab_id,
                           const std::string& profile_key) {
  CallWindow(handle, &TangentGpuiApi::window_begin_tab_rename, tab_id.c_str(),
             profile_key.c_str());
}

void BeginSavedFolderRenameGpuiMac(uintptr_t handle,
                                   const std::string& folder_id,
                                   const std::string& profile_key,
                                   const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_begin_saved_folder_rename,
             folder_id.c_str(), profile_key.c_str(), space_id.c_str());
}

void BeginSavedTabRenameGpuiMac(uintptr_t handle,
                                const std::string& saved_id,
                                const std::string& profile_key,
                                const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_begin_saved_tab_rename,
             saved_id.c_str(), profile_key.c_str(), space_id.c_str());
}

void WindowOpenPaletteGpuiMac(uintptr_t handle, int mode) {
  CallWindow(handle, &TangentGpuiApi::window_open_palette,
             static_cast<uint8_t>(mode));
}

namespace {

// The header's names for Chromium's command ids are pins, not copies: a
// Chromium bump that renumbers one fails here instead of routing a key to the
// wrong command.
static_assert(TANGENT_COMMAND_IDC_RELOAD == IDC_RELOAD);
static_assert(TANGENT_COMMAND_IDC_NEW_WINDOW == IDC_NEW_WINDOW);
static_assert(TANGENT_COMMAND_IDC_NEW_TAB == IDC_NEW_TAB);
static_assert(TANGENT_COMMAND_IDC_CLOSE_TAB == IDC_CLOSE_TAB);
static_assert(TANGENT_COMMAND_IDC_SELECT_NEXT_TAB == IDC_SELECT_NEXT_TAB);
static_assert(TANGENT_COMMAND_IDC_SELECT_PREVIOUS_TAB ==
              IDC_SELECT_PREVIOUS_TAB);
static_assert(TANGENT_COMMAND_IDC_SELECT_TAB_0 == IDC_SELECT_TAB_0);
static_assert(TANGENT_COMMAND_IDC_SELECT_TAB_0 + 7 == IDC_SELECT_TAB_7);
static_assert(TANGENT_COMMAND_IDC_SELECT_LAST_TAB == IDC_SELECT_LAST_TAB);
static_assert(TANGENT_COMMAND_IDC_RESTORE_TAB == IDC_RESTORE_TAB);
static_assert(TANGENT_COMMAND_IDC_CYCLE_TO_NEXT_TAB == IDC_CYCLE_TO_NEXT_TAB);
static_assert(TANGENT_COMMAND_IDC_CYCLE_TO_PREV_TAB == IDC_CYCLE_TO_PREV_TAB);
static_assert(TANGENT_COMMAND_IDC_BOOKMARK_THIS_TAB == IDC_BOOKMARK_THIS_TAB);
static_assert(TANGENT_COMMAND_IDC_PRINT == IDC_PRINT);
static_assert(TANGENT_COMMAND_IDC_FIND == IDC_FIND);
static_assert(TANGENT_COMMAND_IDC_ZOOM_PLUS == IDC_ZOOM_PLUS);
static_assert(TANGENT_COMMAND_IDC_ZOOM_NORMAL == IDC_ZOOM_NORMAL);
static_assert(TANGENT_COMMAND_IDC_ZOOM_MINUS == IDC_ZOOM_MINUS);
static_assert(TANGENT_COMMAND_IDC_FOCUS_LOCATION == IDC_FOCUS_LOCATION);
static_assert(TANGENT_COMMAND_IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY ==
              IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY);
static_assert(TANGENT_COMMAND_IDC_DEV_TOOLS == IDC_DEV_TOOLS);
static_assert(TANGENT_COMMAND_IDC_SHOW_HISTORY == IDC_SHOW_HISTORY);
static_assert(TANGENT_COMMAND_IDC_SHOW_DOWNLOADS == IDC_SHOW_DOWNLOADS);
// Tangent's own block sits above every bounded Chromium command (the last is
// IDC_CONTENT_CONTEXT_ASK_GOOGLE_ABOUT_THIS_PAGE) and below the menu
// placeholders, which grow down from 57343.
static_assert(TANGENT_COMMAND_TANGENT_FIRST >
              IDC_CONTENT_CONTEXT_ASK_GOOGLE_ABOUT_THIS_PAGE);
static_assert(TANGENT_COMMAND_TANGENT_LAST < IDC_SKILLS_MENU);
static_assert(TANGENT_COMMAND_TANGENT_LAST < IDC_FIRST_UNBOUNDED_MENU);

int AcceleratorFlags(uint8_t modifiers) {
  int flags = ui::EF_NONE;
  if (modifiers & TANGENT_COMMAND_MODIFIER_COMMAND) {
    flags |= ui::EF_COMMAND_DOWN;
  }
  if (modifiers & TANGENT_COMMAND_MODIFIER_SHIFT) {
    flags |= ui::EF_SHIFT_DOWN;
  }
  if (modifiers & TANGENT_COMMAND_MODIFIER_CONTROL) {
    flags |= ui::EF_CONTROL_DOWN;
  }
  if (modifiers & TANGENT_COMMAND_MODIFIER_OPTION) {
    flags |= ui::EF_ALT_DOWN;
  }
  return flags;
}

NSMenuItem* MenuItemWithTag(NSMenu* menu, NSInteger tag) {
  for (NSMenuItem* item in menu.itemArray) {
    if (item.tag == tag && !item.hasSubmenu) {
      return item;
    }
    if (item.hasSubmenu) {
      if (NSMenuItem* found = MenuItemWithTag(item.submenu, tag)) {
        return found;
      }
    }
  }
  return nil;
}

NSMenu* SubmenuWithTag(NSMenu* main_menu, NSInteger tag) {
  for (NSMenuItem* item in main_menu.itemArray) {
    if (item.tag == tag && item.hasSubmenu) {
      return item.submenu;
    }
  }
  return nil;
}

// A key belongs to one command: every other item that carries it loses it
// (Chromium's "Save Page As..." gives up Cmd+S to the sidebar).
void StripKeyEquivalent(NSMenu* menu,
                        KeyEquivalentAndModifierMask* equivalent,
                        NSInteger keep_tag) {
  for (NSMenuItem* item in menu.itemArray) {
    if (item.hasSubmenu) {
      StripKeyEquivalent(item.submenu, equivalent, keep_tag);
      continue;
    }
    if (item.tag != keep_tag &&
        [item.keyEquivalent isEqualToString:equivalent.keyEquivalent] &&
        item.keyEquivalentModifierMask == equivalent.modifierMask) {
      item.keyEquivalent = @"";
      item.keyEquivalentModifierMask = 0;
    }
  }
}

void InstallCommandBinding(NSMenu* main_menu,
                           const TangentCommandBindingInfo& binding) {
  NSString* title =
      binding.title ? base::SysUTF8ToNSString(binding.title) : nil;
  KeyEquivalentAndModifierMask* equivalent = nil;
  if (binding.key_code) {
    equivalent = ui::GetKeyEquivalentAndModifierMaskFromAccelerator(
        ui::Accelerator(static_cast<ui::KeyboardCode>(binding.key_code),
                        AcceleratorFlags(binding.modifiers)));
    StripKeyEquivalent(main_menu, equivalent, binding.command);
  }
  NSMenuItem* item = MenuItemWithTag(main_menu, binding.command);
  if (!item) {
    if (!equivalent) {
      // A routing-only claim: Chromium's own shortcut table dispatches the
      // id, and the claim catches it. Nothing to show.
      return;
    }
    NSMenu* menu = nil;
    switch (binding.menu) {
      case TANGENT_COMMAND_MENU_VIEW:
        menu = SubmenuWithTag(main_menu, IDC_VIEW_MENU);
        break;
      case TANGENT_COMMAND_MENU_WINDOW:
      case TANGENT_COMMAND_MENU_NONE:
        menu = SubmenuWithTag(main_menu, IDC_WINDOW_MENU);
        break;
      default:
        LOG(ERROR) << "Tangent: command " << binding.command
                   << " names unknown menu " << int{binding.menu};
        return;
    }
    if (!menu) {
      LOG(ERROR) << "Tangent: no menu for command " << binding.command;
      return;
    }
    item = [[NSMenuItem alloc] initWithTitle:title ?: @""
                                      action:@selector(commandDispatch:)
                               keyEquivalent:@""];
    item.tag = binding.command;
    if (binding.menu == TANGENT_COMMAND_MENU_NONE) {
      // Keyboard only. AppKit fires a hidden item's key when allowed to;
      // Chromium's own key lookup reads hidden items either way.
      item.hidden = YES;
      if (@available(macOS 13, *)) {
        item.allowsKeyEquivalentWhenHidden = YES;
      }
      [menu addItem:item];
    } else {
      [menu insertItem:item atIndex:0];
    }
  }
  if (title) {
    item.title = title;
  }
  if (equivalent) {
    item.keyEquivalent = equivalent.keyEquivalent;
    item.keyEquivalentModifierMask = equivalent.modifierMask;
  }
}

}  // namespace

void InstallCommandBindingsMac() {
  static bool installed = false;
  // Process-global: no window handle vouches for the load.
  if (installed || !GpuiBridgeReady()) {
    return;
  }
  NSMenu* main_menu = NSApp.mainMenu;
  if (!main_menu) {
    return;
  }
  installed = true;
  const uint32_t count = g_api.command_binding_count();
  for (uint32_t index = 0; index < count; ++index) {
    TangentCommandBindingInfo binding = {};
    if (g_api.command_binding_at(index, &binding)) {
      InstallCommandBinding(main_menu, binding);
    }
  }
}

bool WindowRunCommandGpuiMac(uintptr_t handle, int command_id) {
  if (!handle) {
    return false;
  }
  const bool claimed = g_api.window_run_command(
      reinterpret_cast<void*>(handle), static_cast<int32_t>(command_id));
  RunTestHook(g_run_command_callback_for_testing, handle, command_id, claimed);
  return claimed;
}

void WindowSetChromeKeyboardGpuiMac(uintptr_t handle, bool held) {
  CallWindow(handle, &TangentGpuiApi::window_set_chrome_keyboard, held);
}

gfx::NativeViewAccessible AttachGpuiAccessibilityMac(
    uintptr_t handle,
    gfx::NativeViewAccessible parent) {
  if (!handle) {
    return gfx::NativeViewAccessible();
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  host_view.tangentAccessibilityParent = parent.Get();
  return gfx::NativeViewAccessible(host_view);
}

void WindowSetExtensionPopupGpuiMac(uintptr_t handle, const gfx::Size& size) {
  CallWindow(handle, &TangentGpuiApi::window_set_extension_popup,
             static_cast<float>(size.width()),
             static_cast<float>(size.height()));
}

void BeginSpaceIconPickerGpuiMac(uintptr_t handle,
                                 const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_begin_space_icon_picker,
             space_id.c_str());
}

void BeginSavedFolderIconPickerGpuiMac(uintptr_t handle,
                                       const std::string& folder_id,
                                       const std::string& profile_key,
                                       const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_begin_saved_folder_icon_picker,
             folder_id.c_str(), profile_key.c_str(), space_id.c_str());
}

void ConfirmSavedFolderDeleteGpuiMac(uintptr_t handle,
                                     const std::string& folder_id,
                                     const std::string& profile_key,
                                     const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_confirm_saved_folder_delete,
             folder_id.c_str(), profile_key.c_str(), space_id.c_str());
}

static_assert(static_cast<uint32_t>(GpuiConfirm::kRemoveExtension) ==
              TANGENT_CONFIRM_REMOVE_EXTENSION);
static_assert(static_cast<uint32_t>(GpuiConfirm::kReloadForExtensions) ==
              TANGENT_CONFIRM_RELOAD_FOR_EXTENSIONS);
static_assert(static_cast<uint32_t>(GpuiConfirm::kCloseWithDownloads) ==
              TANGENT_CONFIRM_CLOSE_WITH_DOWNLOADS);
static_assert(static_cast<uint32_t>(GpuiConfirm::kPageAlert) ==
              TANGENT_CONFIRM_PAGE_ALERT);
static_assert(static_cast<uint32_t>(GpuiConfirm::kPageConfirm) ==
              TANGENT_CONFIRM_PAGE_CONFIRM);
static_assert(static_cast<uint32_t>(GpuiConfirm::kPagePrompt) ==
              TANGENT_CONFIRM_PAGE_PROMPT);
static_assert(kGpuiConfirmFlagReport == TANGENT_CONFIRM_FLAG_REPORT);

bool ConfirmGpuiMac(uintptr_t handle,
                    uint32_t id,
                    GpuiConfirm question,
                    const std::vector<std::string>& words,
                    uint32_t count,
                    uint32_t flags) {
  std::vector<const char*> c_words;
  for (const std::string& word : words) {
    c_words.push_back(word.c_str());
  }
  return handle && g_api.window_confirm(
                       reinterpret_cast<void*>(handle), id,
                       static_cast<uint32_t>(question), c_words.data(),
                       c_words.size(), count, flags);
}

void WithdrawConfirmGpuiMac(uint32_t id) {
  if (GpuiBridgeReady()) {
    g_api.withdraw_confirm(id);
  }
}

void OpenThemePickerGpuiMac(uintptr_t handle, const std::string& space_id) {
  CallWindow(handle, &TangentGpuiApi::window_open_theme_picker,
             space_id.c_str());
}

void SetPaletteSuggestionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiPaletteSuggestion>& suggestions,
    uint64_t generation) {
  if (!handle) {
    return;
  }

  // Points into `suggestions`, which outlives the call (Rust copies during it).
  std::vector<TangentPaletteSuggestion> ffi_items;
  ffi_items.reserve(suggestions.size());
  for (const auto& suggestion : suggestions) {
    TangentPaletteSuggestion item;
    item.title = suggestion.title.c_str();
    item.url = suggestion.url.c_str();
    item.kind = suggestion.kind;
    ffi_items.push_back(item);
  }

  g_api.window_set_palette_suggestions(
      reinterpret_cast<void*>(handle),
      ffi_items.empty() ? nullptr : ffi_items.data(), ffi_items.size(),
      generation);
}

void SetHistoryGpuiMac(uintptr_t handle,
                       const std::vector<GpuiHistoryEntryInfo>& entries,
                       int64_t local_midnight_unix_sec,
                       uint64_t generation) {
  if (!handle) {
    return;
  }
  // Points into `entries`, which outlives the call (Rust copies during it).
  std::vector<TangentHistoryEntryInfo> ffi_entries;
  ffi_entries.reserve(entries.size());
  for (const auto& entry : entries) {
    TangentHistoryEntryInfo ffi_entry;
    ffi_entry.url = entry.url.c_str();
    ffi_entry.title = entry.title.c_str();
    ffi_entry.host = entry.host.c_str();
    ffi_entry.visit_time_unix_sec = entry.visit_time_unix_sec;
    ffi_entries.push_back(ffi_entry);
  }
  g_api.window_set_history(reinterpret_cast<void*>(handle),
                           ffi_entries.empty() ? nullptr : ffi_entries.data(),
                           ffi_entries.size(), local_midnight_unix_sec,
                           generation);
}

void SetDownloadsListGpuiMac(uintptr_t handle,
                             const std::vector<GpuiDownloadRowInfo>& rows) {
  if (!handle) {
    return;
  }
  // Strings point into `rows`, which outlives the call (Rust copies during
  // it). Each row's file-type icon resolves to 32x32 PNG bytes host-side
  // (NSWorkspace is AppKit-only), kept in `icon_pngs` so the FFI structs point
  // into stable storage across the call. DownloadRowIconPng caches per
  // extension, so a 200-row push renders only a handful of distinct icons.
  std::vector<std::vector<uint8_t>> icon_pngs;
  icon_pngs.reserve(rows.size());
  std::vector<TangentDownloadRowInfo> ffi_rows;
  ffi_rows.reserve(rows.size());
  for (const auto& row : rows) {
    icon_pngs.push_back(row.icon_png.empty() ? DownloadRowIconPng(row.path)
                                             : row.icon_png);
    TangentDownloadRowInfo ffi_row;
    ffi_row.filename = row.filename.c_str();
    ffi_row.kind = row.kind.c_str();
    ffi_row.host = row.host.c_str();
    ffi_row.time_unix_sec = row.time_unix_sec;
    ffi_row.id = row.id;
    ffi_row.icon_png =
        icon_pngs.back().empty() ? nullptr : icon_pngs.back().data();
    ffi_row.icon_png_len = icon_pngs.back().size();
    ffi_rows.push_back(ffi_row);
  }
  g_api.window_set_downloads(reinterpret_cast<void*>(handle),
                             ffi_rows.empty() ? nullptr : ffi_rows.data(),
                             ffi_rows.size());
}

static_assert(kGpuiSurfacePermissionAllowOnce ==
              TANGENT_SURFACE_FLAG_PERMISSION_ALLOW_ONCE);
static_assert(kGpuiSurfacePermissionQuiet ==
              TANGENT_SURFACE_FLAG_PERMISSION_QUIET);
static_assert(kGpuiSurfacePaneLeading == TANGENT_SURFACE_PANE_LEADING);
static_assert(kGpuiSurfacePaneTrailing == TANGENT_SURFACE_PANE_TRAILING);
static_assert(kGpuiSurfacePanePeek == TANGENT_SURFACE_PANE_PEEK);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kPermission) ==
              TANGENT_SURFACE_KIND_PERMISSION);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kExtensionInstall) ==
              TANGENT_SURFACE_KIND_EXTENSION_INSTALL);
static_assert(kGpuiSurfaceItemExtensionPermission ==
              TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION);
static_assert(kGpuiSurfaceItemExtensionPermissionDetail ==
              TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kDeviceChooser) ==
              TANGENT_SURFACE_KIND_DEVICE_CHOOSER);
static_assert(kGpuiSurfaceItemChooserOption ==
              TANGENT_SURFACE_ITEM_CHOOSER_OPTION);
static_assert(kGpuiSurfaceItemChooserEmptyText ==
              TANGENT_SURFACE_ITEM_CHOOSER_EMPTY_TEXT);
static_assert(kGpuiSurfaceItemChooserAdapterMessage ==
              TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE);
static_assert(kGpuiSurfaceItemChooserAdapterLink ==
              TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_LINK);
static_assert(kGpuiSurfaceItemConnected == TANGENT_SURFACE_ITEM_FLAG_CONNECTED);
static_assert(kGpuiSurfaceItemPaired == TANGENT_SURFACE_ITEM_FLAG_PAIRED);
static_assert(kGpuiSurfaceItemSignalShift ==
              TANGENT_SURFACE_ITEM_SIGNAL_SHIFT);
static_assert(kGpuiSurfaceChooserMultiple ==
              TANGENT_SURFACE_FLAG_CHOOSER_MULTIPLE);
static_assert(kGpuiSurfaceChooserChoosable ==
              TANGENT_SURFACE_FLAG_CHOOSER_CHOOSABLE);
static_assert(kGpuiSurfaceChooserOkWithoutChoice ==
              TANGENT_SURFACE_FLAG_CHOOSER_OK_WITHOUT_CHOICE);
static_assert(kGpuiSurfaceChooserRescan == TANGENT_SURFACE_FLAG_CHOOSER_RESCAN);
static_assert(kGpuiSurfaceChooserSearching ==
              TANGENT_SURFACE_FLAG_CHOOSER_SEARCHING);
static_assert(kGpuiSurfaceChooserAdapterOff ==
              TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_OFF);
static_assert(kGpuiSurfaceChooserAdapterUnauthorized ==
              TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kHttpAuth) ==
              TANGENT_SURFACE_KIND_HTTP_AUTH);
static_assert(kGpuiSurfaceItemAuthSavedCredential ==
              TANGENT_SURFACE_ITEM_AUTH_SAVED_CREDENTIAL);
static_assert(kGpuiSurfaceAuthProxy == TANGENT_SURFACE_FLAG_AUTH_PROXY);
static_assert(kGpuiSurfaceAuthNotPrivate ==
              TANGENT_SURFACE_FLAG_AUTH_NOT_PRIVATE);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kDownloadWarning) ==
              TANGENT_SURFACE_KIND_DOWNLOAD_WARNING);
static_assert(kGpuiSurfaceItemDownloadSummary ==
              TANGENT_SURFACE_ITEM_DOWNLOAD_SUMMARY);
static_assert(kGpuiSurfaceItemDownloadDetail ==
              TANGENT_SURFACE_ITEM_DOWNLOAD_DETAIL);
static_assert(kGpuiSurfaceItemDownloadAction ==
              TANGENT_SURFACE_ITEM_DOWNLOAD_ACTION);
static_assert(kGpuiSurfaceItemProminent == TANGENT_SURFACE_ITEM_FLAG_PROMINENT);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kInfoBar) ==
              TANGENT_SURFACE_KIND_INFOBAR);
static_assert(kGpuiSurfaceItemInfoBarMessage ==
              TANGENT_SURFACE_ITEM_INFOBAR_MESSAGE);
static_assert(kGpuiSurfaceItemInfoBarLink == TANGENT_SURFACE_ITEM_INFOBAR_LINK);
static_assert(kGpuiSurfaceInfoBarCloseable ==
              TANGENT_SURFACE_FLAG_INFOBAR_CLOSEABLE);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kFind) ==
              TANGENT_SURFACE_KIND_FIND);
static_assert(kGpuiSurfaceItemFindText == TANGENT_SURFACE_ITEM_FIND_TEXT);
static_assert(kGpuiSurfaceItemFindFocus == TANGENT_SURFACE_ITEM_FIND_FOCUS);
static_assert(kGpuiSurfaceItemFindMatches == TANGENT_SURFACE_ITEM_FIND_MATCHES);
static_assert(kGpuiSurfaceItemFindActive == TANGENT_SURFACE_ITEM_FIND_ACTIVE);
static_assert(kGpuiSurfaceFindFinal == TANGENT_SURFACE_FLAG_FIND_FINAL);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kPasswordSave) ==
              TANGENT_SURFACE_KIND_PASSWORD_SAVE);
static_assert(kGpuiSurfaceItemPasswordUsername ==
              TANGENT_SURFACE_ITEM_PASSWORD_USERNAME);
static_assert(kGpuiSurfaceItemPasswordAction ==
              TANGENT_SURFACE_ITEM_PASSWORD_ACTION);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kSadTab) ==
              TANGENT_SURFACE_KIND_SAD_TAB);
static_assert(kGpuiSurfaceItemSadTabMessage ==
              TANGENT_SURFACE_ITEM_SAD_TAB_MESSAGE);
static_assert(kGpuiSurfaceItemSadTabSubMessage ==
              TANGENT_SURFACE_ITEM_SAD_TAB_SUB_MESSAGE);
static_assert(kGpuiSurfaceItemSadTabErrorCode ==
              TANGENT_SURFACE_ITEM_SAD_TAB_ERROR_CODE);
static_assert(kGpuiSurfaceItemSadTabLink == TANGENT_SURFACE_ITEM_SAD_TAB_LINK);
static_assert(static_cast<uint32_t>(GpuiSurfaceKind::kContentChip) ==
              TANGENT_SURFACE_KIND_CONTENT_CHIP);
static_assert(kGpuiSurfaceItemChipTooltip == TANGENT_SURFACE_ITEM_CHIP_TOOLTIP);
static_assert(kGpuiSurfaceItemChipMessage == TANGENT_SURFACE_ITEM_CHIP_MESSAGE);
static_assert(kGpuiSurfaceItemChipEntry == TANGENT_SURFACE_ITEM_CHIP_ENTRY);
static_assert(kGpuiSurfaceItemChipManage == TANGENT_SURFACE_ITEM_CHIP_MANAGE);
static_assert(kGpuiSurfaceChipModifiable ==
              TANGENT_SURFACE_FLAG_CHIP_MODIFIABLE);
static_assert(kGpuiSurfaceItemChipDone == TANGENT_SURFACE_ITEM_CHIP_DONE);
static_assert(kGpuiSurfaceChipOpen == TANGENT_SURFACE_FLAG_CHIP_OPEN);
static_assert(kGpuiSurfaceChipAllowSelected ==
              TANGENT_SURFACE_FLAG_CHIP_ALLOW_SELECTED);

GpuiSurfaceInfo::GpuiSurfaceInfo() = default;
GpuiSurfaceInfo::GpuiSurfaceInfo(GpuiSurfaceInfo&&) = default;
GpuiSurfaceInfo& GpuiSurfaceInfo::operator=(GpuiSurfaceInfo&&) = default;
GpuiSurfaceInfo::~GpuiSurfaceInfo() = default;

void SetSurfacesGpuiMac(uintptr_t handle,
                        const std::vector<GpuiSurfaceInfo>& surfaces) {
  if (!handle) {
    return;
  }
  // `surfaces` outlives the call and Rust copies during it, so the FFI rows
  // point straight into it; only the item arrays need building.
  std::vector<std::vector<TangentSurfaceItem>> items(surfaces.size());
  std::vector<TangentSurfaceInfo> rows;
  rows.reserve(surfaces.size());
  for (size_t i = 0; i < surfaces.size(); ++i) {
    const GpuiSurfaceInfo& surface = surfaces[i];
    for (const GpuiSurfaceItem& item : surface.items) {
      items[i].push_back({.kind = item.kind,
                          .flags = item.flags,
                          .key = item.key,
                          .text = item.text.c_str()});
    }
    TangentSurfaceInfo row = {};
    row.id = surface.id;
    row.pane = surface.pane;
    row.kind = static_cast<uint32_t>(surface.kind);
    row.flags = surface.flags;
    row.origin = surface.origin.c_str();
    row.secondary_origin = surface.secondary_origin.c_str();
    row.title = surface.title.c_str();
    row.primary_label = surface.primary_label.c_str();
    row.secondary_label = surface.secondary_label.c_str();
    row.items = items[i].empty() ? nullptr : items[i].data();
    row.item_count = items[i].size();
    row.icon_png = surface.icon_png.empty() ? nullptr : surface.icon_png.data();
    row.icon_png_len = surface.icon_png.size();
    rows.push_back(row);
  }
  RunTestHook(g_surfaces_push_callback_for_testing, handle, surfaces);
  g_api.window_set_surfaces(reinterpret_cast<void*>(handle),
                            rows.empty() ? nullptr : rows.data(), rows.size());
}

void SetExtensionActionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiExtensionActionInfo>& actions) {
  if (!handle) {
    return;
  }

  // Points into `actions`, which outlives the call (Rust copies during it).
  std::vector<TangentExtensionActionInfo> ffi_actions;
  ffi_actions.reserve(actions.size());
  for (const auto& action : actions) {
    TangentExtensionActionInfo ffi_action;
    ffi_action.id = action.id.c_str();
    ffi_action.title = action.title.c_str();
    ffi_action.icon_png =
        action.icon_png.empty() ? nullptr : action.icon_png.data();
    ffi_action.icon_png_len = action.icon_png.size();
    ffi_action.badge = action.badge.c_str();
    ffi_action.pinned = action.pinned;
    ffi_actions.push_back(ffi_action);
  }

  g_api.window_set_extension_actions(
      reinterpret_cast<void*>(handle),
      ffi_actions.empty() ? nullptr : ffi_actions.data(), ffi_actions.size());
}

void PerformHapticGpuiMac(const std::string& pattern) {
  NSHapticFeedbackPattern ns_pattern = NSHapticFeedbackPatternGeneric;
  if (pattern == "alignment") {
    ns_pattern = NSHapticFeedbackPatternAlignment;
  } else if (pattern == "level_change") {
    ns_pattern = NSHapticFeedbackPatternLevelChange;
  }
  // performanceTime:Now — GPUI fires these exactly when the interaction
  // crosses a boundary, not speculatively.
  [[NSHapticFeedbackManager defaultPerformer]
      performFeedbackPattern:ns_pattern
             performanceTime:NSHapticFeedbackPerformanceTimeNow];
}

// ===== Agent endpoint (tangent_agent_bridge.h) =====
// Process-global: no window handle stands in for a successful load, so every
// call asks GpuiBridgeReady() first.

std::optional<int32_t> StartAgentEndpointGpuiMac(
    const AgentEndpointConfig& config,
    const AgentBridgeCallbacks& callbacks) {
  if (!LoadGpuiBridgeDylib() || !GpuiBridgeReady()) {
    return std::nullopt;
  }
  return g_api.agent_start(
      config.user_data_dir.value().c_str(), config.product.c_str(),
      config.revision.c_str(), config.user_agent.c_str(),
      config.js_version.c_str(), callbacks.attach, callbacks.dispatch,
      callbacks.detach, callbacks.open_tab, callbacks.close_tab);
}

void SetAgentTabsGpuiMac(std::string_view json) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.agent_set_tabs(reinterpret_cast<const uint8_t*>(json.data()),
                       json.size());
}

void AgentAttachedGpuiMac(uint64_t attach, bool ok) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.agent_attached(attach, ok);
}

void AgentMessageGpuiMac(uint64_t attach, base::span<const uint8_t> json) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.agent_message(attach, json.data(), json.size());
}

void AgentDetachedGpuiMac(uint64_t attach) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.agent_detached(attach);
}

void AgentOpenedGpuiMac(uint64_t request,
                        std::string_view tab_id,
                        std::string_view target_id,
                        std::string_view space_id,
                        std::optional<std::string_view> error) {
  if (!GpuiBridgeReady()) {
    return;
  }
  const std::string tab(tab_id);
  const std::string target(target_id);
  const std::string space(space_id);
  const std::optional<std::string> why =
      error ? std::optional<std::string>(*error) : std::nullopt;
  g_api.agent_opened(request, tab.c_str(), target.c_str(), space.c_str(),
                     why ? why->c_str() : nullptr);
}

void AgentClosedGpuiMac(uint64_t request, bool ok) {
  if (!GpuiBridgeReady()) {
    return;
  }
  g_api.agent_closed(request, ok);
}

void AgentAnswerPairingGpuiMac(uint64_t prompt,
                               std::optional<std::string_view> profile_key,
                               bool sealed) {
  if (!GpuiBridgeReady()) {
    return;
  }
  const std::optional<std::string> profile =
      profile_key ? std::optional<std::string>(*profile_key) : std::nullopt;
  g_api.agent_answer_pairing(prompt, profile ? profile->c_str() : nullptr,
                             sealed);
}

uint64_t AgentPendingPromptGpuiMac() {
  if (!GpuiBridgeReady()) {
    return 0;
  }
  return g_api.agent_pending_prompt();
}

void AgentSelectionGpuiMac(std::string_view target_id,
                           std::optional<gfx::RectF> bounds) {
  if (!GpuiBridgeReady()) {
    return;
  }
  const std::string target(target_id);
  const gfx::RectF rect = bounds.value_or(gfx::RectF());
  g_api.agent_selection(target.c_str(), bounds.has_value(), rect.x(), rect.y(),
                        rect.width(), rect.height());
}

std::string AgentIndicatorsGpuiMac(std::string_view target_id) {
  if (!GpuiBridgeReady()) {
    return std::string();
  }
  const std::string target(target_id);
  const size_t length = g_api.agent_indicators(target.c_str(), nullptr, 0);
  if (length == 0) {
    return std::string();
  }
  // The indicators can change between the two calls; a longer answer the
  // second time is read again rather than truncated.
  std::string json(length + 1, '\0');
  const size_t written =
      g_api.agent_indicators(target.c_str(), json.data(), json.size());
  if (written != length) {
    return AgentIndicatorsGpuiMac(target_id);
  }
  json.resize(written);
  return json;
}

}  // namespace tangent
