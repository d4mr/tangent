// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/import/tangent_onboarding_service.h"

#include "base/command_line.h"
#include "chrome/common/chrome_switches.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "tangent/browser/import/import_record.h"

namespace tangent {

void RegisterOnboardingLocalStatePrefs(PrefRegistrySimple* registry) {
  if (!registry) {
    return;
  }
  registry->RegisterBooleanPref(kOnboardingCompletedPref, false);
  registry->RegisterBooleanPref(kOnboardingSkippedPref, false);
  RegisterImportRecordPrefs(registry);
}

bool IsOnboardingCompleted(const PrefService* local_state) {
  if (!local_state) {
    return true;
  }
  return local_state->GetBoolean(kOnboardingCompletedPref);
}

bool ShouldPresentOnboarding(const PrefService* local_state,
                             const base::CommandLine& command_line) {
  if (!local_state) {
    return false;
  }
  if (command_line.HasSwitch(switches::kNoFirstRun) ||
      command_line.HasSwitch(kSkipOnboardingSwitch) ||
      command_line.HasSwitch(switches::kNoStartupWindow) ||
      command_line.HasSwitch(switches::kIncognito) ||
      command_line.HasSwitch(switches::kGuest) ||
      command_line.HasSwitch(switches::kApp) ||
      command_line.HasSwitch(switches::kAppId) ||
      command_line.HasSwitch("headless")) {
    return false;
  }
  return !IsOnboardingCompleted(local_state);
}

void MarkOnboardingCompleted(PrefService* local_state, bool skipped) {
  if (!local_state) {
    return;
  }
  local_state->SetBoolean(kOnboardingCompletedPref, true);
  local_state->SetBoolean(kOnboardingSkippedPref, skipped);
}

}  // namespace tangent
