// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_headless_registry.h"

#include <set>

#include "base/no_destructor.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/sessions/core/session_id.h"

namespace tangent {

namespace {

std::set<int32_t>& HeadlessHomeWindowIds() {
  static base::NoDestructor<std::set<int32_t>> ids;
  return *ids;
}

}  // namespace

void RegisterHeadlessHomeWindow(int32_t window_session_id) {
  HeadlessHomeWindowIds().insert(window_session_id);
}

void UnregisterHeadlessHomeWindow(int32_t window_session_id) {
  HeadlessHomeWindowIds().erase(window_session_id);
}

bool IsHeadlessHomeWindowId(int32_t window_session_id) {
  return HeadlessHomeWindowIds().count(window_session_id) > 0;
}

bool IsHeadlessHomeBrowser(const BrowserWindowInterface* browser) {
  return browser && IsHeadlessHomeWindowId(browser->GetSessionID().id());
}

}  // namespace tangent
