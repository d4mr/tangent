// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_IMPORT_TANGENT_ONBOARDING_SERVICE_H_
#define TANGENT_BROWSER_IMPORT_TANGENT_ONBOARDING_SERVICE_H_

class PrefRegistrySimple;
class PrefService;

namespace base {
class CommandLine;
}

namespace tangent {

// Local State boolean pref recording whether first-run onboarding has been
// completed or explicitly skipped.
inline constexpr char kOnboardingCompletedPref[] =
    "tangent.onboarding.completed";
inline constexpr char kOnboardingSkippedPref[] =
    "tangent.onboarding.skipped";

// Command-line switch to suppress onboarding in automated tests or dev runs.
inline constexpr char kSkipOnboardingSwitch[] = "skip-onboarding";

// Registers Tangent onboarding preferences on Local State.
void RegisterOnboardingLocalStatePrefs(PrefRegistrySimple* registry);

// Single authority check: has onboarding already completed on this install?
bool IsOnboardingCompleted(const PrefService* local_state);

// Returns true when the initial visible viewport should present Tangent's
// first-run onboarding flow instead of jumping straight into Landing.
bool ShouldPresentOnboarding(const PrefService* local_state,
                             const base::CommandLine& command_line);

// Sole mutation gateway for completing or skipping onboarding.
void MarkOnboardingCompleted(PrefService* local_state, bool skipped);

}  // namespace tangent

#endif  // TANGENT_BROWSER_IMPORT_TANGENT_ONBOARDING_SERVICE_H_
