// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_
#define TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_

class PrefRegistrySimple;
class PrefService;

namespace user_prefs {
class PrefRegistrySyncable;
}

namespace tangent::privacy {

void RegisterPrivacyProfilePrefs(user_prefs::PrefRegistrySyncable* registry);
void RegisterPrivacyLocalStatePrefs(PrefRegistrySimple* registry);

// Syncs user-configured proxy URLs from Local State into runtime holders
// (Safe Browsing proxy, Extension Update proxy). Safe to call repeatedly.
void ApplyLocalStateProxyPrefs(const PrefService* local_state);

}  // namespace tangent::privacy

#endif  // TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_
