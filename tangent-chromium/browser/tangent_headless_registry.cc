// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_headless_registry.h"

#include <map>
#include <utility>

#include "base/check.h"
#include "base/no_destructor.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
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
                             std::string viewport_id,
                             std::string space_id) {
  if (role == InternalBrowserRole::kNone) {
    return;
  }
  CHECK_EQ(role == InternalBrowserRole::kSpace, !space_id.empty());
  InternalBrowsers().insert_or_assign(
      window_session_id,
      InternalBrowserInfo{role, std::move(viewport_id), std::move(space_id)});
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

void RegisterHeadlessHomeWindow(int32_t window_session_id) {
  RegisterInternalBrowser(window_session_id, InternalBrowserRole::kParking,
                          std::string(), std::string());
}

void UnregisterHeadlessHomeWindow(int32_t window_session_id) {
  UnregisterInternalBrowser(window_session_id);
}

bool IsHeadlessHomeWindowId(int32_t window_session_id) {
  return GetInternalBrowserRole(window_session_id) ==
         InternalBrowserRole::kParking;
}

bool IsHeadlessHomeBrowser(const BrowserWindowInterface* browser) {
  return browser && IsHeadlessHomeWindowId(browser->GetSessionID().id());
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

}  // namespace tangent
