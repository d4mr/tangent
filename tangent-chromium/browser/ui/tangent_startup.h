// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_STARTUP_H_
#define TANGENT_BROWSER_UI_TANGENT_STARTUP_H_

#include <vector>

class Profile;

namespace tangent {

// Tangent window policy (docs/tab-model.md: internal hosts are never visible
// startup windows): startup opens EXACTLY ONE visible window — the primary
// profile's. Chromium's StartupBrowserCreator restores a visible window PER
// entry in `last_opened_profiles` (Local State `profile.last_active_profiles`),
// so a leftover entry (such as a space-backing foreign profile counted "active"
// at exit) would open extra visible windows on every launch.
//
// Returns the subset of `last_opened_profiles` allowed to restore a visible
// window: `primary_profile` alone (Chromium's own primary selection —
// --profile-directory / the last-used profile — is kept, the OTHER profiles
// are dropped). When the primary is absent from the list the result is
// empty, which routes LaunchBrowserForLastProfiles into its plain
// single-window launch of the primary — never the profile picker, never a
// foreign profile's window. Foreign profiles lose nothing: their sessions
// stay in their session stores and materialize into hidden space hosts on
// demand (the workspace service's ProfileLoader + PrepareSpace).
std::vector<Profile*> FilterStartupProfilesToPrimary(
    Profile* primary_profile,
    const std::vector<Profile*>& last_opened_profiles);

// Tangent categorically has no New Tab Page (kTangentNewTabPageDisabled):
// a window with no tabs shows its space's empty-state Landing instead
// (ShouldKeepEmptyWindowOpen keeps it open; UpdateSpaceEmptyState renders
// it). Chromium, however, injects a chrome://newtab startup tab whenever a
// launch produces no tabs — the NTP-append and post-crash branch in
// DetermineStartupTabs, the restore-failed fallback in
// RestoreOrCreateBrowser, the last-resort empty AddTabAt in
// OpenTabsInBrowser, SessionRestore's always-create-tabbed-browser fallback
// (the DEFAULT no-session macOS path: kSetDefaultToContinueSession makes
// the default startup type LAST), and OpenEmptyWindow (Cmd+N) — which
// painted the full Google NTP inside Tangent chrome on every fresh-profile
// launch.
//
// This predicate is the ONE chokepoint every anchored wiring edit calls:
// true = suppress the NTP tab and launch the window with zero tabs.
// Incognito/guest profiles return false — their NTP WebUI exists and is the
// correct surface there.
bool ShouldStartWithZeroTabs(Profile* profile);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_TANGENT_STARTUP_H_
