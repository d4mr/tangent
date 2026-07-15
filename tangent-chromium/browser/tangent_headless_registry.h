// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
#define TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_

#include <cstdint>
#include <string>

class BrowserWindowInterface;

namespace tangent {

// Browser roles are explicit creation-time identity, never inferred from
// visibility, bounds, tab count, or which Browser happened to be found first.
// The numeric values are part of the narrow Browser::CreateParams wiring; keep
// them stable and in sync with the constants installed by apply-wiring.py.
enum class InternalBrowserRole : int32_t {
  kNone = 0,
  kParking = 1,
  kPresenter = 2,
};

struct InternalBrowserInfo {
  InternalBrowserRole role = InternalBrowserRole::kNone;
  // Empty for process-global parking Browsers. Presenters are scoped to one
  // stable Tangent viewport UUID.
  std::string viewport_id;
  // Empty while a presenter is unmounted; otherwise the space whose content
  // it currently presents.
  std::string mounted_space_id;
};

// Registration happens in Browser's constructor before BrowserWindowFeatures
// initializes extension controllers. This ordering is load-bearing: a
// post-Browser::Create marker races windows.onCreated and popup dispatch.
// All functions are UI-thread only; SessionIDs are never reused in-process.
void RegisterInternalBrowser(int32_t window_session_id,
                             InternalBrowserRole role,
                             std::string viewport_id);
void UnregisterInternalBrowser(int32_t window_session_id);
const InternalBrowserInfo* GetInternalBrowserInfo(int32_t window_session_id);
InternalBrowserRole GetInternalBrowserRole(int32_t window_session_id);
bool IsInternalBrowserWindowId(int32_t window_session_id);
void SetInternalBrowserMountedSpace(int32_t window_session_id,
                                    std::string space_id);

// Compatibility names for the shipping transplant code while it migrates
// from the old undifferentiated "headless home" concept. A parking Browser is
// the old home; presenters are also internal but are intentionally not homes.
void RegisterHeadlessHomeWindow(int32_t window_session_id);
void UnregisterHeadlessHomeWindow(int32_t window_session_id);
bool IsHeadlessHomeWindowId(int32_t window_session_id);

// Convenience overload for call sites that hold the window object rather
// than its id. Null-safe (returns false).
bool IsHeadlessHomeBrowser(const BrowserWindowInterface* browser);
bool IsInternalBrowser(const BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
