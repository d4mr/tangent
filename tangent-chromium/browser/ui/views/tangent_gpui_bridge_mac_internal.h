// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_BRIDGE_MAC_INTERNAL_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_BRIDGE_MAC_INTERNAL_H_

#include <cstddef>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

#include "base/check_is_test.h"
#include "base/functional/callback.h"
#include "base/no_destructor.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent_gpui.h"

// Only Objective-C++ translation units include this header.
@class NSView;
@class NSWindow;
@class TangentGpuiHostView;

// The loaded GPUI bridge, shared by the bridge's translation units
// (tangent_browser_view_mac.mm loads it; tangent_browser_view_mac_push.mm
// marshals facts into it; tangent_browser_view_mac_window.mm applies window
// effects). Nothing else includes this header. Every object here is defined
// once, in tangent_browser_view_mac.mm.
namespace tangent::gpui_bridge_internal {

// The dylib's resolved function-pointer surface: one member per exported
// symbol, each named after its symbol minus the "tangent_gpui_" prefix
// (kApiSymbols in LoadGpuiBridgeDylib relies on this). Every symbol is part of
// one exact-version ABI; the loader rejects the whole bridge if any is absent.
struct TangentGpuiApi {
#define TANGENT_GPUI_API_MEMBER(name) \
  decltype(&tangent_gpui_##name) name = nullptr;
  TANGENT_GPUI_FOR_EACH_ENTRY_POINT(TANGENT_GPUI_API_MEMBER)
#undef TANGENT_GPUI_API_MEMBER
};

extern TangentGpuiApi g_api;

// Native file icon, cached by path. Used for app bundles and downloads.
std::vector<uint8_t> FileIconPng(const std::string& path_utf8);

// Has the bridge loaded? (See the definition.)
bool GpuiBridgeReady();

// Loads the bridge if it has not been loaded. Idempotent.
bool LoadGpuiBridgeDylib();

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

// The host NSView mounted for a GPUI window handle; nil for an unknown or
// zero handle. g_host_views is defined in tangent_browser_view_mac.mm.
TangentGpuiHostView* HostViewFor(uintptr_t handle);

// Pins the traffic-light cluster to Tangent's frame inset. Idempotent.
void PositionTrafficLights(NSWindow* window);

// VLOG(1) receipt of the content view's subview order, back to front.
void LogContentViewOrder(NSView* content_view, const char* tag);

extern TestHook<void(double)> g_backing_scale_callback_for_testing;
extern TestHook<void(size_t)> g_tabs_push_callback_for_testing;
extern TestHook<void(uintptr_t, const std::vector<GpuiSavedTabInfo>&)>
    g_saved_tabs_push_callback_for_testing;
extern TestHook<void(const std::vector<GpuiDownloadRowInfo>&, size_t)>
    g_downloads_list_push_callback_for_testing;
extern TestHook<void(const std::vector<GpuiDownloadRowInfo>&)>
    g_active_downloads_push_callback_for_testing;
extern TestHook<void(size_t)> g_spaces_push_callback_for_testing;
extern TestHook<void(size_t)> g_profiles_push_callback_for_testing;
extern TestHook<void(const std::string&, ProfileDeletionRefusal)>
    g_profile_deletion_refused_push_callback_for_testing;
extern TestHook<void(const ExtensionRefusalFact&)>
    g_extension_refused_push_callback_for_testing;
extern TestHook<void(uintptr_t)> g_seal_push_callback_for_testing;
extern TestHook<void(uintptr_t, const std::string&, uint8_t)>
    g_page_push_callback_for_testing;
extern TestHook<void(uintptr_t, int, bool)> g_run_command_callback_for_testing;
extern TestHook<void(uintptr_t, int, bool)> g_zoom_push_callback_for_testing;
extern TestHook<void(uintptr_t, const std::vector<GpuiSurfaceInfo>&)>
    g_surfaces_push_callback_for_testing;
extern TestHook<void(uintptr_t, const GpuiSiteControls&)>
    g_site_controls_push_callback_for_testing;

}  // namespace tangent::gpui_bridge_internal

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_BRIDGE_MAC_INTERNAL_H_
