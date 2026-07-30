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
  // Value 2 is reserved for the removed per-viewport presenter role. Never
  // reuse it: role values cross the narrow Browser::CreateParams boundary.
  kSpace = 3,
  // One hidden Browser per profile owning that profile's LIVE favorite
  // instances. Session-persisted and restored hidden exactly like kSpace. Its
  // active tab follows focus: a follower for stock command routing, never a
  // source of truth or resolution input. Values are append-only: they cross
  // the Browser::CreateParams wiring and the session extra-data contract.
  kFavoritesHost = 4,
  // A visible, sealed OTR window. Its own TabStripModel is the sole host for
  // its one ephemeral logical space. The creation-time tag suppresses stock
  // physical extension exposure but is deliberately not "internal": it has
  // a real native window and TangentBrowserView.
  kEphemeralViewport = 5,
};

struct InternalBrowserInfo {
  InternalBrowserRole role = InternalBrowserRole::kNone;
  // Empty for permanent space hosts. Retained only for the bounded legacy
  // parking/import path.
  std::string viewport_id;
  // Immutable creation-time identity for kSpace. Empty for every other role
  // (a kFavoritesHost is identified by its Profile alone).
  std::string space_id;
};

// Registration happens in Browser's constructor before BrowserWindowFeatures
// initializes extension controllers. This ordering is load-bearing: a
// post-Browser::Create marker races windows.onCreated and popup dispatch.
// All functions are UI-thread only; SessionIDs are never reused in-process.
void RegisterInternalBrowser(int32_t window_session_id,
                             InternalBrowserRole role,
                             std::string viewport_id,
                             std::string space_id = {});
void UnregisterInternalBrowser(int32_t window_session_id);
const InternalBrowserInfo* GetInternalBrowserInfo(int32_t window_session_id);
InternalBrowserRole GetInternalBrowserRole(int32_t window_session_id);
bool IsInternalBrowserWindowId(int32_t window_session_id);
bool IsEphemeralViewportWindowId(int32_t window_session_id);
// Physical Browsers replaced by Tangent's logical extension topology.
bool IsTangentLogicalBrowserWindowId(int32_t window_session_id);

// Compatibility names for the shipping transplant code while it migrates
// from the old undifferentiated "headless home" concept. A parking Browser is
// the old import staging owner; permanent space hosts are not homes.
void RegisterHeadlessHomeWindow(int32_t window_session_id);
void UnregisterHeadlessHomeWindow(int32_t window_session_id);
bool IsHeadlessHomeWindowId(int32_t window_session_id);

// Convenience overload for call sites that hold the window object rather
// than its id. Null-safe (returns false).
bool IsHeadlessHomeBrowser(const BrowserWindowInterface* browser);
bool IsInternalBrowser(const BrowserWindowInterface* browser);
bool IsEphemeralViewportBrowser(const BrowserWindowInterface* browser);
bool IsTangentLogicalBrowser(const BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
