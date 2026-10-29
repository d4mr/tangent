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
// The numeric values are part of the narrow BrowserWindowCreateParams wiring
// and stay in sync with the constants installed by apply-wiring.py.
enum class InternalBrowserRole : int32_t {
  kNone = 0,
  kSpace = 1,
  // One hidden Browser per profile owning that profile's LIVE favorite
  // instances. Session-persisted and restored hidden exactly like kSpace. Its
  // active tab follows focus: a follower for stock command routing, never a
  // source of truth or resolution input.
  kFavoritesHost = 2,
  // A visible, sealed OTR window. Its own TabStripModel is the sole host for
  // its one ephemeral logical space. The creation-time tag suppresses stock
  // physical extension exposure but is deliberately not "internal": it has
  // a real native window and TangentBrowserView.
  kEphemeralViewport = 3,
  // One session-omitted transient host for one anchor-keyed Peek. The role is
  // creation-time; the anchor and generation bind once, either at creation or —
  // for a pre-armed SPARE host — through BindPeekHost at the moment the Peek is
  // created. Placement never derives from the host or BrowserList.
  kPeek = 4,
};

struct InternalBrowserInfo {
  InternalBrowserRole role = InternalBrowserRole::kNone;
  // Immutable creation-time identity for kSpace. Empty for every other role
  // (a kFavoritesHost is identified by its Profile alone).
  std::string space_id;
  // kPeek binding. Empty/zero while the host is an UNBOUND spare; set
  // exactly once (creation or BindPeekHost) and never changed after.
  std::string peek_anchor_tab_id;
  uint64_t peek_generation = 0;

  bool peek_bound() const {
    return !peek_anchor_tab_id.empty() && peek_generation != 0;
  }
};

// Registration happens in Browser's constructor before BrowserWindowFeatures
// initializes extension controllers. This ordering is load-bearing: a
// post-Browser::Create marker races windows.onCreated and popup dispatch.
// All functions are UI-thread only; SessionIDs are never reused in-process.
void RegisterInternalBrowser(int32_t window_session_id,
                             InternalBrowserRole role,
                             std::string space_id = {},
                             std::string peek_anchor_tab_id = {},
                             uint64_t peek_generation = 0);
// The one gateway that binds an unbound kPeek host (a spare armed with an
// empty anchor and generation 0) to its Peek. One-way: CHECK-fails on any
// browser that is not a registered, unbound kPeek host, or on an empty
// binding. A second call for the same host is therefore impossible.
void BindPeekHost(int32_t window_session_id,
                  std::string peek_anchor_tab_id,
                  uint64_t peek_generation);
void UnregisterInternalBrowser(int32_t window_session_id);
const InternalBrowserInfo* GetInternalBrowserInfo(int32_t window_session_id);
InternalBrowserRole GetInternalBrowserRole(int32_t window_session_id);
bool IsInternalBrowserWindowId(int32_t window_session_id);
bool IsEphemeralViewportWindowId(int32_t window_session_id);
// Physical Browsers replaced by Tangent's logical extension topology.
bool IsTangentLogicalBrowserWindowId(int32_t window_session_id);

// Convenience overload for call sites that hold the window object rather
// than its id. Null-safe (returns false).
bool IsInternalBrowser(const BrowserWindowInterface* browser);
bool IsEphemeralViewportBrowser(const BrowserWindowInterface* browser);
bool IsTangentLogicalBrowser(const BrowserWindowInterface* browser);

// The one rule for whether a browser's tabs may still be presented: false
// once its deletion is scheduled or its close is committed. A browser that is
// only asking beforeunload (a quit in progress) can still cancel and keeps
// every tab, so it stays presentable. Null-safe (a null browser is closed).
bool IsCloseCommitted(const BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
