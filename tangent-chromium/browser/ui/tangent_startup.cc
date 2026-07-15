// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/tangent_startup.h"

#include <algorithm>

#include "base/logging.h"
#include "chrome/browser/profiles/profile.h"
#include "tangent/browser/tangent_features.h"

namespace tangent {

std::vector<Profile*> FilterStartupProfilesToPrimary(
    Profile* primary_profile,
    const std::vector<Profile*>& last_opened_profiles) {
  std::vector<Profile*> filtered;
  if (primary_profile &&
      std::find(last_opened_profiles.begin(), last_opened_profiles.end(),
                primary_profile) != last_opened_profiles.end()) {
    filtered.push_back(primary_profile);
  }
  if (filtered.size() != last_opened_profiles.size()) {
    VLOG(1) << "Tangent: dropped "
            << (last_opened_profiles.size() - filtered.size())
            << " non-primary profile(s) from the startup restore set "
               "(one-visible-window policy)";
  }
  return filtered;
}

bool ShouldStartWithZeroTabs(Profile* profile) {
  // Regular profiles only: incognito/guest windows have a real NTP WebUI
  // (NewTabUIConfig serves exactly those types) and keep it. See the header
  // for the four call sites this gates.
  return kTangentNewTabPageDisabled && profile &&
         !profile->IsOffTheRecord() && !profile->IsGuestSession();
}

}  // namespace tangent
