// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tab_sleep.h"

#include <algorithm>
#include <string>

#include "base/command_line.h"
#include "base/strings/string_number_conversions.h"
#include "base/values.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/performance_manager/public/user_tuning/prefs.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/sessions/core/session_id.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/tab_in_use.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_switches.h"
#include "ui/base/mojom/window_open_disposition.mojom.h"

namespace tangent {

void SetSleepDefaults(PrefRegistrySimple& registry) {
  namespace prefs = performance_manager::user_tuning::prefs;
  registry.SetDefaultPrefValue(
      prefs::kMemorySaverModeState,
      base::Value(static_cast<int>(prefs::MemorySaverModeState::kEnabled)));
  // Two hours. Medium is four, conservative six.
  registry.SetDefaultPrefValue(
      prefs::kMemorySaverModeAggressiveness,
      base::Value(static_cast<int>(
          prefs::MemorySaverModeAggressiveness::kAggressive)));
}

base::TimeDelta TimeBeforeSleep(base::TimeDelta chosen) {
  const std::string text =
      base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(
          switches::kTangentSleepAfter);
  int seconds = 0;
  return base::StringToInt(text, &seconds) && seconds > 0
             ? std::min(chosen, base::Seconds(seconds))
             : chosen;
}

bool StaysAwake(content::WebContents* contents) {
  if (!contents) {
    return false;
  }
  tabs::TabInterface* const tab =
      tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* const host =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  if (!host) {
    return false;
  }
  switch (GetInternalBrowserRole(host->GetSessionID().id())) {
    // Favorites are what stock's pinned tabs are, which stock keeps awake too:
    // the few apps a person wants there at once and to hear from.
    case InternalBrowserRole::kFavoritesHost:
    case InternalBrowserRole::kPeek:
      return true;
    case InternalBrowserRole::kNone:
    case InternalBrowserRole::kSpace:
    case InternalBrowserRole::kEphemeralViewport:
      break;
  }
  // A page's pop-up answers the page that opened it, and a new page couldn't.
  if (contents->GetOriginalWindowOpenDisposition() ==
      ui::mojom::WindowOpenDisposition::kNewPopup) {
    return true;
  }
  return IsTabInUse(contents) ||
         DownloadingPages(
             Profile::FromBrowserContext(contents->GetBrowserContext()))
             .contains(contents);
}

}  // namespace tangent
