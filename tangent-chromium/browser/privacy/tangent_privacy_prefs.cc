// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tangent_privacy_prefs.h"

#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "tangent/browser/safe_browsing/tangent_sb_config.h"
#include "tangent/common/tangent_fingerprint_runtime.h"
#include "tangent/common/tangent_privacy_prefs.h"

namespace tangent::privacy {

void RegisterPrivacyProfilePrefs(user_prefs::PrefRegistrySyncable* registry) {
  registry->RegisterBooleanPref(
      kFingerprintingProtectionPref, true,
      user_prefs::PrefRegistrySyncable::SYNCABLE_PREF);
  registry->RegisterBooleanPref(
      kStripTrackingParamsPref, true,
      user_prefs::PrefRegistrySyncable::SYNCABLE_PREF);
  registry->RegisterBooleanPref(
      kWebKitContentBlockingPref, true,
      user_prefs::PrefRegistrySyncable::SYNCABLE_PREF);
}

void RegisterPrivacyLocalStatePrefs(PrefRegistrySimple* registry) {
  registry->RegisterStringPref(kSafeBrowsingProxyUrlPref, std::string());
  registry->RegisterStringPref(kComponentUpdaterProxyUrlPref, std::string());
  registry->RegisterStringPref(kExtensionUpdateProxyUrlPref, std::string());
}

void ApplyLocalStateProxyPrefs(const PrefService* local_state) {
  if (!local_state) {
    return;
  }
  if (local_state->FindPreference(kSafeBrowsingProxyUrlPref)) {
    tangent::safe_browsing::SetPrefProxyUrl(
        local_state->GetString(kSafeBrowsingProxyUrlPref));
  }
  if (local_state->FindPreference(kExtensionUpdateProxyUrlPref)) {
    SetExtensionUpdateProxyUrl(
        local_state->GetString(kExtensionUpdateProxyUrlPref));
  }
}

}  // namespace tangent::privacy
