// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_headless_registry.h"

#include <map>
#include <utility>

#include "base/check.h"
#include "base/no_destructor.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/unload_controller.h"
#include "components/sessions/core/session_id.h"

namespace tangent {

namespace {

std::map<int32_t, InternalBrowserInfo>& InternalBrowsers() {
  static base::NoDestructor<std::map<int32_t, InternalBrowserInfo>> browsers;
  return *browsers;
}

}  // namespace

void RegisterInternalBrowser(int32_t window_session_id,
                             InternalBrowserRole role,
                             std::string space_id,
                             std::string peek_anchor_tab_id,
                             uint64_t peek_generation) {
  if (role == InternalBrowserRole::kNone) {
    return;
  }
  CHECK_EQ(role == InternalBrowserRole::kSpace, !space_id.empty());
  // A Peek binding is complete or absent, never half; only kPeek carries
  // one (absent = an unbound spare, bound later through BindPeekHost).
  CHECK_EQ(peek_anchor_tab_id.empty(), peek_generation == 0);
  CHECK(role == InternalBrowserRole::kPeek || peek_anchor_tab_id.empty());
  InternalBrowsers().insert_or_assign(
      window_session_id,
      InternalBrowserInfo{role, std::move(space_id),
                          std::move(peek_anchor_tab_id), peek_generation});
}

void BindPeekHost(int32_t window_session_id,
                  std::string peek_anchor_tab_id,
                  uint64_t peek_generation) {
  CHECK(!peek_anchor_tab_id.empty());
  CHECK_NE(peek_generation, 0u);
  auto it = InternalBrowsers().find(window_session_id);
  CHECK(it != InternalBrowsers().end());
  CHECK_EQ(it->second.role, InternalBrowserRole::kPeek);
  CHECK(!it->second.peek_bound());
  it->second.peek_anchor_tab_id = std::move(peek_anchor_tab_id);
  it->second.peek_generation = peek_generation;
}

void UnregisterInternalBrowser(int32_t window_session_id) {
  InternalBrowsers().erase(window_session_id);
}

const InternalBrowserInfo* GetInternalBrowserInfo(int32_t window_session_id) {
  auto it = InternalBrowsers().find(window_session_id);
  return it == InternalBrowsers().end() ? nullptr : &it->second;
}

InternalBrowserRole GetInternalBrowserRole(int32_t window_session_id) {
  const InternalBrowserInfo* info = GetInternalBrowserInfo(window_session_id);
  return info ? info->role : InternalBrowserRole::kNone;
}

bool IsInternalBrowserWindowId(int32_t window_session_id) {
  const InternalBrowserRole role = GetInternalBrowserRole(window_session_id);
  return role != InternalBrowserRole::kNone &&
         role != InternalBrowserRole::kEphemeralViewport;
}

bool IsEphemeralViewportWindowId(int32_t window_session_id) {
  return GetInternalBrowserRole(window_session_id) ==
         InternalBrowserRole::kEphemeralViewport;
}

bool IsTangentLogicalBrowserWindowId(int32_t window_session_id) {
  return GetInternalBrowserRole(window_session_id) !=
         InternalBrowserRole::kNone;
}

bool IsInternalBrowser(const BrowserWindowInterface* browser) {
  return browser && IsInternalBrowserWindowId(browser->GetSessionID().id());
}

bool IsEphemeralViewportBrowser(const BrowserWindowInterface* browser) {
  return browser &&
         IsEphemeralViewportWindowId(browser->GetSessionID().id());
}

bool IsTangentLogicalBrowser(const BrowserWindowInterface* browser) {
  return browser &&
         IsTangentLogicalBrowserWindowId(browser->GetSessionID().id());
}

bool IsCloseCommitted(const BrowserWindowInterface* browser) {
  if (!browser || browser->IsDeleteScheduled()) {
    return true;
  }
  const UnloadController* unload = UnloadController::From(browser);
  return unload && unload->is_close_committed();
}

}  // namespace tangent
