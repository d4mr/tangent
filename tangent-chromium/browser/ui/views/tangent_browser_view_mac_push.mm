// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The bridge's pushes: Chromium facts marshalled into tangent_gpui.h structs
// and handed to the loaded bridge (tangent_gpui_bridge_mac_internal.h).

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/update/tangent_updater_mac.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"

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
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"

namespace tangent {

using gpui_bridge_internal::CallWindow;
using gpui_bridge_internal::GpuiBridgeReady;
using gpui_bridge_internal::InstallTestHook;
using gpui_bridge_internal::LoadGpuiBridgeDylib;
using gpui_bridge_internal::RunTestHook;
using gpui_bridge_internal::TangentGpuiApi;
using gpui_bridge_internal::g_api;
using gpui_bridge_internal::g_backing_scale_callback_for_testing;
using gpui_bridge_internal::g_extension_refused_push_callback_for_testing;
using gpui_bridge_internal::g_page_push_callback_for_testing;
using gpui_bridge_internal::g_profile_deletion_refused_push_callback_for_testing;
using gpui_bridge_internal::g_profiles_push_callback_for_testing;
using gpui_bridge_internal::g_run_command_callback_for_testing;
using gpui_bridge_internal::g_active_downloads_push_callback_for_testing;
using gpui_bridge_internal::g_downloads_list_push_callback_for_testing;
using gpui_bridge_internal::g_saved_tabs_push_callback_for_testing;
using gpui_bridge_internal::g_seal_push_callback_for_testing;
using gpui_bridge_internal::g_site_controls_push_callback_for_testing;
using gpui_bridge_internal::g_spaces_push_callback_for_testing;
using gpui_bridge_internal::g_surfaces_push_callback_for_testing;
using gpui_bridge_internal::g_tabs_push_callback_for_testing;
using gpui_bridge_internal::g_zoom_push_callback_for_testing;

// Renders a download row's file-type icon to 32x32 PNG bytes. Uses the concrete
// file's icon (iconForFile:) when it still exists on disk; else the generic
// per-extension icon. Cached: existing files by full path, missing files by
// lowercased extension, so a 200-row push renders only a few distinct icons.
// Returns empty on failure.
std::vector<uint8_t> gpui_bridge_internal::FileIconPng(const std::string& path_utf8) {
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
      // Application icons are displayed at 30 points in onboarding.
      side = [ext.lowercaseString isEqualToString:@"app"] ? 64 : 32;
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
    ffi_tab.capture_flags = tab.capture_flags;
    ffi_tab.can_go_back = tab.can_go_back;
    ffi_tab.can_go_forward = tab.can_go_forward;
    ffi_tab.security_level = tab.security_level;
    ffi_tab.url_bar_color = tab.url_bar_color;
    ffi_tab.split_stacked = tab.split_stacked;
    ffi_tab.in_other_window = tab.in_other_window;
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
    ffi_space.host_bound = space.host_bound;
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

static_assert(
    static_cast<uint8_t>(ProfileDeletionRefusal::kWindowCouldNotMove) ==
    TANGENT_PROFILE_DELETION_REFUSED_WINDOW_COULD_NOT_MOVE);
static_assert(
    static_cast<uint8_t>(ProfileDeletionRefusal::kDeletionInProgress) ==
    TANGENT_PROFILE_DELETION_REFUSED_DELETION_IN_PROGRESS);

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

void CatalogUnavailableGpuiMac(uintptr_t handle, bool older_schema) {
  CallWindow(handle, &TangentGpuiApi::window_catalog_unavailable, older_schema);
}

void SetSavedTabsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiSavedTabInfo>& tabs) {
  if (!handle) {
    return;
  }
  RunTestHook(g_saved_tabs_push_callback_for_testing, handle, tabs);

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
    ffi_tab.split_layout = tab.split_layout;
    ffi_tab.folder_open = tab.folder_open;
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

void WindowSetPageEngineGpuiMac(uintptr_t handle, webkit::PageEngine engine) {
  CallWindow(handle, &TangentGpuiApi::window_set_page_engine,
             static_cast<uint8_t>(engine));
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
  info.engine_remembered = controls.engine_remembered;
  info.engine_switchable = controls.engine_switchable;
  g_api.window_set_site_controls(reinterpret_cast<void*>(handle), &info);
}

void EndSiteControlsGpuiMac(uintptr_t handle) {
  CallWindow(handle, &TangentGpuiApi::window_set_site_controls,
             static_cast<const TangentSiteControlsInfo*>(nullptr));
}

void SetUpdateNoticeGpuiMac(uintptr_t handle, const updater::Notice& notice) {
  CallWindow(handle, &TangentGpuiApi::window_set_update_notice,
             notice.phase.c_str(), notice.build.c_str(), notice.version.c_str(),
             notice.automatic_checks, notice.automatic_downloads,
             notice.sidebar_visible, notice.percent, notice.can_check);
}

void SetLocalHourGpuiMac(uintptr_t handle, uint8_t hour) {
  CallWindow(handle, &TangentGpuiApi::window_set_local_hour, hour);
}

void WindowSetUrlBarColorGpuiMac(uintptr_t handle, uint32_t rgba) {
  CallWindow(handle, &TangentGpuiApi::window_set_url_bar_color, rgba);
}

void WindowSetSidebarWidthGpuiMac(uintptr_t handle, double width) {
  CallWindow(handle, &TangentGpuiApi::window_set_sidebar_width, width);
}

void WindowSetFullscreenGpuiMac(uintptr_t handle, bool fullscreen) {
  CallWindow(handle, &TangentGpuiApi::window_set_fullscreen, fullscreen);
}

void WindowSetMediaGpuiMac(uintptr_t handle,
                           const std::array<uint8_t, 16>* tab_id,
                           const std::string& profile_key,
                           const std::string& title,
                           bool playing,
                           bool can_previous,
                           bool can_next,
                           const std::vector<uint8_t>& artwork_png,
                           bool can_mute,
                           bool player_muted) {
  if (!handle) {
    return;
  }
  CHECK(!tab_id || !profile_key.empty());
  g_api.window_set_media(
      reinterpret_cast<void*>(handle), tab_id ? tab_id->data() : nullptr,
      profile_key.c_str(), title.c_str(), playing, can_previous, can_next,
      artwork_png.empty() ? nullptr : artwork_png.data(), artwork_png.size(),
      can_mute, player_muted);
}

void WindowSetMediaPositionGpuiMac(uintptr_t handle,
                                   uint64_t duration_ms,
                                   uint64_t position_ms,
                                   double playback_rate) {
  CallWindow(handle, &TangentGpuiApi::window_set_media_position, duration_ms,
             position_ms, playback_rate);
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
static_assert(TANGENT_COMMAND_IDC_NEW_SPLIT_TAB == IDC_NEW_SPLIT_TAB);
static_assert(TANGENT_COMMAND_IDC_CYCLE_TO_NEXT_TAB == IDC_CYCLE_TO_NEXT_TAB);
static_assert(TANGENT_COMMAND_IDC_CYCLE_TO_PREV_TAB == IDC_CYCLE_TO_PREV_TAB);
static_assert(TANGENT_COMMAND_IDC_COPY_URL == IDC_COPY_URL);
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
// IDC_ASK_GOOGLE_ABOUT_THIS_PAGE) and below the menu
// placeholders, which grow down from 57343.
static_assert(TANGENT_COMMAND_TANGENT_FIRST > IDC_ASK_GOOGLE_ABOUT_THIS_PAGE);
static_assert(TANGENT_COMMAND_TANGENT_LAST < IDC_OTHER_DEVICE_TABS_MENU);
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
      case TANGENT_COMMAND_MENU_EDIT:
        menu = SubmenuWithTag(main_menu, IDC_EDIT_MENU);
        break;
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
      NSInteger index = binding.menu == TANGENT_COMMAND_MENU_EDIT
                            ? [menu indexOfItemWithTag:IDC_CONTENT_CONTEXT_COPY] + 1
                            : 0;
      [menu insertItem:item atIndex:index];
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

int WindowCommandStateGpuiMac(uintptr_t handle, int command_id) {
  return handle ? g_api.window_command_state(reinterpret_cast<void*>(handle),
                                             static_cast<int32_t>(command_id))
                : TANGENT_COMMAND_STATE_UNCLAIMED;
}

void WindowSetChromeKeyboardGpuiMac(uintptr_t handle, bool held) {
  CallWindow(handle, &TangentGpuiApi::window_set_chrome_keyboard, held);
}

void WindowSetPageKeyboardGpuiMac(uintptr_t handle, bool held) {
  CallWindow(handle, &TangentGpuiApi::window_set_page_keyboard, held);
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
                       uint64_t generation,
                       bool has_more,
                       bool archive_unreadable) {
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
    ffi_entry.archived_id =
        entry.archived_id.empty() ? nullptr : entry.archived_id.c_str();
    ffi_entry.archived_unix_sec = entry.archived_unix_sec;
    ffi_entries.push_back(ffi_entry);
  }
  g_api.window_set_history(reinterpret_cast<void*>(handle),
                           ffi_entries.empty() ? nullptr : ffi_entries.data(),
                           ffi_entries.size(), local_midnight_unix_sec,
                           generation, has_more, archive_unreadable);
}

namespace {

// Strings point into `rows`, which outlives the call (Rust copies during it).
// Each row's file-type icon resolves to 32x32 PNG bytes host-side (NSWorkspace
// is AppKit-only), kept in `icon_pngs` so the FFI structs point into stable
// storage across the call. FileIconPng caches per extension, so a
// 200-row push renders only a handful of distinct icons.
std::vector<TangentDownloadRowInfo> FfiDownloadRows(
    const std::vector<GpuiDownloadRowInfo>& rows,
    std::vector<std::vector<uint8_t>>& icon_pngs) {
  icon_pngs.reserve(rows.size());
  std::vector<TangentDownloadRowInfo> ffi_rows;
  ffi_rows.reserve(rows.size());
  for (const auto& row : rows) {
    icon_pngs.push_back(row.icon_png.empty() ? gpui_bridge_internal::FileIconPng(row.path)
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
    ffi_row.received_bytes = row.received_bytes;
    ffi_row.total_bytes = row.total_bytes;
    ffi_row.state = static_cast<uint8_t>(row.state);
    ffi_row.actions = row.actions;
    ffi_rows.push_back(ffi_row);
  }
  return ffi_rows;
}

}  // namespace

void SetDownloadsListGpuiMac(uintptr_t handle,
                             const std::vector<GpuiDownloadRowInfo>& rows,
                             size_t total) {
  if (!handle) {
    return;
  }
  RunTestHook(g_downloads_list_push_callback_for_testing, rows, total);
  std::vector<std::vector<uint8_t>> icon_pngs;
  const std::vector<TangentDownloadRowInfo> ffi_rows =
      FfiDownloadRows(rows, icon_pngs);
  g_api.window_set_downloads(reinterpret_cast<void*>(handle),
                             ffi_rows.empty() ? nullptr : ffi_rows.data(),
                             ffi_rows.size(), total);
}

void SetNoticeGpuiMac(uintptr_t handle, const std::string& text) {
  if (!handle) {
    return;
  }
  g_api.window_set_notice(reinterpret_cast<void*>(handle), text.c_str());
}

void SetRecentDownloadsGpuiMac(uintptr_t handle,
                               const std::vector<GpuiDownloadRowInfo>& rows,
                               uint32_t completed_id) {
  std::vector<std::vector<uint8_t>> icon_pngs;
  const auto ffi_rows = FfiDownloadRows(rows, icon_pngs);
  g_api.window_set_recent_downloads(reinterpret_cast<void*>(handle),
                                    ffi_rows.empty() ? nullptr : ffi_rows.data(),
                                    ffi_rows.size(), completed_id);
}

void SetActiveDownloadsGpuiMac(uintptr_t handle,
                               const std::vector<GpuiDownloadRowInfo>& rows) {
  if (!handle) {
    return;
  }
  RunTestHook(g_active_downloads_push_callback_for_testing, rows);
  std::vector<std::vector<uint8_t>> icon_pngs;
  const std::vector<TangentDownloadRowInfo> ffi_rows =
      FfiDownloadRows(rows, icon_pngs);
  g_api.window_set_active_downloads(
      reinterpret_cast<void*>(handle),
      ffi_rows.empty() ? nullptr : ffi_rows.data(), ffi_rows.size());
}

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
                          .text = item.text.c_str(),
                          .png = item.png.empty() ? nullptr : item.png.data(),
                          .png_len = item.png.size()});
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

void SetInstalledExtensionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiInstalledExtensionInfo>& extensions,
    bool developer_mode) {
  if (!handle) {
    return;
  }

  std::vector<TangentInstalledExtensionInfo> ffi_rows;
  ffi_rows.reserve(extensions.size());
  for (const auto& ext : extensions) {
    TangentInstalledExtensionInfo row;
    row.id = ext.id.c_str();
    row.name = ext.name.c_str();
    row.version = ext.version.c_str();
    row.description = ext.description.c_str();
    row.icon_png = ext.icon_png.empty() ? nullptr : ext.icon_png.data();
    row.icon_png_len = ext.icon_png.size();
    uint32_t flags = 0;
    if (ext.enabled) {
      flags |= TANGENT_EXTENSION_FLAG_ENABLED;
    }
    if (ext.pinned) {
      flags |= TANGENT_EXTENSION_FLAG_PINNED;
    }
    if (ext.can_pin) {
      flags |= TANGENT_EXTENSION_FLAG_CAN_PIN;
    }
    if (ext.is_unpacked) {
      flags |= TANGENT_EXTENSION_FLAG_IS_UNPACKED;
    }
    if (ext.can_disable) {
      flags |= TANGENT_EXTENSION_FLAG_CAN_DISABLE;
    }
    if (ext.can_uninstall) {
      flags |= TANGENT_EXTENSION_FLAG_CAN_UNINSTALL;
    }
    row.flags = flags;
    ffi_rows.push_back(row);
  }

  g_api.window_set_installed_extensions(
      reinterpret_cast<void*>(handle),
      ffi_rows.empty() ? nullptr : ffi_rows.data(), ffi_rows.size(),
      developer_mode);
}

void SetBackHistoryGpuiMac(uintptr_t handle,
                           int request,
                           const std::string& rows) {
  CallWindow(handle, &TangentGpuiApi::window_set_back_history, request,
             rows.c_str());
}

void SetSavedDataGpuiMac(uintptr_t handle, const std::string& json,
                         const std::vector<uint8_t>& image) {
  if (handle && g_api.window_set_saved_data) {
    g_api.window_set_saved_data(reinterpret_cast<void*>(handle), json.c_str(),
                                image.data(), image.size());
  }
}

void SetBrowserSettingsJsonGpuiMac(uintptr_t handle, const std::string& json) {
  if (!g_api.window_set_browser_settings_json || handle == 0) {
    return;
  }
  g_api.window_set_browser_settings_json(reinterpret_cast<void*>(handle),
                                         json.c_str());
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
