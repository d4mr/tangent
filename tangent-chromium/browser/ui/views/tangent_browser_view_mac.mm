// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

#include <algorithm>
#include <dlfcn.h>

#import <Cocoa/Cocoa.h>

#include "base/files/file_path.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/strings/utf_string_conversions.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/widget/widget.h"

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
// Frosted-glass backdrop for the empty state. Lives at the BACK of the same
// content view (below both this host view and the web-content NSView), so it
// only ever shows through the transparent GPUI hole + transparent empty-state
// content layer — never over live web content. Weak: the content view owns it.
@property(nonatomic, weak) NSVisualEffectView* backdropView;
@end

namespace tangent {
namespace {
void HostViewForwardMouse(TangentGpuiHostView* view,
                          NSEvent* event,
                          uint32_t kind,
                          uint32_t button);
}  // namespace
}  // namespace tangent

@implementation TangentGpuiHostView
- (NSView*)hitTest:(NSPoint)point {
  return self.interceptEvents ? [super hitTest:point] : nil;
}
- (BOOL)acceptsFirstMouse:(NSEvent*)event {
  return YES;
}
- (void)mouseDown:(NSEvent*)event {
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
- (void)scrollWheel:(NSEvent*)event {
  tangent::HostViewForwardMouse(self, event, /*kind=*/3, /*button=*/UINT32_MAX);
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
GpuiSavedTabInfo& GpuiSavedTabInfo::operator=(const GpuiSavedTabInfo&) = default;
GpuiSavedTabInfo::GpuiSavedTabInfo(GpuiSavedTabInfo&&) = default;
GpuiSavedTabInfo& GpuiSavedTabInfo::operator=(GpuiSavedTabInfo&&) = default;

GpuiArchivedTabInfo::GpuiArchivedTabInfo() = default;
GpuiArchivedTabInfo::~GpuiArchivedTabInfo() = default;
GpuiArchivedTabInfo::GpuiArchivedTabInfo(const GpuiArchivedTabInfo&) = default;
GpuiArchivedTabInfo& GpuiArchivedTabInfo::operator=(const GpuiArchivedTabInfo&) =
    default;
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
  // Reader mode flag; appended LAST after split_group (natural alignment).
  // Rust's #[repr(C)] mirror adds the matching trailing bool; never pack(1).
  bool is_reader;
};
struct FFISpaceInfo {
  uint8_t id[16];
  const char* name;
  const char* icon;
  const char* profile_id;
  const char* profile_name;
  uint32_t seed_colors[4];
  float grain;
  uint8_t appearance;
};
struct FFISavedTabInfo {
  uint8_t id[16];
  const char* title;
  const char* url;
  const uint8_t* favicon_png;
  size_t favicon_png_len;
  uint8_t space_id[16];
  bool is_loaded;
  bool is_active;
};
// Matches tangent-ui's ArchivedTabInfo (two pointers, a byte pointer, a length);
// natural alignment, NOT packed.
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
// Matches tangent-ui's FFINote. Natural alignment (three pointers then an
// i64) — NOT packed; Rust's #[repr(C)] is not packed either.
// Field-for-field: id@0, title@8, body@16, updated_time@24; size 32, align 8.
struct FFINote {
  const char* id;
  const char* title;
  const char* body;
  int64_t updated_time_unix_sec;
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
// trailing icon blob icon_png@48 / icon_png_len@56; size 64, align 8. Strings and
// icon bytes are C++-owned and only valid for the duration of the call.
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

// Matches tangent-ui's BoostRowInfo FFI row (Boosts library panel). Natural
// alignment: origin@0, enabled@8 (padded), css_preview@16; size 24, align 8.
// Strings are C++-owned and valid only for the duration of the call.
struct FFIBoostRow {
  const char* origin;
  bool enabled;
  const char* css_preview;
};

// Mouse kinds / modifier bits per the FFI contract.
enum : uint32_t {
  kMouseDown = 0,
  kMouseUp = 1,
  kMouseMove = 2,
  kMouseScroll = 3,
  kMouseExited = 4,
};

using EventCallbackFn = void (*)(void* user_data, const char* event_json);
using ContentBoundsCallbackFn = void (*)(void* user_data,
                                         int32_t,
                                         int32_t,
                                         int32_t,
                                         int32_t,
                                         int32_t);

using InitFn = int32_t (*)();
using SetSpacesFn = void (*)(const FFISpaceInfo* spaces, size_t count);
// Tabs, saved tabs, and the active space are PER-WINDOW: windows can host
// different profiles, so each pushes its own view of the world.
using WindowSetTabsFn = void (*)(void* window,
                                 const FFITabInfo* tabs,
                                 size_t count);
using WindowSetSavedTabsFn = void (*)(void* window,
                                      const FFISavedTabInfo* tabs,
                                      size_t count);
using WindowSetArchivedTabsFn = void (*)(void* window,
                                         const FFIArchivedTabInfo* tabs,
                                         size_t count);
using WindowSetReadingListFn = void (*)(void* window,
                                        const FFIReadingListEntry* entries,
                                        size_t count);
using WindowSetNotesFn = void (*)(void* window,
                                  const FFINote* notes,
                                  size_t count);
using WindowOpenNoteFn = void (*)(void* window, const char* id);
// Fixed scalars + strings + one optional PNG blob (NOT an array). Natural
// alignment; Rust's extern "C" fn mirrors the argument list field-for-field.
using WindowSetAccountFn = void (*)(void* window,
                                    bool signed_in,
                                    const char* email,
                                    const char* name,
                                    const uint8_t* avatar_png,
                                    size_t avatar_len,
                                    uint8_t sync_state);
using WindowSetActiveSpaceFn = void (*)(void* window, const uint8_t* space_id);
using WindowSetSidebarWidthFn = void (*)(void* window, double width);
using WindowSetUrlBarColorFn = void (*)(void* window, uint32_t rgba);
using WindowSetFullscreenFn = void (*)(void* window, bool fullscreen);
using WindowSetNavStateFn = void (*)(void* window,
                                     bool can_go_back,
                                     bool can_go_forward);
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
                                 void* user_data,
                                 EventCallbackFn event_callback,
                                 ContentBoundsCallbackFn bounds_callback);
using DestroyWindowFn = void (*)(void* window);
using WindowOnFrameFn = void (*)(void* window);
using WindowResizedFn = void (*)(void* window, double width, double height);
using WindowSetScaleFn = void (*)(void* window, double scale);
using WindowSetActiveFn = void (*)(void* window, bool active);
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
using WindowSetActiveTabFn = void (*)(void* window, const uint8_t* tab_id);
using WindowSetUrlTextFn = void (*)(void* window, const char* url);
using WindowBeginSpaceRenameFn = void (*)(void* window, const char* space_id);
using WindowBeginTabRenameFn = void (*)(void* window, const char* tab_id);
using WindowOpenBoostEditorFn = void (*)(void* window,
                                         const char* origin,
                                         const char* css,
                                         bool enabled);
using WindowOpenPaletteFn = void (*)(void* window, uint8_t mode);
using WindowClosePaletteFn = void (*)(void* window);
using WindowSetGhostFn = void (*)(void* window,
                                  const char* tab_uuid,
                                  const char* title);
using WindowClearGhostFn = void (*)(void* window);
using WindowSetEmptyFn = void (*)(void* window, bool empty);
using WindowToggleSidebarFn = void (*)(void* window);
using WindowSetPaletteSuggestionsFn = void (*)(void* window,
                                               const FFIPaletteSuggestion* items,
                                               size_t count);
using WindowSetExtensionActionsFn =
    void (*)(void* window,
             const FFIExtensionActionInfo* actions,
             size_t count);
// History browse panel: flat result array + two local-time scalars (start of
// today, local, unix secs; today's civil date packed yyyymmdd) so GPUI buckets
// by day without any timezone logic (the greeting's host-owns-local-time rule).
using WindowSetHistoryFn = void (*)(void* window,
                                    const FFIHistoryEntry* entries,
                                    size_t count,
                                    int64_t local_midnight_unix_sec,
                                    int32_t today_ymd);
// Downloads library panel: flat, newest-first, pre-filtered row array. GPUI does
// its own date bucketing from each row's time_unix_sec (same host-owns-truth
// contract as History, but the panel groups relative-to-now so no extra scalars).
using WindowSetDownloadsListFn = void (*)(void* window,
                                          const FFIDownloadRow* rows,
                                          size_t count);
// Boosts library panel: full per-origin row array (origin, enabled, css preview).
using WindowSetBoostsListFn = void (*)(void* window,
                                       const FFIBoostRow* rows,
                                       size_t count);

void* g_dylib_handle = nullptr;
InitFn g_init_fn = nullptr;
SetSpacesFn g_set_spaces_fn = nullptr;
WindowSetTabsFn g_window_set_tabs_fn = nullptr;
WindowSetSavedTabsFn g_window_set_saved_tabs_fn = nullptr;
WindowSetArchivedTabsFn g_window_set_archived_tabs_fn = nullptr;
WindowSetReadingListFn g_window_set_reading_list_fn = nullptr;
WindowSetNotesFn g_window_set_notes_fn = nullptr;
WindowOpenNoteFn g_window_open_note_fn = nullptr;
WindowSetAccountFn g_window_set_account_fn = nullptr;
WindowSetActiveSpaceFn g_window_set_active_space_fn = nullptr;
WindowSetSidebarWidthFn g_window_set_sidebar_width_fn = nullptr;
WindowSetNavStateFn g_window_set_nav_state_fn = nullptr;
WindowSetZoomFn g_window_set_zoom_fn = nullptr;
WindowSetLocalHourFn g_window_set_local_hour_fn = nullptr;
WindowSetUrlBarColorFn g_window_set_url_bar_color_fn = nullptr;
WindowSetFullscreenFn g_window_set_fullscreen_fn = nullptr;
WindowSetDownloadFn g_window_set_download_fn = nullptr;
CreateWindowFn g_create_window_fn = nullptr;
DestroyWindowFn g_destroy_window_fn = nullptr;
WindowOnFrameFn g_window_on_frame_fn = nullptr;
WindowResizedFn g_window_resized_fn = nullptr;
WindowSetScaleFn g_window_set_scale_fn = nullptr;
WindowSetActiveFn g_window_set_active_fn = nullptr;
WindowHandleMouseFn g_window_handle_mouse_fn = nullptr;
WindowHandleKeyFn g_window_handle_key_fn = nullptr;
WindowSetActiveTabFn g_window_set_active_tab_fn = nullptr;
WindowSetUrlTextFn g_window_set_url_text_fn = nullptr;
WindowBeginSpaceRenameFn g_window_begin_space_rename_fn = nullptr;
WindowBeginTabRenameFn g_window_begin_tab_rename_fn = nullptr;
WindowOpenBoostEditorFn g_window_open_boost_editor_fn = nullptr;
WindowOpenPaletteFn g_window_open_palette_fn = nullptr;
WindowClosePaletteFn g_window_close_palette_fn = nullptr;
WindowSetGhostFn g_window_set_ghost_fn = nullptr;
WindowClearGhostFn g_window_clear_ghost_fn = nullptr;
WindowSetEmptyFn g_window_set_empty_fn = nullptr;
WindowToggleSidebarFn g_window_toggle_sidebar_fn = nullptr;
WindowSetPaletteSuggestionsFn g_window_set_palette_suggestions_fn = nullptr;
WindowSetExtensionActionsFn g_window_set_extension_actions_fn = nullptr;
WindowSetHistoryFn g_window_set_history_fn = nullptr;
WindowSetDownloadsListFn g_window_set_downloads_fn = nullptr;
WindowSetBoostsListFn g_window_set_boosts_fn = nullptr;

template <typename Fn>
bool LoadSym(const char* name, Fn* out) {
  *out = reinterpret_cast<Fn>(dlsym(g_dylib_handle, name));
  return *out != nullptr;
}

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
  if (!handle || !g_window_handle_mouse_fn) {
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
  } else if (kind == kMouseScroll) {
    delta_x = [event scrollingDeltaX];
    delta_y = [event scrollingDeltaY];
  }
  g_window_handle_mouse_fn(handle, kind, x, y, button,
                           GpuiModifiersFromNSFlags([event modifierFlags]),
                           click_count, delta_x, delta_y);
}

bool LoadGpuiBridgeDylib() {
  if (g_dylib_handle) {
    return true;
  }

  std::vector<std::string> search_paths;
  // Development override for fast iteration: point TANGENT_DYLIB at a freshly
  // built libtangent_ui.dylib (scripts/run-tangent.sh sets this). A normal
  // install falls through to the bundle-adjacent copies below.
  if (const char* dev_dylib = getenv("TANGENT_DYLIB")) {
    search_paths.push_back(dev_dylib);
  }
  base::FilePath exe_dir;
  if (base::PathService::Get(base::DIR_EXE, &exe_dir)) {
    search_paths.push_back(exe_dir.Append("libtangent_ui.dylib").value());
    search_paths.push_back(
        exe_dir.Append("Frameworks/libtangent_ui.dylib").value());
  }

  for (const auto& path : search_paths) {
    g_dylib_handle = dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (g_dylib_handle) {
      LOG(INFO) << "Loaded GPUI bridge from: " << path;
      break;
    }
  }
  if (!g_dylib_handle) {
    LOG(ERROR) << "Failed to load libtangent_ui.dylib: " << dlerror();
    return false;
  }

  bool required_ok =
      LoadSym("tangent_gpui_init", &g_init_fn) &&
      LoadSym("tangent_gpui_create_window", &g_create_window_fn) &&
      LoadSym("tangent_gpui_destroy_window", &g_destroy_window_fn) &&
      LoadSym("tangent_gpui_window_on_frame", &g_window_on_frame_fn) &&
      LoadSym("tangent_gpui_window_handle_mouse", &g_window_handle_mouse_fn) &&
      LoadSym("tangent_gpui_window_handle_key", &g_window_handle_key_fn);
  LoadSym("tangent_gpui_set_spaces", &g_set_spaces_fn);
  LoadSym("tangent_gpui_window_set_tabs", &g_window_set_tabs_fn);
  LoadSym("tangent_gpui_window_set_saved_tabs", &g_window_set_saved_tabs_fn);
  LoadSym("tangent_gpui_window_set_archived_tabs",
          &g_window_set_archived_tabs_fn);
  LoadSym("tangent_gpui_window_set_reading_list",
          &g_window_set_reading_list_fn);
  LoadSym("tangent_gpui_window_set_notes", &g_window_set_notes_fn);
  LoadSym("tangent_gpui_window_open_note", &g_window_open_note_fn);
  LoadSym("tangent_gpui_window_set_account", &g_window_set_account_fn);
  LoadSym("tangent_gpui_window_set_active_space", &g_window_set_active_space_fn);
  LoadSym("tangent_gpui_window_set_sidebar_width", &g_window_set_sidebar_width_fn);
  LoadSym("tangent_gpui_window_set_nav_state", &g_window_set_nav_state_fn);
  LoadSym("tangent_gpui_window_set_zoom", &g_window_set_zoom_fn);
  LoadSym("tangent_gpui_window_set_local_hour", &g_window_set_local_hour_fn);
  LoadSym("tangent_gpui_window_set_url_bar_color",
          &g_window_set_url_bar_color_fn);
  LoadSym("tangent_gpui_window_set_fullscreen", &g_window_set_fullscreen_fn);
  LoadSym("tangent_gpui_window_set_download", &g_window_set_download_fn);
  LoadSym("tangent_gpui_window_resized", &g_window_resized_fn);
  LoadSym("tangent_gpui_window_set_scale", &g_window_set_scale_fn);
  LoadSym("tangent_gpui_window_set_active", &g_window_set_active_fn);
  LoadSym("tangent_gpui_window_set_active_tab", &g_window_set_active_tab_fn);
  LoadSym("tangent_gpui_window_set_url_text", &g_window_set_url_text_fn);
  LoadSym("tangent_gpui_window_begin_space_rename",
          &g_window_begin_space_rename_fn);
  LoadSym("tangent_gpui_window_begin_tab_rename",
          &g_window_begin_tab_rename_fn);
  LoadSym("tangent_gpui_window_open_boost_editor",
          &g_window_open_boost_editor_fn);
  LoadSym("tangent_gpui_window_open_palette", &g_window_open_palette_fn);
  LoadSym("tangent_gpui_window_close_palette", &g_window_close_palette_fn);
  LoadSym("tangent_gpui_window_set_ghost", &g_window_set_ghost_fn);
  LoadSym("tangent_gpui_window_clear_ghost", &g_window_clear_ghost_fn);
  LoadSym("tangent_gpui_window_set_empty", &g_window_set_empty_fn);
  LoadSym("tangent_gpui_window_toggle_sidebar", &g_window_toggle_sidebar_fn);
  LoadSym("tangent_gpui_window_set_palette_suggestions",
          &g_window_set_palette_suggestions_fn);
  LoadSym("tangent_gpui_window_set_extension_actions",
          &g_window_set_extension_actions_fn);
  LoadSym("tangent_gpui_window_set_history", &g_window_set_history_fn);
  LoadSym("tangent_gpui_window_set_downloads", &g_window_set_downloads_fn);
  LoadSym("tangent_gpui_window_set_boosts", &g_window_set_boosts_fn);

  if (!required_ok) {
    LOG(ERROR) << "GPUI bridge missing required symbols";
    dlclose(g_dylib_handle);
    g_dylib_handle = nullptr;
    return false;
  }

  if (int32_t result = g_init_fn(); result != 0) {
    LOG(ERROR) << "GPUI init failed: " << result;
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
// per-extension icon (iconForFileType: — deprecated but still functional and the
// only API that takes a bare extension). Cached: existing files by full path,
// missing files by lowercased extension, so a 200-row push renders only a few
// distinct icons. Returns empty on failure.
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
      icon = exists ? [[NSWorkspace sharedWorkspace] iconForFile:path]
                    : [[NSWorkspace sharedWorkspace] iconForFileType:ext];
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
  const uint8_t* bytes = static_cast<const uint8_t*>(png.bytes);
  return std::vector<uint8_t>(bytes, bytes + png.length);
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

  // Frosted-glass backdrop for the empty state, inserted at the BACK of the
  // content view (below the web-content NSView and the GPUI host view added
  // below). behindWindow blending samples the desktop behind the whole window
  // and blurs it, so the empty island reads as frosted glass instead of a raw
  // transparent hole (the window is already setOpaque:NO / clear background
  // for the desktop show-through, which behindWindow blending requires).
  //
  // View-order invariant: this MUST stay at the bottom of the stack. It is
  // only visible where everything above it is transparent — the GPUI hole and
  // the empty-state content layer (SetBackgroundVisible(false)). When a real
  // page shows, the opaque web-content layer fully occludes it AND we hide it
  // (WindowSetEmptyGpuiMac(false)); it never sits over web content.
  NSVisualEffectView* backdrop_view =
      [[NSVisualEffectView alloc] initWithFrame:[content_view bounds]];
  [backdrop_view setMaterial:NSVisualEffectMaterialUnderWindowBackground];
  [backdrop_view setBlendingMode:NSVisualEffectBlendingModeBehindWindow];
  [backdrop_view setState:NSVisualEffectStateActive];
  [backdrop_view setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  // Hidden until the window enters the empty state; WindowSetEmptyGpuiMac
  // toggles it. (Web content, not this view, backs the non-empty window.)
  [backdrop_view setHidden:YES];
  [content_view addSubview:backdrop_view positioned:NSWindowBelow relativeTo:nil];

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
  LOG(INFO) << "GPUI host view inserted at FRONT of content view";

  void* handle = g_create_window_fn(
      (__bridge void*)gpui_view, frame.size.width, frame.size.height,
      [ns_window backingScaleFactor], browser_view, OnGpuiEvent,
      OnContentBoundsChanged);
  if (!handle) {
    LOG(ERROR) << "Failed to create GPUI window";
    [gpui_view removeFromSuperview];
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

  TangentGpuiHostView* host_view =
      static_cast<TangentGpuiHostView*>(gpui_view);
  host_view.tangentHandle = handle;
  host_view.backdropView = backdrop_view;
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

  return reinterpret_cast<uintptr_t>(handle);
}

void DestroyGpuiBridgeMac(uintptr_t handle) {
  if (!handle) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  TangentGpuiHostView* host_view = g_host_views[key];
  if (host_view) {
    host_view.tangentHandle = nullptr;
    [g_host_views removeObjectForKey:key];
  }
  if (g_destroy_window_fn) {
    g_destroy_window_fn(reinterpret_cast<void*>(handle));
  }
}

void WindowSetGhostGpuiMac(uintptr_t handle,
                           const std::string& tab_uuid,
                           const std::string& title) {
  if (handle && g_window_set_ghost_fn) {
    g_window_set_ghost_fn(reinterpret_cast<void*>(handle), tab_uuid.c_str(),
                          title.c_str());
  }
}

void WindowClearGhostGpuiMac(uintptr_t handle) {
  if (handle && g_window_clear_ghost_fn) {
    g_window_clear_ghost_fn(reinterpret_cast<void*>(handle));
  }
}

void WindowSetEmptyGpuiMac(uintptr_t handle, bool empty) {
  if (handle && g_window_set_empty_fn) {
    g_window_set_empty_fn(reinterpret_cast<void*>(handle), empty);
  }
  // Show the frosted-glass backdrop only while the window is empty; when a page
  // shows it is hidden so the blur never runs behind opaque web content.
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  [host_view.backdropView setHidden:!empty];
}

void WindowToggleSidebarGpuiMac(uintptr_t handle) {
  if (handle && g_window_toggle_sidebar_fn) {
    g_window_toggle_sidebar_fn(reinterpret_cast<void*>(handle));
  }
}

void SetGpuiMouseInterceptMac(uintptr_t handle, bool intercept) {
  TangentGpuiHostView* host_view =
      g_host_views[[NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
  host_view.interceptEvents = intercept;
}

void FrameTickGpuiMac(uintptr_t handle) {
  if (handle && g_window_on_frame_fn) {
    g_window_on_frame_fn(reinterpret_cast<void*>(handle));
  }
}

bool ForwardMouseEventGpuiMac(uintptr_t handle, const ui::MouseEvent& event) {
  if (handle == 0 || !g_window_handle_mouse_fn) {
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

  return g_window_handle_mouse_fn(
      reinterpret_cast<void*>(handle), kind, event.location().x(),
      event.location().y(), ButtonFromEvent(event),
      ModifiersFromEventFlags(event.flags()), click_count, delta_x, delta_y);
}

bool ForwardKeyEventGpuiMac(uintptr_t handle, const ui::KeyEvent& event) {
  if (handle == 0 || !g_window_handle_key_fn) {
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

  return g_window_handle_key_fn(
      reinterpret_cast<void*>(handle),
      event.type() == ui::EventType::kKeyPressed, key.c_str(),
      key_char.empty() ? nullptr : key_char.c_str(),
      ModifiersFromEventFlags(event.flags()), event.is_repeat());
}

void ResizeGpuiBridgeMac(uintptr_t handle,
                         views::Widget* widget,
                         double width,
                         double height) {
  if (handle && g_window_resized_fn) {
    g_window_resized_fn(reinterpret_cast<void*>(handle), width, height);
  }
  // Scale can change when the window moves between displays; resizes
  // accompany that. (TODO(tangent): observe
  // NSWindowDidChangeBackingPropertiesNotification for same-size moves.)
  if (handle && g_window_set_scale_fn && widget) {
    NSWindow* ns_window = widget->GetNativeWindow().GetNativeNSWindow();
    if (ns_window) {
      g_window_set_scale_fn(reinterpret_cast<void*>(handle),
                            [ns_window backingScaleFactor]);
    }
  }
}

void SetTabsGpuiMac(uintptr_t handle, const std::vector<GpuiTabInfo>& tabs) {
  if (!handle || !g_window_set_tabs_fn) {
    return;
  }

  std::vector<std::string> titles;
  std::vector<std::string> urls;
  std::vector<std::string> favicon_urls;
  titles.reserve(tabs.size());
  urls.reserve(tabs.size());
  favicon_urls.reserve(tabs.size());
  for (const auto& tab : tabs) {
    titles.push_back(tab.title);
    urls.push_back(tab.url);
    favicon_urls.push_back(tab.favicon_url);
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
    // g_set_tabs_fn call, and Rust copies the bytes during the call.
    ffi_tab.favicon_png =
        tabs[i].favicon_png.empty() ? nullptr : tabs[i].favicon_png.data();
    ffi_tab.favicon_png_len = tabs[i].favicon_png.size();
    ffi_tab.is_pinned = tabs[i].is_pinned;
    ffi_tab.is_loading = tabs[i].is_loading;
    ffi_tab.is_audible = tabs[i].is_audible;
    ffi_tab.is_muted = tabs[i].is_muted;
    ffi_tab.split_group = tabs[i].split_group;
    ffi_tab.is_reader = tabs[i].is_reader;
    ffi_tabs.push_back(ffi_tab);
  }

  g_window_set_tabs_fn(reinterpret_cast<void*>(handle),
                       ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                       ffi_tabs.size());
}

void SetSpacesGpuiMac(const std::vector<GpuiSpaceInfo>& spaces) {
  if (!g_set_spaces_fn) {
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
    ffi_space.profile_name = space.profile_name.c_str();
    std::copy(space.seed_colors.begin(), space.seed_colors.end(),
              ffi_space.seed_colors);
    ffi_space.grain = space.grain;
    ffi_space.appearance = space.appearance;
    ffi_spaces.push_back(ffi_space);
  }

  g_set_spaces_fn(ffi_spaces.empty() ? nullptr : ffi_spaces.data(),
                  ffi_spaces.size());
}

void SetSavedTabsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiSavedTabInfo>& tabs) {
  if (!handle || !g_window_set_saved_tabs_fn) {
    return;
  }

  // Keep the string backing alive for the duration of the FFI call (Rust
  // copies during the call); point the FFI structs at it.
  std::vector<std::string> titles;
  std::vector<std::string> urls;
  titles.reserve(tabs.size());
  urls.reserve(tabs.size());
  for (const auto& tab : tabs) {
    titles.push_back(tab.title);
    urls.push_back(tab.url);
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
    ffi_tab.is_loaded = tabs[i].is_loaded;
    ffi_tab.is_active = tabs[i].is_active;
    ffi_tabs.push_back(ffi_tab);
  }

  g_window_set_saved_tabs_fn(reinterpret_cast<void*>(handle),
                             ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                             ffi_tabs.size());
}

void SetArchivedTabsGpuiMac(uintptr_t handle,
                            const std::vector<GpuiArchivedTabInfo>& tabs) {
  if (!handle || !g_window_set_archived_tabs_fn) {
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
  g_window_set_archived_tabs_fn(reinterpret_cast<void*>(handle),
                                ffi_tabs.empty() ? nullptr : ffi_tabs.data(),
                                ffi_tabs.size());
}

void SetReadingListGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiReadingListEntryInfo>& entries) {
  if (!handle || !g_window_set_reading_list_fn) {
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
  g_window_set_reading_list_fn(
      reinterpret_cast<void*>(handle),
      ffi_entries.empty() ? nullptr : ffi_entries.data(), ffi_entries.size());
}

void SetNotesGpuiMac(uintptr_t handle,
                     const std::vector<GpuiNoteInfo>& notes) {
  if (!handle || !g_window_set_notes_fn) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it).
  std::vector<std::string> ids;
  std::vector<std::string> titles;
  std::vector<std::string> bodies;
  ids.reserve(notes.size());
  titles.reserve(notes.size());
  bodies.reserve(notes.size());
  for (const auto& note : notes) {
    ids.push_back(note.id);
    titles.push_back(note.title);
    bodies.push_back(note.body);
  }
  std::vector<FFINote> ffi_notes;
  ffi_notes.reserve(notes.size());
  for (size_t i = 0; i < notes.size(); i++) {
    FFINote ffi_note;
    ffi_note.id = ids[i].c_str();
    ffi_note.title = titles[i].c_str();
    ffi_note.body = bodies[i].c_str();
    ffi_note.updated_time_unix_sec = notes[i].updated_time_unix_sec;
    ffi_notes.push_back(ffi_note);
  }
  g_window_set_notes_fn(reinterpret_cast<void*>(handle),
                        ffi_notes.empty() ? nullptr : ffi_notes.data(),
                        ffi_notes.size());
}

void OpenNoteGpuiMac(uintptr_t handle, const std::string& id) {
  if (handle && g_window_open_note_fn) {
    g_window_open_note_fn(reinterpret_cast<void*>(handle), id.c_str());
  }
}

void SetAccountGpuiMac(uintptr_t handle,
                       bool signed_in,
                       const std::string& email,
                       const std::string& name,
                       const std::vector<uint8_t>& avatar_png,
                       uint8_t sync_state) {
  if (!handle || !g_window_set_account_fn) {
    return;
  }
  // email/name are always valid C strings ("" when signed out; the Rust side
  // maps null/"" to an empty String either way). The PNG bytes point directly
  // at the caller's std::vector, which outlives this call; Rust copies during
  // the call.
  g_window_set_account_fn(
      reinterpret_cast<void*>(handle), signed_in, email.c_str(), name.c_str(),
      avatar_png.empty() ? nullptr : avatar_png.data(), avatar_png.size(),
      sync_state);
}

void SetActiveSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id) {
  if (handle && g_window_set_active_space_fn && space_id) {
    g_window_set_active_space_fn(reinterpret_cast<void*>(handle), space_id);
  }
}

void SetSidebarWidthGpuiMac(uintptr_t handle, double width) {
  if (handle && g_window_set_sidebar_width_fn) {
    g_window_set_sidebar_width_fn(reinterpret_cast<void*>(handle), width);
  }
}

void SetNavStateGpuiMac(uintptr_t handle, bool can_go_back, bool can_go_forward) {
  if (handle && g_window_set_nav_state_fn) {
    g_window_set_nav_state_fn(reinterpret_cast<void*>(handle), can_go_back,
                              can_go_forward);
  }
}

void SetZoomGpuiMac(uintptr_t handle, int percent) {
  if (handle && g_window_set_zoom_fn) {
    g_window_set_zoom_fn(reinterpret_cast<void*>(handle),
                         static_cast<int32_t>(percent));
  }
}

void SetLocalHourGpuiMac(uintptr_t handle, uint8_t hour) {
  if (handle && g_window_set_local_hour_fn) {
    g_window_set_local_hour_fn(reinterpret_cast<void*>(handle), hour);
  }
}

void WindowSetUrlBarColorGpuiMac(uintptr_t handle, uint32_t rgba) {
  if (handle && g_window_set_url_bar_color_fn) {
    g_window_set_url_bar_color_fn(reinterpret_cast<void*>(handle), rgba);
  }
}

void WindowSetFullscreenGpuiMac(uintptr_t handle, bool fullscreen) {
  if (handle && g_window_set_fullscreen_fn) {
    g_window_set_fullscreen_fn(reinterpret_cast<void*>(handle), fullscreen);
  }
}

void WindowSetDownloadGpuiMac(uintptr_t handle,
                              const std::string& filename,
                              float progress,
                              uint8_t state) {
  if (handle && g_window_set_download_fn) {
    g_window_set_download_fn(reinterpret_cast<void*>(handle), filename.c_str(),
                             progress, state);
  }
}

void WindowSetActiveTabGpuiMac(uintptr_t handle, const uint8_t* tab_id) {
  if (handle && g_window_set_active_tab_fn && tab_id) {
    g_window_set_active_tab_fn(reinterpret_cast<void*>(handle), tab_id);
  }
}

void WindowSetUrlTextGpuiMac(uintptr_t handle, const std::string& url) {
  if (handle && g_window_set_url_text_fn) {
    g_window_set_url_text_fn(reinterpret_cast<void*>(handle), url.c_str());
  }
}

void BeginSpaceRenameGpuiMac(uintptr_t handle, const std::string& space_id) {
  if (handle && g_window_begin_space_rename_fn) {
    g_window_begin_space_rename_fn(reinterpret_cast<void*>(handle),
                                   space_id.c_str());
  }
}

void BeginTabRenameGpuiMac(uintptr_t handle, const std::string& tab_id) {
  if (handle && g_window_begin_tab_rename_fn) {
    g_window_begin_tab_rename_fn(reinterpret_cast<void*>(handle),
                                 tab_id.c_str());
  }
}

void OpenBoostEditorGpuiMac(uintptr_t handle,
                            const std::string& origin,
                            const std::string& css,
                            bool enabled) {
  if (handle && g_window_open_boost_editor_fn) {
    g_window_open_boost_editor_fn(reinterpret_cast<void*>(handle),
                                  origin.c_str(), css.c_str(), enabled);
  }
}

void WindowOpenPaletteGpuiMac(uintptr_t handle, int mode) {
  if (handle && g_window_open_palette_fn) {
    g_window_open_palette_fn(reinterpret_cast<void*>(handle),
                             static_cast<uint8_t>(mode));
  }
}

void WindowClosePaletteGpuiMac(uintptr_t handle) {
  if (handle && g_window_close_palette_fn) {
    g_window_close_palette_fn(reinterpret_cast<void*>(handle));
  }
}

void SetPaletteSuggestionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiPaletteSuggestion>& suggestions) {
  if (!handle || !g_window_set_palette_suggestions_fn) {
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

  g_window_set_palette_suggestions_fn(
      reinterpret_cast<void*>(handle),
      ffi_items.empty() ? nullptr : ffi_items.data(), ffi_items.size());
}

void SetHistoryGpuiMac(uintptr_t handle,
                       const std::vector<GpuiHistoryEntryInfo>& entries,
                       int64_t local_midnight_unix_sec,
                       int32_t today_ymd) {
  if (!handle || !g_window_set_history_fn) {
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
  g_window_set_history_fn(
      reinterpret_cast<void*>(handle),
      ffi_entries.empty() ? nullptr : ffi_entries.data(), ffi_entries.size(),
      local_midnight_unix_sec, today_ymd);
}

void SetDownloadsListGpuiMac(uintptr_t handle,
                             const std::vector<GpuiDownloadRowInfo>& rows) {
  if (!handle || !g_window_set_downloads_fn) {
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
  // into stable storage across the call. DownloadRowIconPng caches per extension,
  // so a 200-row push renders only a handful of distinct icons.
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
  g_window_set_downloads_fn(
      reinterpret_cast<void*>(handle),
      ffi_rows.empty() ? nullptr : ffi_rows.data(), ffi_rows.size());
}

void SetBoostsListGpuiMac(uintptr_t handle,
                          const std::vector<GpuiBoostRowInfo>& rows) {
  if (!handle || !g_window_set_boosts_fn) {
    return;
  }
  // Keep the string backing alive across the FFI call (Rust copies during it);
  // point the FFI structs at it. Mirrors SetDownloadsListGpuiMac.
  std::vector<std::string> origins;
  std::vector<std::string> previews;
  origins.reserve(rows.size());
  previews.reserve(rows.size());
  for (const auto& row : rows) {
    origins.push_back(row.origin);
    previews.push_back(row.css_preview);
  }
  std::vector<FFIBoostRow> ffi_rows;
  ffi_rows.reserve(rows.size());
  for (size_t i = 0; i < rows.size(); i++) {
    FFIBoostRow ffi_row;
    ffi_row.origin = origins[i].c_str();
    ffi_row.enabled = rows[i].enabled;
    ffi_row.css_preview = previews[i].c_str();
    ffi_rows.push_back(ffi_row);
  }
  g_window_set_boosts_fn(
      reinterpret_cast<void*>(handle),
      ffi_rows.empty() ? nullptr : ffi_rows.data(), ffi_rows.size());
}

void SetExtensionActionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiExtensionActionInfo>& actions) {
  if (!handle || !g_window_set_extension_actions_fn) {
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
    ffi_actions.push_back(ffi_action);
  }

  g_window_set_extension_actions_fn(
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
