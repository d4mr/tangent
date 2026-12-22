// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/sidebar_width.h"

#include "chrome/browser/browser_process.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"

namespace tangent {

namespace {
constexpr char kSidebarWidth[] = "tangent.sidebar.width";
}  // namespace

void RegisterSidebarWidthPref(PrefRegistrySimple& registry) {
  registry.RegisterDoublePref(kSidebarWidth, 0);
}

void RememberSidebarWidth(double width) {
  g_browser_process->local_state()->SetDouble(kSidebarWidth, width);
}

std::optional<double> RememberedSidebarWidth() {
  const double width =
      g_browser_process->local_state()->GetDouble(kSidebarWidth);
  return width > 0 ? std::make_optional(width) : std::nullopt;
}

}  // namespace tangent
