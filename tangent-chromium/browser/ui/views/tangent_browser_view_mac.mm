// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <dlfcn.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <string_view>
#include <type_traits>
#include <utility>

#include "base/apple/bundle_locations.h"
#include "base/check_is_test.h"
#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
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
// Colorless blur backdrop for Landing and whole-frame space glass. Lives at
// the BACK of the same content view (below this host view and web content), so
// it only ever shows through GPUI transparency (and Landing's transparent
// content layer) — never over live web content. Weak: the content view owns it.
@property(nonatomic, weak) NSVisualEffectView* backdropView;
// Colorless, click-through backdrop for the frontmost floating GPUI overlay.
// It is a sibling immediately below this Metal host and above web content.
@property(nonatomic, weak) NSView* overlayGlassPanel;
@property(nonatomic, assign) BOOL overlayUsesGlassEffect;
@property(nonatomic, assign) BOOL tangentEmpty;
@property(nonatomic, assign) CGFloat themeTranslucency;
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
@synthesize backdropView = _backdropView;
@synthesize overlayGlassPanel = _overlayGlassPanel;
@synthesize overlayUsesGlassEffect = _overlayUsesGlassEffect;
@synthesize tangentEmpty = _tangentEmpty;
@synthesize themeTranslucency = _themeTranslucency;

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

namespace tangent {

GpuiTabInfo::GpuiTabInfo() = default;
GpuiTabInfo::~GpuiTabInfo() = default;
GpuiTabInfo::GpuiTabInfo(const GpuiTabInfo&) = default;
GpuiTabInfo& GpuiTabInfo::operator=(const GpuiTabInfo&) = default;
GpuiTabInfo::GpuiTabInfo(GpuiTabInfo&&) = default;
GpuiTabInfo& GpuiTabInfo::operator=(GpuiTabInfo&&) = default;

GpuiSpaceInfo::GpuiSpaceInfo() = default;
GpuiSpaceInfo::~GpuiSpaceInfo() = default;
GpuiSpaceInfo::GpuiSpaceInfo(const GpuiSpaceInfo&) = default;
GpuiSpaceInfo& GpuiSpaceInfo::operator=(const GpuiSpaceInfo&) = default;

GpuiSavedTabInfo::GpuiSavedTabInfo() = default;
GpuiSavedTabInfo::~GpuiSavedTabInfo() = default;
GpuiSavedTabInfo::GpuiSavedTabInfo(const GpuiSavedTabInfo&) = default;
GpuiSavedTabInfo& GpuiSavedTabInfo::operator=(const GpuiSavedTabInfo&) =
    default;
GpuiSavedTabInfo::GpuiSavedTabInfo(GpuiSavedTabInfo&&) = default;
GpuiSavedTabInfo& GpuiSavedTabInfo::operator=(GpuiSavedTabInfo&&) = default;

GpuiArchivedTabInfo::GpuiArchivedTabInfo() = default;
GpuiArchivedTabInfo::~GpuiArchivedTabInfo() = default;
GpuiArchivedTabInfo::GpuiArchivedTabInfo(const GpuiArchivedTabInfo&) = default;
GpuiArchivedTabInfo& GpuiArchivedTabInfo::operator=(
    const GpuiArchivedTabInfo&) = default;
GpuiArchivedTabInfo::GpuiArchivedTabInfo(GpuiArchivedTabInfo&&) = default;
GpuiArchivedTabInfo& GpuiArchivedTabInfo::operator=(GpuiArchivedTabInfo&&) =
    default;

GpuiExtensionActionInfo::GpuiExtensionActionInfo() = default;
GpuiExtensionActionInfo::~GpuiExtensionActionInfo() = default;
GpuiExtensionActionInfo::GpuiExtensionActionInfo(
    const GpuiExtensionActionInfo&) = default;
GpuiExtensionActionInfo& GpuiExtensionActionInfo::operator=(
    const GpuiExtensionActionInfo&) = default;
GpuiExtensionActionInfo::GpuiExtensionActionInfo(GpuiExtensionActionInfo&&) =
    default;
GpuiExtensionActionInfo& GpuiExtensionActionInfo::operator=(
    GpuiExtensionActionInfo&&) = default;

namespace {

// FFI structs matching tangent-ui's TabInfo/SpaceInfo (v2). Natural
// alignment: Rust's #[repr(C)] structs are NOT packed — a pack(1) here
// mismatches the array stride and every element after the first reads
// garbage (crashed in session restore on first boot).
struct FFITabInfo {
  uint8_t id[16];
  const char* title;
  const char* url;
  const char* favicon_url;
  const uint8_t* favicon_png;
  size_t favicon_png_len;
  bool is_pinned;
  bool is_loading;
  bool is_audible;
  bool is_muted;
  // Appended LAST with natural alignment (uint32_t). Rust's #[repr(C)] mirror
  // adds the matching trailing field; never pack(1).
  uint32_t split_group;
  // Reader mode flag; appended after split_group (natural alignment).
  // Rust's #[repr(C)] mirror adds the matching trailing bool; never pack(1).
  bool is_reader;
  // Owning space UUID bytes; appended LAST (append-only ABI, natural
  // alignment). Rust's #[repr(C)] mirror adds the matching trailing
  // [u8; 16]; never pack(1).
  uint8_t space_id[16];
  // Runtime profile identity; appended LAST (append-only ABI). Rust copies
  // during the call.
  const char* profile_key;
};
struct FFISpaceInfo {
  uint8_t id[16];
  const char* name;
  const char* icon;
  const char* profile_id;
  const char* profile_name;
  uint32_t seed_colors[3];
  float grain;
  uint8_t appearance;
  float translucency;
};
struct FFIProfileInfo {
  const char* key;
  const char* name;
};
struct FFISavedTabInfo {
  uint8_t id[16];
  const char* title;
  const char* url;
  const uint8_t* favicon_png;
  size_t favicon_png_len;
  uint8_t space_id[16];
  // Durable tab binding (all-zero = none). See GpuiSavedTabInfo::tab_id: the
  // wire carries this FACT, and Rust derives loaded/active from it.
  uint8_t tab_id[16];
  bool is_favorite;
  uint32_t favorite_index;
  // Folder projection; appended LAST (append-only ABI, natural alignment).
  // Rust's #[repr(C)] mirror appends the matching trailing bool + u8;
  // never pack(1).
  bool is_folder;
  uint8_t depth;
  const char* icon;
  // Primitive BookmarkModel owner identity; appended LAST (append-only ABI).
  const char* profile_key;
  bool has_peek;
  bool peek_is_loading;
  const uint8_t* peek_favicon_png;
  size_t peek_favicon_png_len;
};
struct FFIPeekInfo {
  uint64_t generation;
  uint8_t anchor_tab_id[16];
  uint8_t peek_tab_id[16];
  const char* profile_key;
  const char* title;
  const char* url;
  const uint8_t* favicon_png;
  size_t favicon_png_len;
  bool is_loading;
  bool is_audible;
  bool is_muted;
};
// Matches tangent-ui's ArchivedTabInfo (two pointers, a byte pointer, a
// length); natural alignment, NOT packed.
struct FFIArchivedTabInfo {
  const char* title;
  const char* url;
  const uint8_t* favicon_png;
  size_t favicon_png_len;
};
// Matches tangent-ui's ReadingListEntry. Natural alignment (two pointers, a
// bool, then an i64) — NOT packed; Rust's #[repr(C)] is not packed either.
// Field-for-field: url@0, title@8, is_read@16 (7 bytes pad), added_time@24;
// size 32, align 8.
struct FFIReadingListEntry {
  const char* url;
  const char* title;
  bool is_read;
  int64_t added_time_unix_sec;
};
// Matches tangent-ui's PaletteSuggestionInfo. Natural alignment (two pointers
// then a uint8_t) — NOT packed; Rust's #[repr(C)] is not packed either.
struct FFIPaletteSuggestion {
  const char* title;
  const char* url;
  uint8_t kind;  // 0 url, 1 search, 2 history
};
// Matches tangent-ui's ExtensionActionInfo. Natural alignment (never packed):
// two char*, a byte pointer + length, a char*, then a trailing bool. Rust's
// #[repr(C)] mirror matches field-for-field.
struct FFIExtensionActionInfo {
  const char* id;
  const char* title;
  const uint8_t* icon_png;
  size_t icon_png_len;
  const char* badge;
  bool has_popup;
  bool pinned;
};
// Matches tangent-ui's HistoryEntry FFI row. Natural alignment (three pointers
// then an i64) — NOT packed; Rust's #[repr(C)] is not packed either.
// Field-for-field: url@0, title@8, host@16, visit_time@24; size 32, align 8.
struct FFIHistoryEntry {
  const char* url;
  const char* title;
  const char* host;
  int64_t visit_time_unix_sec;
};
// Matches tangent-ui's DownloadRowInfo FFI row (Downloads library panel — the
// plural list push, NOT the singular pill's WindowSetDownloadFn above). Natural
// alignment: filename@0, kind@8, host@16, path@24, time@32, id@40, then the
// trailing icon blob icon_png@48 / icon_png_len@56; size 64, align 8. Strings
// and icon bytes are C++-owned and only valid for the duration of the call.
struct FFIDownloadRow {
  const char* filename;
  const char* kind;
  const char* host;
  const char* path;
  int64_t time_unix_sec;
  uint32_t id;
  // File-type icon as 32x32 PNG bytes (nullptr/0 when unavailable). Appended
  // LAST so the leading layout is unchanged; the Rust #[repr(C)] mirror appends
  // the same two fields to match.
  const uint8_t* icon_png;
  size_t icon_png_len;
};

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
#undef TANGENT_ABI_TYPE_TAG

// Mouse kinds / modifier bits per the FFI contract.
enum : uint32_t {
  kMouseDown = 0,
  kMouseUp = 1,
  kMouseMove = 2,
  kMouseScroll = 3,
  kMouseExited = 4,
};

using EventCallbackFn = void (*)(void* user_data, const char* event_json);
using ContentBoundsCallbackFn =
    void (*)(void* user_data, int32_t, int32_t, int32_t, int32_t, int32_t);
using PeekBoundsCallbackFn = void (*)(void* user_data,
                                      int32_t,
                                      int32_t,
                                      int32_t,
                                      int32_t,
                                      int32_t);

using InitFn = int32_t (*)();
using SetSpacesFn = void (*)(const FFISpaceInfo* spaces, size_t count);
using SetProfilesFn = void (*)(const FFIProfileInfo* profiles,
                               size_t count,
                               const char* default_profile_key);
// Tabs, saved tabs, and the active space are PER-WINDOW: windows can host
// different profiles, so each pushes its own view of the world.
using WindowSetTabsFn = void (*)(void* window,
                                 const FFITabInfo* tabs,
                                 size_t count);
using WindowSetSavedTabsFn = void (*)(void* window,
                                      const FFISavedTabInfo* tabs,
                                      size_t count);
using WindowSetPeekFn = void (*)(void* window, const FFIPeekInfo* info);
using WindowSetPeekBoundsCallbackFn =
    void (*)(void* window, PeekBoundsCallbackFn callback);
using WindowSetArchivedTabsFn = void (*)(void* window,
                                         const FFIArchivedTabInfo* tabs,
                                         size_t count);
using WindowSetReadingListFn = void (*)(void* window,
                                        const FFIReadingListEntry* entries,
                                        size_t count);
using WindowSetActiveSpaceFn = void (*)(void* window, const uint8_t* space_id);
using WindowSetSealedSpaceFn =
    void (*)(void* window, const uint8_t* space_id, bool sealed);
using WindowSetSpaceSelectionRequestResultFn = void (*)(void* window,
                                                        const char* space_id,
                                                        uint8_t outcome);
using WindowSetSpaceDraftResultFn = void (*)(void* window,
                                             uint64_t generation,
                                             const char* error);
using WindowOpenProfileCreationFn = void (*)(void* window,
                                             const char* space_id);
using WindowSetProfileCreationResultFn = void (*)(void* window,
                                                  uint64_t generation,
                                                  const char* profile_key,
                                                  const char* profile_name,
                                                  const char* error);
using WindowSetSidebarWidthFn = void (*)(void* window, double width);
using WindowSetUrlBarColorFn = void (*)(void* window, uint32_t rgba);
using WindowSetFullscreenFn = void (*)(void* window, bool fullscreen);
using WindowSetNavStateFn = void (*)(void* window,
                                     bool can_go_back,
                                     bool can_go_forward);
using WindowSetDisplayedLoadingFn = void (*)(void* window,
                                             bool loading,
                                             bool is_reload);
using WindowSetZoomFn = void (*)(void* window, int32_t percent);
using WindowSetLocalHourFn = void (*)(void* window, uint8_t hour);
using WindowSetDownloadFn = void (*)(void* window,
                                     const char* filename,
                                     float progress,
                                     uint8_t state);
using CreateWindowFn = void* (*)(void* parent_view,
                                 double width,
                                 double height,
                                 double scale_factor,
                                 bool sealed_ephemeral,
                                 void* user_data,
                                 EventCallbackFn event_callback,
                                 ContentBoundsCallbackFn bounds_callback);
using DestroyWindowFn = void (*)(void* window);
using WindowOnFrameFn = bool (*)(void* window);
using WindowResizedFn = void (*)(void* window, double width, double height);
using WindowSetScaleFn = void (*)(void* window, double scale);
using WindowSetActiveFn = void (*)(void* window, bool active);
using WindowSetAppearanceFn = void (*)(void* window, bool dark);
using VersionFn = const char* (*)();
using AbiFingerprintFn = uint64_t (*)();
using WindowHandleMouseFn = bool (*)(void* window,
                                     uint32_t kind,
                                     double x,
                                     double y,
                                     uint32_t button,
                                     uint32_t modifiers,
                                     uint32_t click_count,
                                     double delta_x,
                                     double delta_y);
using WindowHandleKeyFn = bool (*)(void* window,
                                   bool is_down,
                                   const char* key,
                                   const char* key_char,
                                   uint32_t modifiers,
                                   bool is_held);
using WindowSetActiveTabFn = void (*)(void* window,
                                      const uint8_t* tab_id,
                                      const char* profile_key);
using WindowSetUrlTextFn = void (*)(void* window, const char* url);
using WindowBeginSpaceRenameFn = void (*)(void* window, const char* space_id);
using WindowBeginSpaceIconPickerFn = void (*)(void* window,
                                              const char* space_id);
using WindowBeginSavedFolderIconPickerFn = void (*)(void* window,
                                                    const char* folder_id,
                                                    const char* profile_key,
                                                    const char* space_id);
using WindowOpenThemePickerFn = void (*)(void* window, const char* space_id);
using WindowBeginTabRenameFn = void (*)(void* window,
                                        const char* tab_id,
                                        const char* profile_key);
using WindowBeginSavedFolderRenameFn = void (*)(void* window,
                                                const char* folder_id,
                                                const char* profile_key,
                                                const char* space_id);
using WindowBeginSavedTabRenameFn = void (*)(void* window,
                                             const char* saved_id,
                                             const char* profile_key,
                                             const char* space_id);
using WindowOpenPaletteFn = void (*)(void* window, uint8_t mode);
using WindowClosePaletteFn = void (*)(void* window);
using WindowCloseTransientUiFn = void (*)(void* window);
using WindowSetGhostFn = void (*)(void* window,
                                  const char* profile_key,
                                  const char* tab_uuid,
                                  const char* title);
using WindowSetRemoteActiveFn = void (*)(void* window,
                                         const char* profile_key,
                                         const char* tab_uuid,
                                         const char* title,
                                         const uint8_t* favicon_png,
                                         size_t favicon_png_len);
using WindowClearGhostFn = void (*)(void* window);
using WindowSetEmptyFn = void (*)(void* window, bool empty);
using WindowSetContentFrameFn = void (*)(void* window, void* io_surface);
using WindowToggleSidebarFn = void (*)(void* window);
using WindowSetPaletteSuggestionsFn =
    void (*)(void* window, const FFIPaletteSuggestion* items, size_t count);
using WindowSetExtensionActionsFn =
    void (*)(void* window, const FFIExtensionActionInfo* actions, size_t count);
using WindowSetMediaFn = void (*)(void* window,
                                  const uint8_t* tab_id,
                                  const char* profile_key,
                                  const char* title,
                                  bool playing,
                                  bool can_previous,
                                  bool can_next,
                                  const uint8_t* artwork_png,
                                  size_t artwork_png_len);
// History browse panel: flat result array + two local-time scalars (start of
// today, local, unix secs; today's civil date packed yyyymmdd) so GPUI buckets
// by day without any timezone logic (the greeting's host-owns-local-time rule).
using WindowSetHistoryFn = void (*)(void* window,
                                    const FFIHistoryEntry* entries,
                                    size_t count,
                                    int64_t local_midnight_unix_sec,
                                    uint32_t today_ymd);
// Downloads library panel: flat, newest-first, pre-filtered row array. GPUI
// does its own date bucketing from each row's time_unix_sec (same
// host-owns-truth contract as History, but the panel groups relative-to-now so
// no extra scalars).
using WindowSetDownloadsListFn = void (*)(void* window,
                                          const FFIDownloadRow* rows,
                                          size_t count);
// The dylib's resolved function-pointer surface: one member per exported
// symbol, each named after its symbol minus the "tangent_gpui_" prefix
// (kApiSymbols in LoadGpuiBridgeDylib relies on this). Optional symbols the
// dylib omits stay null, so every call site null-checks its member.
struct TangentGpuiApi {
  // Required (LoadGpuiBridgeDylib fails without them): the create/destroy/
  // frame/input core.
  InitFn init = nullptr;
  CreateWindowFn create_window = nullptr;
  DestroyWindowFn destroy_window = nullptr;
  WindowOnFrameFn window_on_frame = nullptr;
  WindowHandleMouseFn window_handle_mouse = nullptr;
  WindowHandleKeyFn window_handle_key = nullptr;
  // Optional: state pushes and UI nudges degrade to no-ops when missing.
  SetSpacesFn set_spaces = nullptr;
  SetProfilesFn set_profiles = nullptr;
  WindowSetTabsFn window_set_tabs = nullptr;
  WindowSetSavedTabsFn window_set_saved_tabs = nullptr;
  WindowSetPeekFn window_set_peek = nullptr;
  WindowSetPeekBoundsCallbackFn window_set_peek_bounds_callback = nullptr;
  WindowSetArchivedTabsFn window_set_archived_tabs = nullptr;
  WindowSetReadingListFn window_set_reading_list = nullptr;
  WindowSetActiveSpaceFn window_set_active_space = nullptr;
  WindowSetSealedSpaceFn window_set_sealed_space = nullptr;
  WindowSetSpaceSelectionRequestResultFn
      window_set_space_selection_request_result = nullptr;
  WindowSetSpaceDraftResultFn window_set_space_draft_result = nullptr;
  WindowOpenProfileCreationFn window_open_profile_creation = nullptr;
  WindowSetProfileCreationResultFn window_set_profile_creation_result = nullptr;
  WindowSetSidebarWidthFn window_set_sidebar_width = nullptr;
  WindowSetNavStateFn window_set_nav_state = nullptr;
  WindowSetDisplayedLoadingFn window_set_displayed_loading = nullptr;
  WindowSetZoomFn window_set_zoom = nullptr;
  WindowSetLocalHourFn window_set_local_hour = nullptr;
  WindowSetUrlBarColorFn window_set_url_bar_color = nullptr;
  WindowSetFullscreenFn window_set_fullscreen = nullptr;
  WindowSetDownloadFn window_set_download = nullptr;
  WindowResizedFn window_resized = nullptr;
  WindowSetScaleFn window_set_scale = nullptr;
  WindowSetActiveFn window_set_active = nullptr;
  WindowSetAppearanceFn window_set_appearance = nullptr;
  VersionFn version = nullptr;
  AbiFingerprintFn abi_fingerprint = nullptr;
  WindowSetActiveTabFn window_set_active_tab = nullptr;
  WindowSetUrlTextFn window_set_url_text = nullptr;
  WindowBeginSpaceRenameFn window_begin_space_rename = nullptr;
  WindowBeginSpaceIconPickerFn window_begin_space_icon_picker = nullptr;
  WindowBeginSavedFolderIconPickerFn window_begin_saved_folder_icon_picker =
      nullptr;
  WindowOpenThemePickerFn window_open_theme_picker = nullptr;
  WindowBeginTabRenameFn window_begin_tab_rename = nullptr;
  WindowBeginSavedFolderRenameFn window_begin_saved_folder_rename = nullptr;
  WindowBeginSavedTabRenameFn window_begin_saved_tab_rename = nullptr;
  WindowOpenPaletteFn window_open_palette = nullptr;
  WindowClosePaletteFn window_close_palette = nullptr;
  WindowCloseTransientUiFn window_close_transient_ui = nullptr;
  WindowSetGhostFn window_set_ghost = nullptr;
  WindowSetRemoteActiveFn window_set_remote_active = nullptr;
  WindowClearGhostFn window_clear_ghost = nullptr;
  WindowSetEmptyFn window_set_empty = nullptr;
  WindowSetContentFrameFn window_set_content_frame = nullptr;
  WindowToggleSidebarFn window_toggle_sidebar = nullptr;
  WindowSetPaletteSuggestionsFn window_set_palette_suggestions = nullptr;
  WindowSetExtensionActionsFn window_set_extension_actions = nullptr;
  WindowSetMediaFn window_set_media = nullptr;
  WindowSetHistoryFn window_set_history = nullptr;
  WindowSetDownloadsListFn window_set_downloads = nullptr;
};

void* g_dylib_handle = nullptr;
TangentGpuiApi g_api;
base::NoDestructor<base::RepeatingCallback<void(double)>>
    g_backing_scale_callback_for_testing;
base::NoDestructor<base::RepeatingCallback<void(size_t)>>
    g_tabs_push_callback_for_testing;
base::NoDestructor<
    base::RepeatingCallback<void(const std::vector<GpuiSavedTabInfo>&)>>
    g_saved_tabs_push_callback_for_testing;
base::NoDestructor<base::RepeatingCallback<void(size_t)>>
    g_spaces_push_callback_for_testing;
base::NoDestructor<base::RepeatingCallback<void(size_t)>>
    g_profiles_push_callback_for_testing;

// GPUI window handle -> host NSView, for palette-time mouse interception.
NSMutableDictionary<NSValue*, TangentGpuiHostView*>* g_host_views = nil;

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
  if (!handle || !g_api.window_handle_mouse) {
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
  if (kind == kMouseDown || kind == kMouseUp) {
    click_count = static_cast<uint32_t>([event clickCount]);
  } else if (kind == kMouseMove && button != UINT32_MAX) {
    click_count = 1;  // drag: tells GPUI which button is held
  } else if (kind == kMouseScroll || kind == kGpuiScrollKindBegan ||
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

  // One row per dylib symbol: name, typed store into g_api, required flag.
  // Member names match the symbol minus the "tangent_gpui_" prefix, so the
  // macro derives the name from the member token.
  struct ApiSymbol {
    const char* name;
    void (*store)(TangentGpuiApi& api, void* fn);
    bool required;
  };
#define TANGENT_GPUI_SYMBOL(member, is_required)                   \
  {                                                                \
    "tangent_gpui_" #member,                                       \
        [](TangentGpuiApi& api, void* fn) {                        \
          api.member = reinterpret_cast<decltype(api.member)>(fn); \
        },                                                         \
        is_required                                                \
  }
  static constexpr ApiSymbol kApiSymbols[] = {
      TANGENT_GPUI_SYMBOL(init, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(create_window, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(destroy_window, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_on_frame, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_handle_mouse, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_handle_key, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(set_spaces, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(set_profiles, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_tabs, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_saved_tabs, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_peek, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_set_peek_bounds_callback,
                          /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_set_archived_tabs, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_reading_list, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_active_space, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_sealed_space, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_set_space_selection_request_result,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_space_draft_result,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_open_profile_creation,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_profile_creation_result,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_sidebar_width, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_nav_state, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_displayed_loading,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_zoom, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_local_hour, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_url_bar_color, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_fullscreen, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_download, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_resized, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_scale, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_active, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_appearance, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(version, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(abi_fingerprint, /*is_required=*/true),
      TANGENT_GPUI_SYMBOL(window_set_active_tab, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_url_text, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_space_rename, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_space_icon_picker,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_saved_folder_icon_picker,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_open_theme_picker, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_tab_rename, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_saved_folder_rename,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_begin_saved_tab_rename,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_open_palette, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_close_palette, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_close_transient_ui, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_ghost, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_remote_active, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_clear_ghost, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_empty, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_content_frame, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_toggle_sidebar, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_palette_suggestions,
                          /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_extension_actions, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_media, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_history, /*is_required=*/false),
      TANGENT_GPUI_SYMBOL(window_set_downloads, /*is_required=*/false),
  };
#undef TANGENT_GPUI_SYMBOL

  bool required_ok = true;
  for (const ApiSymbol& symbol : kApiSymbols) {
    void* fn = dlsym(g_dylib_handle, symbol.name);
    symbol.store(g_api, fn);
    if (fn) {
      continue;
    }
    if (symbol.required) {
      LOG(ERROR) << "GPUI bridge missing required symbol: " << symbol.name;
      required_ok = false;
    } else {
      VLOG(1) << "GPUI bridge missing optional symbol: " << symbol.name;
    }
  }

  if (!required_ok) {
    g_api = TangentGpuiApi();
    dlclose(g_dylib_handle);
    g_dylib_handle = nullptr;
    return false;
  }

  // The version is part of the fail-closed handshake, not diagnostics: a
  // stale image can preserve the core symbols while changing behavioral
  // contracts that the layout fingerprint does not encode.
  constexpr std::string_view kExpectedVersion = "0.2.0";
  const char* dylib_version = g_api.version();
  if (!dylib_version || dylib_version != kExpectedVersion) {
    LOG(ERROR) << "GPUI bridge version mismatch: dylib reports "
               << (dylib_version ? dylib_version : "(null)")
               << ", browser expects " << kExpectedVersion
               << " (stale libtangent_ui.dylib?); refusing to bridge.";
    g_api = TangentGpuiApi();
    dlclose(g_dylib_handle);
    g_dylib_handle = nullptr;
    return false;
  }
  VLOG(1) << "GPUI bridge version " << dylib_version;

  // ABI fingerprint handshake: source-schema goldens plus actual named-field
  // offsets/type tags detect same-size semantic drift as well as stride drift.
  // A mismatched pair refuses to bridge before its first state push.
  {
    constexpr uint64_t kAbiSourceSchemaHashes[] = {
        0xde41ee99745787a0ull, 0xff49981e1efd703full, 0x0aeca1ab0467dedcull,
        0x7b21585720c8c8c9ull, 0x6bcd8b3633713f23ull,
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
    TANGENT_ABI_STRUCT(FFITabInfo);
    TANGENT_ABI_FIELD(FFITabInfo, id);
    TANGENT_ABI_FIELD(FFITabInfo, title);
    TANGENT_ABI_FIELD(FFITabInfo, url);
    TANGENT_ABI_FIELD(FFITabInfo, favicon_url);
    TANGENT_ABI_FIELD(FFITabInfo, favicon_png);
    TANGENT_ABI_FIELD(FFITabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(FFITabInfo, is_pinned);
    TANGENT_ABI_FIELD(FFITabInfo, is_loading);
    TANGENT_ABI_FIELD(FFITabInfo, is_audible);
    TANGENT_ABI_FIELD(FFITabInfo, is_muted);
    TANGENT_ABI_FIELD(FFITabInfo, split_group);
    TANGENT_ABI_FIELD(FFITabInfo, is_reader);
    TANGENT_ABI_FIELD(FFITabInfo, space_id);
    TANGENT_ABI_FIELD(FFITabInfo, profile_key);
    TANGENT_ABI_STRUCT(FFISpaceInfo);
    TANGENT_ABI_FIELD(FFISpaceInfo, id);
    TANGENT_ABI_FIELD(FFISpaceInfo, name);
    TANGENT_ABI_FIELD(FFISpaceInfo, icon);
    TANGENT_ABI_FIELD(FFISpaceInfo, profile_id);
    TANGENT_ABI_FIELD(FFISpaceInfo, profile_name);
    TANGENT_ABI_FIELD(FFISpaceInfo, seed_colors);
    TANGENT_ABI_FIELD(FFISpaceInfo, grain);
    TANGENT_ABI_FIELD(FFISpaceInfo, appearance);
    TANGENT_ABI_FIELD(FFISpaceInfo, translucency);
    TANGENT_ABI_STRUCT(FFISavedTabInfo);
    TANGENT_ABI_FIELD(FFISavedTabInfo, id);
    TANGENT_ABI_FIELD(FFISavedTabInfo, title);
    TANGENT_ABI_FIELD(FFISavedTabInfo, url);
    TANGENT_ABI_FIELD(FFISavedTabInfo, favicon_png);
    TANGENT_ABI_FIELD(FFISavedTabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(FFISavedTabInfo, space_id);
    TANGENT_ABI_FIELD(FFISavedTabInfo, tab_id);
    TANGENT_ABI_FIELD(FFISavedTabInfo, is_favorite);
    TANGENT_ABI_FIELD(FFISavedTabInfo, favorite_index);
    TANGENT_ABI_FIELD(FFISavedTabInfo, is_folder);
    TANGENT_ABI_FIELD(FFISavedTabInfo, depth);
    TANGENT_ABI_FIELD(FFISavedTabInfo, icon);
    TANGENT_ABI_FIELD(FFISavedTabInfo, profile_key);
    TANGENT_ABI_FIELD(FFISavedTabInfo, has_peek);
    TANGENT_ABI_FIELD(FFISavedTabInfo, peek_is_loading);
    TANGENT_ABI_FIELD(FFISavedTabInfo, peek_favicon_png);
    TANGENT_ABI_FIELD(FFISavedTabInfo, peek_favicon_png_len);
    TANGENT_ABI_STRUCT(FFIPeekInfo);
    TANGENT_ABI_FIELD(FFIPeekInfo, generation);
    TANGENT_ABI_FIELD(FFIPeekInfo, anchor_tab_id);
    TANGENT_ABI_FIELD(FFIPeekInfo, peek_tab_id);
    TANGENT_ABI_FIELD(FFIPeekInfo, profile_key);
    TANGENT_ABI_FIELD(FFIPeekInfo, title);
    TANGENT_ABI_FIELD(FFIPeekInfo, url);
    TANGENT_ABI_FIELD(FFIPeekInfo, favicon_png);
    TANGENT_ABI_FIELD(FFIPeekInfo, favicon_png_len);
    TANGENT_ABI_FIELD(FFIPeekInfo, is_loading);
    TANGENT_ABI_FIELD(FFIPeekInfo, is_audible);
    TANGENT_ABI_FIELD(FFIPeekInfo, is_muted);
    TANGENT_ABI_STRUCT(FFIArchivedTabInfo);
    TANGENT_ABI_FIELD(FFIArchivedTabInfo, title);
    TANGENT_ABI_FIELD(FFIArchivedTabInfo, url);
    TANGENT_ABI_FIELD(FFIArchivedTabInfo, favicon_png);
    TANGENT_ABI_FIELD(FFIArchivedTabInfo, favicon_png_len);
    TANGENT_ABI_STRUCT(FFIReadingListEntry);
    TANGENT_ABI_FIELD(FFIReadingListEntry, url);
    TANGENT_ABI_FIELD(FFIReadingListEntry, title);
    TANGENT_ABI_FIELD(FFIReadingListEntry, is_read);
    TANGENT_ABI_FIELD(FFIReadingListEntry, added_time_unix_sec);
    TANGENT_ABI_STRUCT(FFIPaletteSuggestion);
    TANGENT_ABI_FIELD(FFIPaletteSuggestion, title);
    TANGENT_ABI_FIELD(FFIPaletteSuggestion, url);
    TANGENT_ABI_FIELD(FFIPaletteSuggestion, kind);
    TANGENT_ABI_STRUCT(FFIExtensionActionInfo);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, id);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, title);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, icon_png);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, icon_png_len);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, badge);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, has_popup);
    TANGENT_ABI_FIELD(FFIExtensionActionInfo, pinned);
    TANGENT_ABI_STRUCT(FFIHistoryEntry);
    TANGENT_ABI_FIELD(FFIHistoryEntry, url);
    TANGENT_ABI_FIELD(FFIHistoryEntry, title);
    TANGENT_ABI_FIELD(FFIHistoryEntry, host);
    TANGENT_ABI_FIELD(FFIHistoryEntry, visit_time_unix_sec);
    TANGENT_ABI_STRUCT(FFIDownloadRow);
    TANGENT_ABI_FIELD(FFIDownloadRow, filename);
    TANGENT_ABI_FIELD(FFIDownloadRow, kind);
    TANGENT_ABI_FIELD(FFIDownloadRow, host);
    TANGENT_ABI_FIELD(FFIDownloadRow, path);
    TANGENT_ABI_FIELD(FFIDownloadRow, time_unix_sec);
    TANGENT_ABI_FIELD(FFIDownloadRow, id);
    TANGENT_ABI_FIELD(FFIDownloadRow, icon_png);
    TANGENT_ABI_FIELD(FFIDownloadRow, icon_png_len);
    TANGENT_ABI_STRUCT(FFIProfileInfo);
    TANGENT_ABI_FIELD(FFIProfileInfo, key);
    TANGENT_ABI_FIELD(FFIProfileInfo, name);
#undef TANGENT_ABI_FIELD
#undef TANGENT_ABI_STRUCT
    const uint64_t actual = g_api.abi_fingerprint();
    if (actual != expected) {
      LOG(ERROR) << "GPUI bridge ABI fingerprint mismatch: dylib reports 0x"
                 << std::hex << actual << ", browser expects 0x" << expected
                 << " — struct layouts disagree (stale libtangent_ui.dylib or "
                    "stale browser build); refusing to bridge.";
      g_api = TangentGpuiApi();
      dlclose(g_dylib_handle);
      g_dylib_handle = nullptr;
      return false;
    }
    VLOG(1) << "GPUI bridge ABI fingerprint OK";
  }

  if (int32_t result = g_api.init(); result != 0) {
    LOG(ERROR) << "GPUI init failed: " << result;
    g_api = TangentGpuiApi();
    dlclose(g_dylib_handle);
    g_dylib_handle = nullptr;
    return false;
  }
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
  if (!handle || !window || !g_api.window_set_scale) {
    return;
  }
  const double scale = [window backingScaleFactor];
  g_api.window_set_scale(handle, scale);
  if (*g_backing_scale_callback_for_testing) {
    g_backing_scale_callback_for_testing->Run(scale);
  }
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

void RemoveTrafficLightPositioner(void* handle) {
  NSValue* key = [NSValue valueWithPointer:handle];
  for (id token in g_traffic_light_observers[key]) {
    [NSNotificationCenter.defaultCenter removeObserver:token];
  }
  [g_traffic_light_observers removeObjectForKey:key];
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

  void* handle =
      g_api.create_window((__bridge void*)gpui_view, frame.size.width,
                          frame.size.height, [ns_window backingScaleFactor],
                          browser_view->browser()->profile()->IsOffTheRecord(),
                          browser_view, OnGpuiEvent, OnContentBoundsChanged);
  if (!handle) {
    LOG(ERROR) << "Failed to create GPUI window";
    [overlay_glass_panel removeFromSuperview];
    [gpui_view removeFromSuperview];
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

  TangentGpuiHostView* host_view = static_cast<TangentGpuiHostView*>(gpui_view);
  host_view.tangentHandle = handle;
  g_api.window_set_peek_bounds_callback(handle, OnPeekBoundsChanged);
  host_view.backdropView = backdrop_view;
  host_view.overlayGlassPanel = overlay_glass_panel;
  host_view.overlayUsesGlassEffect = overlay_uses_glass_effect;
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

  return reinterpret_cast<uintptr_t>(handle);
}

void DestroyGpuiBridgeMac(uintptr_t handle) {
  if (!handle) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  RemoveTrafficLightPositioner(reinterpret_cast<void*>(handle));
  TangentGpuiHostView* host_view = g_host_views[key];
  if (host_view) {
    [host_view.overlayGlassPanel removeFromSuperview];
    host_view.overlayGlassPanel = nil;
    host_view.tangentHandle = nullptr;
    [g_host_views removeObjectForKey:key];
  }
  if (g_api.destroy_window) {
    g_api.destroy_window(reinterpret_cast<void*>(handle));
  }
}

void WindowSetGhostGpuiMac(uintptr_t handle,
                           const std::string& profile_key,
                           const std::string& tab_uuid,
                           const std::string& title) {
  if (handle && g_api.window_set_ghost) {
    g_api.window_set_ghost(reinterpret_cast<void*>(handle), profile_key.c_str(),
                           tab_uuid.c_str(), title.c_str());
  }
}

void WindowSetRemoteActiveGpuiMac(uintptr_t handle,
                                  const std::string& profile_key,
                                  const std::string& tab_uuid,
                                  const std::string& title,
                                  const std::vector<uint8_t>& favicon_png) {
  if (handle && g_api.window_set_remote_active) {
    g_api.window_set_remote_active(
        reinterpret_cast<void*>(handle), profile_key.c_str(), tab_uuid.c_str(),
        title.c_str(),
        favicon_png.empty() ? nullptr : favicon_png.data(), favicon_png.size());
  } else {
    // Older optional dylibs still get the overlay identity/title.
    WindowSetGhostGpuiMac(handle, profile_key, tab_uuid, title);
  }
}

void WindowClearGhostGpuiMac(uintptr_t handle) {
  if (handle && g_api.window_clear_ghost) {
    g_api.window_clear_ghost(reinterpret_cast<void*>(handle));
  }
}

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

}  // namespace

void WindowSetEmptyGpuiMac(uintptr_t handle, bool empty) {
  if (handle && g_api.window_set_empty) {
    g_api.window_set_empty(reinterpret_cast<void*>(handle), empty);
  }
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  host_view.tangentEmpty = empty;
  UpdateBackdropVisibility(host_view);
}

void WindowSetThemeTranslucencyGpuiMac(uintptr_t handle, double translucency) {
  if (!handle) {
    return;
  }
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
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
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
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

void WindowToggleSidebarGpuiMac(uintptr_t handle) {
  if (handle && g_api.window_toggle_sidebar) {
    g_api.window_toggle_sidebar(reinterpret_cast<void*>(handle));
  }
}

void WindowSetActiveGpuiMac(uintptr_t handle, bool active) {
  if (handle && g_api.window_set_active) {
    g_api.window_set_active(reinterpret_cast<void*>(handle), active);
  }
}

void WindowSetAppearanceGpuiMac(uintptr_t handle, bool dark) {
  if (handle && g_api.window_set_appearance) {
    g_api.window_set_appearance(reinterpret_cast<void*>(handle), dark);
  }
}

void WindowSetContentFrameGpuiMac(uintptr_t handle, IOSurfaceRef io_surface) {
  if (handle && g_api.window_set_content_frame) {
    // The IOSurfaceRef is borrowed for the duration of the call; the Rust
    // side retains it for as long as the frame is displayed.
    g_api.window_set_content_frame(
        reinterpret_cast<void*>(handle),
        const_cast<void*>(static_cast<const void*>(io_surface)));
  }
}

void SetTrafficLightsHiddenGpuiMac(uintptr_t handle, bool hidden) {
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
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
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  if (!host_view) {
    return;
  }
  host_view.resizeZoneTopDown =
      NSMakeRect(zone_top_down.x(), zone_top_down.y(), zone_top_down.width(),
                 zone_top_down.height());
  // Re-evaluate cursor rects so the resize arrows track the new edge.
  [host_view.window invalidateCursorRectsForView:host_view];
}

void SetGpuiMouseInterceptMac(uintptr_t handle, bool intercept) {
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  host_view.interceptEvents = intercept;
}

bool FrameTickGpuiMac(uintptr_t handle) {
  if (handle && g_api.window_on_frame) {
    return g_api.window_on_frame(reinterpret_cast<void*>(handle));
  }
  return false;
}

bool ForwardMouseEventGpuiMac(uintptr_t handle, const ui::MouseEvent& event) {
  if (handle == 0 || !g_api.window_handle_mouse) {
    return false;
  }

  uint32_t kind;
  double delta_x = 0;
  double delta_y = 0;
  uint32_t click_count = static_cast<uint32_t>(event.GetClickCount());
  switch (event.type()) {
    case ui::EventType::kMousePressed:
      kind = kMouseDown;
      break;
    case ui::EventType::kMouseReleased:
      kind = kMouseUp;
      break;
    case ui::EventType::kMouseDragged:
      // GetClickCount() is only filled for press/release; the Rust side
      // reads (button, click_count>0) as "this button is HELD during the
      // move". Without this a drag forwards as a buttonless hover move and
      // GPUI can never track it. (The Obj-C palette path already does this.)
      kind = kMouseMove;
      click_count = 1;
      break;
    case ui::EventType::kMouseMoved:
      kind = kMouseMove;
      break;
    case ui::EventType::kMousewheel: {
      kind = kMouseScroll;
      const ui::MouseWheelEvent& wheel = *event.AsMouseWheelEvent();
      delta_x = wheel.x_offset();
      delta_y = wheel.y_offset();
      break;
    }
    case ui::EventType::kMouseExited:
      kind = kMouseExited;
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
  if (handle == 0 || !g_api.window_handle_mouse) {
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
  if (handle == 0 || !g_api.window_handle_key) {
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
  if (handle && g_api.window_resized) {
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
  CHECK_IS_TEST();
  *g_backing_scale_callback_for_testing = std::move(callback);
}

void SetTabsPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  CHECK_IS_TEST();
  *g_tabs_push_callback_for_testing = std::move(callback);
}

void SetSavedTabsPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiSavedTabInfo>&)>
        callback) {
  CHECK_IS_TEST();
  *g_saved_tabs_push_callback_for_testing = std::move(callback);
}

void SetSpacesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  CHECK_IS_TEST();
  *g_spaces_push_callback_for_testing = std::move(callback);
}

void SetProfilesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  CHECK_IS_TEST();
  *g_profiles_push_callback_for_testing = std::move(callback);
}

void SetTabsGpuiMac(uintptr_t handle, const std::vector<GpuiTabInfo>& tabs) {
  if (!handle || !g_api.window_set_tabs) {
    return;
  }
  if (*g_tabs_push_callback_for_testing) {
    g_tabs_push_callback_for_testing->Run(tabs.size());
  }

  std::vector<std::string> titles;
  std::vector<std::string> urls;
  std::vector<std::string> favicon_urls;
  std::vector<std::string> profile_keys;
  titles.reserve(tabs.size());
  urls.reserve(tabs.size());
  favicon_urls.reserve(tabs.size());
  profile_keys.reserve(tabs.size());
  for (const auto& tab : tabs) {
    CHECK(!tab.profile_key.empty());
    titles.push_back(tab.title);
    urls.push_back(tab.url);
    favicon_urls.push_back(tab.favicon_url);
    profile_keys.push_back(tab.profile_key);
  }

  std::vector<FFITabInfo> ffi_tabs;
  ffi_tabs.reserve(tabs.size());
  for (size_t i = 0; i < tabs.size(); i++) {
    FFITabInfo ffi_tab;
    std::copy(tabs[i].id.begin(), tabs[i].id.end(), ffi_tab.id);
    ffi_tab.title = titles[i].c_str();
    ffi_tab.url = urls[i].c_str();
    ffi_tab.favicon_url =
        favicon_urls[i].empty() ? nullptr : favicon_urls[i].c_str();
    // Point directly at the caller's GpuiTabInfo buffer: `tabs` outlives the
    // g_api.window_set_tabs call, and Rust copies the bytes during the call.
    ffi_tab.favicon_png =
        tabs[i].favicon_png.empty() ? nullptr : tabs[i].favicon_png.data();
    ffi_tab.favicon_png_len = tabs[i].favicon_png.size();
    ffi_tab.is_pinned = tabs[i].is_pinned;
    ffi_tab.is_loading = tabs[i].is_loading;
    ffi_tab.is_audible = tabs[i].is_audible;
    ffi_tab.is_muted = tabs[i].is_muted;
    ffi_tab.split_group = tabs[i].split_group;
    ffi_tab.is_reader = tabs[i].is_reader;
    std::copy(tabs[i].space_id.begin(), tabs[i].space_id.end(),
              ffi_tab.space_id);
    // `profile_keys` owns this storage until the synchronous FFI call returns.
    // Never point at a temporary `c_str()` here.
    ffi_tab.profile_key = profile_keys[i].c_str();
    ffi_tabs.push_back(ffi_tab);
  }

  g_api.window_set_tabs(reinterpret_cast<void*>(handle),
                        ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                        ffi_tabs.size());
}

void SetSpacesGpuiMac(const std::vector<GpuiSpaceInfo>& spaces) {
  if (!g_api.set_spaces) {
    return;
  }

  std::vector<FFISpaceInfo> ffi_spaces;
  ffi_spaces.reserve(spaces.size());
  for (const auto& space : spaces) {
    FFISpaceInfo ffi_space;
    std::copy(space.id.begin(), space.id.end(), ffi_space.id);
    ffi_space.name = space.name.c_str();
    ffi_space.icon = space.icon.c_str();
    ffi_space.profile_id = space.profile_id.c_str();
    // ABI-reserved. A profile's display name belongs to the profiles
    // projection and must never be copied into a space boundary.
    ffi_space.profile_name = nullptr;
    std::copy(space.seed_colors.begin(), space.seed_colors.end(),
              ffi_space.seed_colors);
    ffi_space.grain = space.grain;
    ffi_space.appearance = space.appearance;
    ffi_space.translucency = space.translucency;
    ffi_spaces.push_back(ffi_space);
  }

  g_api.set_spaces(ffi_spaces.empty() ? nullptr : ffi_spaces.data(),
                   ffi_spaces.size());
  if (*g_spaces_push_callback_for_testing) {
    g_spaces_push_callback_for_testing->Run(spaces.size());
  }
}

void SetProfilesGpuiMac(const std::vector<GpuiProfileInfo>& profiles,
                        const std::string& default_profile_key) {
  if (!g_api.set_profiles) {
    return;
  }
  std::vector<FFIProfileInfo> ffi_profiles;
  ffi_profiles.reserve(profiles.size());
  for (const auto& profile : profiles) {
    ffi_profiles.push_back({profile.key.c_str(), profile.name.c_str()});
  }
  g_api.set_profiles(ffi_profiles.empty() ? nullptr : ffi_profiles.data(),
                     ffi_profiles.size(), default_profile_key.c_str());
  if (*g_profiles_push_callback_for_testing) {
    g_profiles_push_callback_for_testing->Run(profiles.size());
  }
}

void SetSavedTabsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiSavedTabInfo>& tabs) {
  if (!handle || !g_api.window_set_saved_tabs) {
    return;
  }
  if (*g_saved_tabs_push_callback_for_testing) {
    g_saved_tabs_push_callback_for_testing->Run(tabs);
  }

  // Keep the string backing alive for the duration of the FFI call (Rust
  // copies during the call); point the FFI structs at it.
  std::vector<std::string> titles;
  std::vector<std::string> urls;
  std::vector<std::string> icons;
  std::vector<std::string> profile_keys;
  titles.reserve(tabs.size());
  urls.reserve(tabs.size());
  icons.reserve(tabs.size());
  profile_keys.reserve(tabs.size());
  for (const auto& tab : tabs) {
    CHECK(!tab.profile_key.empty());
    titles.push_back(tab.title);
    urls.push_back(tab.url);
    icons.push_back(tab.icon);
    profile_keys.push_back(tab.profile_key);
  }

  std::vector<FFISavedTabInfo> ffi_tabs;
  ffi_tabs.reserve(tabs.size());
  for (size_t i = 0; i < tabs.size(); i++) {
    FFISavedTabInfo ffi_tab;
    std::copy(tabs[i].id.begin(), tabs[i].id.end(), ffi_tab.id);
    ffi_tab.title = titles[i].c_str();
    ffi_tab.url = urls[i].c_str();
    ffi_tab.favicon_png =
        tabs[i].favicon_png.empty() ? nullptr : tabs[i].favicon_png.data();
    ffi_tab.favicon_png_len = tabs[i].favicon_png.size();
    std::copy(tabs[i].space_id.begin(), tabs[i].space_id.end(),
              ffi_tab.space_id);
    std::copy(tabs[i].tab_id.begin(), tabs[i].tab_id.end(), ffi_tab.tab_id);
    ffi_tab.is_favorite = tabs[i].is_favorite;
    ffi_tab.favorite_index = tabs[i].favorite_index;
    ffi_tab.is_folder = tabs[i].is_folder;
    ffi_tab.depth = tabs[i].depth;
    ffi_tab.icon = icons[i].c_str();
    // `profile_keys` owns this storage through the synchronous Rust call.
    ffi_tab.profile_key = profile_keys[i].c_str();
    ffi_tab.has_peek = tabs[i].has_peek;
    ffi_tab.peek_is_loading = tabs[i].peek_is_loading;
    ffi_tab.peek_favicon_png = tabs[i].peek_favicon_png.empty()
                                    ? nullptr
                                    : tabs[i].peek_favicon_png.data();
    ffi_tab.peek_favicon_png_len = tabs[i].peek_favicon_png.size();
    ffi_tabs.push_back(ffi_tab);
  }

  g_api.window_set_saved_tabs(reinterpret_cast<void*>(handle),
                              ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                              ffi_tabs.size());
}

void SetPeekGpuiMac(uintptr_t handle,
                    const std::optional<GpuiPeekInfo>& peek) {
  if (!handle || !g_api.window_set_peek) {
    return;
  }
  if (!peek) {
    g_api.window_set_peek(reinterpret_cast<void*>(handle), nullptr);
    return;
  }
  CHECK_NE(peek->generation, 0u);
  CHECK(!peek->profile_key.empty());
  FFIPeekInfo ffi{};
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
  g_api.window_set_peek(reinterpret_cast<void*>(handle), &ffi);
}

void SetArchivedTabsGpuiMac(uintptr_t handle,
                            const std::vector<GpuiArchivedTabInfo>& tabs) {
  if (!handle || !g_api.window_set_archived_tabs) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it).
  std::vector<std::string> titles;
  std::vector<std::string> urls;
  titles.reserve(tabs.size());
  urls.reserve(tabs.size());
  for (const auto& tab : tabs) {
    titles.push_back(tab.title);
    urls.push_back(tab.url);
  }
  std::vector<FFIArchivedTabInfo> ffi_tabs;
  ffi_tabs.reserve(tabs.size());
  for (size_t i = 0; i < tabs.size(); i++) {
    FFIArchivedTabInfo ffi_tab;
    ffi_tab.title = titles[i].c_str();
    ffi_tab.url = urls[i].c_str();
    ffi_tab.favicon_png =
        tabs[i].favicon_png.empty() ? nullptr : tabs[i].favicon_png.data();
    ffi_tab.favicon_png_len = tabs[i].favicon_png.size();
    ffi_tabs.push_back(ffi_tab);
  }
  g_api.window_set_archived_tabs(reinterpret_cast<void*>(handle),
                                 ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                                 ffi_tabs.size());
}

void SetReadingListGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiReadingListEntryInfo>& entries) {
  if (!handle || !g_api.window_set_reading_list) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it).
  std::vector<std::string> urls;
  std::vector<std::string> titles;
  urls.reserve(entries.size());
  titles.reserve(entries.size());
  for (const auto& entry : entries) {
    urls.push_back(entry.url);
    titles.push_back(entry.title);
  }
  std::vector<FFIReadingListEntry> ffi_entries;
  ffi_entries.reserve(entries.size());
  for (size_t i = 0; i < entries.size(); i++) {
    FFIReadingListEntry ffi_entry;
    ffi_entry.url = urls[i].c_str();
    ffi_entry.title = titles[i].c_str();
    ffi_entry.is_read = entries[i].is_read;
    ffi_entry.added_time_unix_sec = entries[i].added_time_unix_sec;
    ffi_entries.push_back(ffi_entry);
  }
  g_api.window_set_reading_list(
      reinterpret_cast<void*>(handle),
      ffi_entries.empty() ? nullptr : ffi_entries.data(), ffi_entries.size());
}

void SetActiveSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id) {
  if (handle && g_api.window_set_active_space) {
    g_api.window_set_active_space(reinterpret_cast<void*>(handle), space_id);
  }
}

void WindowSetSealedSpaceGpuiMac(uintptr_t handle,
                                 const uint8_t* space_id,
                                 bool sealed) {
  if (handle && g_api.window_set_sealed_space && (!sealed || space_id)) {
    g_api.window_set_sealed_space(reinterpret_cast<void*>(handle), space_id,
                                  sealed);
  }
}

void WindowSetSpaceSelectionRequestResultGpuiMac(
    uintptr_t handle,
    const std::string& space_id,
    SpaceSelectionRequestOutcome outcome) {
  if (handle && g_api.window_set_space_selection_request_result) {
    g_api.window_set_space_selection_request_result(
        reinterpret_cast<void*>(handle), space_id.c_str(),
        static_cast<uint8_t>(outcome));
  }
}

void SetSidebarWidthGpuiMac(uintptr_t handle, double width) {
  if (handle && g_api.window_set_sidebar_width) {
    g_api.window_set_sidebar_width(reinterpret_cast<void*>(handle), width);
  }
}

void SetNavStateGpuiMac(uintptr_t handle,
                        bool can_go_back,
                        bool can_go_forward) {
  if (handle && g_api.window_set_nav_state) {
    g_api.window_set_nav_state(reinterpret_cast<void*>(handle), can_go_back,
                               can_go_forward);
  }
}

void WindowSetDisplayedLoadingGpuiMac(uintptr_t handle,
                                      bool loading,
                                      bool is_reload) {
  if (handle && g_api.window_set_displayed_loading) {
    g_api.window_set_displayed_loading(reinterpret_cast<void*>(handle), loading,
                                       is_reload);
  }
}

void SetZoomGpuiMac(uintptr_t handle, int percent) {
  if (handle && g_api.window_set_zoom) {
    g_api.window_set_zoom(reinterpret_cast<void*>(handle),
                          static_cast<int32_t>(percent));
  }
}

void SetLocalHourGpuiMac(uintptr_t handle, uint8_t hour) {
  if (handle && g_api.window_set_local_hour) {
    g_api.window_set_local_hour(reinterpret_cast<void*>(handle), hour);
  }
}

void WindowSetUrlBarColorGpuiMac(uintptr_t handle, uint32_t rgba) {
  if (handle && g_api.window_set_url_bar_color) {
    g_api.window_set_url_bar_color(reinterpret_cast<void*>(handle), rgba);
  }
}

void WindowSetFullscreenGpuiMac(uintptr_t handle, bool fullscreen) {
  if (handle && g_api.window_set_fullscreen) {
    g_api.window_set_fullscreen(reinterpret_cast<void*>(handle), fullscreen);
  }
}

void WindowSetDownloadGpuiMac(uintptr_t handle,
                              const std::string& filename,
                              float progress,
                              uint8_t state) {
  if (handle && g_api.window_set_download) {
    g_api.window_set_download(reinterpret_cast<void*>(handle), filename.c_str(),
                              progress, state);
  }
}

void WindowSetMediaGpuiMac(uintptr_t handle,
                           const std::array<uint8_t, 16>* tab_id,
                           const std::string& profile_key,
                           const std::string& title,
                           bool playing,
                           bool can_previous,
                           bool can_next,
                           const std::vector<uint8_t>& artwork_png) {
  if (!handle || !g_api.window_set_media) {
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
  if (handle && g_api.window_set_active_tab) {
    CHECK(!tab_id || !profile_key.empty());
    g_api.window_set_active_tab(reinterpret_cast<void*>(handle), tab_id,
                                tab_id ? profile_key.c_str() : nullptr);
  }
}

void WindowSetUrlTextGpuiMac(uintptr_t handle, const std::string& url) {
  if (handle && g_api.window_set_url_text) {
    g_api.window_set_url_text(reinterpret_cast<void*>(handle), url.c_str());
  }
}

void BeginSpaceRenameGpuiMac(uintptr_t handle, const std::string& space_id) {
  if (handle && g_api.window_begin_space_rename) {
    g_api.window_begin_space_rename(reinterpret_cast<void*>(handle),
                                    space_id.c_str());
  }
}

void WindowSetSpaceDraftResultGpuiMac(uintptr_t handle,
                                      uint64_t generation,
                                      const std::string* error) {
  if (handle && g_api.window_set_space_draft_result) {
    g_api.window_set_space_draft_result(reinterpret_cast<void*>(handle),
                                        generation,
                                        error ? error->c_str() : nullptr);
  }
}

void WindowOpenProfileCreationGpuiMac(uintptr_t handle,
                                      const std::string& space_id) {
  if (handle && g_api.window_open_profile_creation) {
    g_api.window_open_profile_creation(reinterpret_cast<void*>(handle),
                                       space_id.c_str());
  }
}

void WindowSetProfileCreationResultGpuiMac(uintptr_t handle,
                                           uint64_t generation,
                                           const std::string* profile_key,
                                           const std::string* profile_name,
                                           const std::string* error) {
  if (handle && g_api.window_set_profile_creation_result) {
    g_api.window_set_profile_creation_result(
        reinterpret_cast<void*>(handle), generation,
        profile_key ? profile_key->c_str() : nullptr,
        profile_name ? profile_name->c_str() : nullptr,
        error ? error->c_str() : nullptr);
  }
}

void BeginTabRenameGpuiMac(uintptr_t handle,
                           const std::string& tab_id,
                           const std::string& profile_key) {
  if (handle && g_api.window_begin_tab_rename) {
    g_api.window_begin_tab_rename(reinterpret_cast<void*>(handle),
                                  tab_id.c_str(), profile_key.c_str());
  }
}

void BeginSavedFolderRenameGpuiMac(uintptr_t handle,
                                   const std::string& folder_id,
                                   const std::string& profile_key,
                                   const std::string& space_id) {
  if (handle && g_api.window_begin_saved_folder_rename) {
    g_api.window_begin_saved_folder_rename(
        reinterpret_cast<void*>(handle), folder_id.c_str(),
        profile_key.c_str(), space_id.c_str());
  }
}

void BeginSavedTabRenameGpuiMac(uintptr_t handle,
                                const std::string& saved_id,
                                const std::string& profile_key,
                                const std::string& space_id) {
  if (handle && g_api.window_begin_saved_tab_rename) {
    g_api.window_begin_saved_tab_rename(
        reinterpret_cast<void*>(handle), saved_id.c_str(),
        profile_key.c_str(), space_id.c_str());
  }
}

void WindowOpenPaletteGpuiMac(uintptr_t handle, int mode) {
  if (handle && g_api.window_open_palette) {
    g_api.window_open_palette(reinterpret_cast<void*>(handle),
                              static_cast<uint8_t>(mode));
  }
}

void WindowClosePaletteGpuiMac(uintptr_t handle) {
  if (handle && g_api.window_close_palette) {
    g_api.window_close_palette(reinterpret_cast<void*>(handle));
  }
}

void WindowCloseTransientUiGpuiMac(uintptr_t handle) {
  if (handle && g_api.window_close_transient_ui) {
    g_api.window_close_transient_ui(reinterpret_cast<void*>(handle));
  }
}

void BeginSpaceIconPickerGpuiMac(uintptr_t handle,
                                 const std::string& space_id) {
  if (handle && g_api.window_begin_space_icon_picker) {
    g_api.window_begin_space_icon_picker(reinterpret_cast<void*>(handle),
                                         space_id.c_str());
  }
}

void BeginSavedFolderIconPickerGpuiMac(uintptr_t handle,
                                       const std::string& folder_id,
                                       const std::string& profile_key,
                                       const std::string& space_id) {
  if (handle && g_api.window_begin_saved_folder_icon_picker) {
    g_api.window_begin_saved_folder_icon_picker(reinterpret_cast<void*>(handle),
                                                folder_id.c_str(),
                                                profile_key.c_str(),
                                                space_id.c_str());
  }
}

void OpenThemePickerGpuiMac(uintptr_t handle, const std::string& space_id) {
  if (handle && g_api.window_open_theme_picker) {
    g_api.window_open_theme_picker(reinterpret_cast<void*>(handle),
                                   space_id.c_str());
  }
}

void SetPaletteSuggestionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiPaletteSuggestion>& suggestions) {
  if (!handle || !g_api.window_set_palette_suggestions) {
    return;
  }

  // Keep the string backing alive for the duration of the FFI call (Rust
  // copies during the call); point the FFI structs at it. Mirrors
  // SetSavedTabsGpuiMac.
  std::vector<std::string> titles;
  std::vector<std::string> urls;
  titles.reserve(suggestions.size());
  urls.reserve(suggestions.size());
  for (const auto& suggestion : suggestions) {
    titles.push_back(suggestion.title);
    urls.push_back(suggestion.url);
  }

  std::vector<FFIPaletteSuggestion> ffi_items;
  ffi_items.reserve(suggestions.size());
  for (size_t i = 0; i < suggestions.size(); i++) {
    FFIPaletteSuggestion item;
    item.title = titles[i].c_str();
    item.url = urls[i].c_str();
    item.kind = suggestions[i].kind;
    ffi_items.push_back(item);
  }

  g_api.window_set_palette_suggestions(
      reinterpret_cast<void*>(handle),
      ffi_items.empty() ? nullptr : ffi_items.data(), ffi_items.size());
}

void SetHistoryGpuiMac(uintptr_t handle,
                       const std::vector<GpuiHistoryEntryInfo>& entries,
                       int64_t local_midnight_unix_sec,
                       uint32_t today_ymd) {
  if (!handle || !g_api.window_set_history) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it);
  // point the FFI structs at it. Mirrors SetReadingListGpuiMac.
  std::vector<std::string> urls;
  std::vector<std::string> titles;
  std::vector<std::string> hosts;
  urls.reserve(entries.size());
  titles.reserve(entries.size());
  hosts.reserve(entries.size());
  for (const auto& entry : entries) {
    urls.push_back(entry.url);
    titles.push_back(entry.title);
    hosts.push_back(entry.host);
  }
  std::vector<FFIHistoryEntry> ffi_entries;
  ffi_entries.reserve(entries.size());
  for (size_t i = 0; i < entries.size(); i++) {
    FFIHistoryEntry ffi_entry;
    ffi_entry.url = urls[i].c_str();
    ffi_entry.title = titles[i].c_str();
    ffi_entry.host = hosts[i].c_str();
    ffi_entry.visit_time_unix_sec = entries[i].visit_time_unix_sec;
    ffi_entries.push_back(ffi_entry);
  }
  g_api.window_set_history(reinterpret_cast<void*>(handle),
                           ffi_entries.empty() ? nullptr : ffi_entries.data(),
                           ffi_entries.size(), local_midnight_unix_sec,
                           today_ymd);
}

void SetDownloadsListGpuiMac(uintptr_t handle,
                             const std::vector<GpuiDownloadRowInfo>& rows) {
  if (!handle || !g_api.window_set_downloads) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it);
  // point the FFI structs at it. Mirrors SetHistoryGpuiMac.
  std::vector<std::string> filenames;
  std::vector<std::string> kinds;
  std::vector<std::string> hosts;
  std::vector<std::string> paths;
  filenames.reserve(rows.size());
  kinds.reserve(rows.size());
  hosts.reserve(rows.size());
  paths.reserve(rows.size());
  for (const auto& row : rows) {
    filenames.push_back(row.filename);
    kinds.push_back(row.kind);
    hosts.push_back(row.host);
    paths.push_back(row.path);
  }
  // Resolve each row's file-type icon to 32x32 PNG bytes host-side (NSWorkspace
  // is AppKit-only). Kept in a parallel backing vector so the FFI structs point
  // into stable storage across the call. DownloadRowIconPng caches per
  // extension, so a 200-row push renders only a handful of distinct icons.
  std::vector<std::vector<uint8_t>> icon_pngs;
  icon_pngs.reserve(rows.size());
  for (const auto& row : rows) {
    icon_pngs.push_back(row.icon_png.empty() ? DownloadRowIconPng(row.path)
                                             : row.icon_png);
  }
  std::vector<FFIDownloadRow> ffi_rows;
  ffi_rows.reserve(rows.size());
  for (size_t i = 0; i < rows.size(); i++) {
    FFIDownloadRow ffi_row;
    ffi_row.filename = filenames[i].c_str();
    ffi_row.kind = kinds[i].c_str();
    ffi_row.host = hosts[i].c_str();
    ffi_row.path = paths[i].c_str();
    ffi_row.time_unix_sec = rows[i].time_unix_sec;
    ffi_row.id = rows[i].id;
    ffi_row.icon_png = icon_pngs[i].empty() ? nullptr : icon_pngs[i].data();
    ffi_row.icon_png_len = icon_pngs[i].size();
    ffi_rows.push_back(ffi_row);
  }
  g_api.window_set_downloads(reinterpret_cast<void*>(handle),
                             ffi_rows.empty() ? nullptr : ffi_rows.data(),
                             ffi_rows.size());
}

void SetExtensionActionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiExtensionActionInfo>& actions) {
  if (!handle || !g_api.window_set_extension_actions) {
    return;
  }

  // Keep the string backing alive for the duration of the FFI call (Rust
  // copies during the call); point the FFI structs at it. Icon bytes point
  // directly at the caller's GpuiExtensionActionInfo buffer, which outlives
  // this call. Mirrors SetSavedTabsGpuiMac.
  std::vector<std::string> ids;
  std::vector<std::string> titles;
  std::vector<std::string> badges;
  ids.reserve(actions.size());
  titles.reserve(actions.size());
  badges.reserve(actions.size());
  for (const auto& action : actions) {
    ids.push_back(action.id);
    titles.push_back(action.title);
    badges.push_back(action.badge);
  }

  std::vector<FFIExtensionActionInfo> ffi_actions;
  ffi_actions.reserve(actions.size());
  for (size_t i = 0; i < actions.size(); i++) {
    FFIExtensionActionInfo ffi_action;
    ffi_action.id = ids[i].c_str();
    ffi_action.title = titles[i].c_str();
    ffi_action.icon_png =
        actions[i].icon_png.empty() ? nullptr : actions[i].icon_png.data();
    ffi_action.icon_png_len = actions[i].icon_png.size();
    ffi_action.badge = badges[i].c_str();
    ffi_action.has_popup = actions[i].has_popup;
    ffi_action.pinned = actions[i].pinned;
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

}  // namespace tangent
