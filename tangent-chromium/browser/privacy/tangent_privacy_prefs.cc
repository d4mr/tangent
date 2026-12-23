// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tangent_privacy_prefs.h"

#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "tangent/common/tangent_fingerprint_runtime.h"
#include "tangent/common/tangent_privacy_prefs.h"

namespace tangent::privacy {

void RegisterPrivacyProfilePrefs(user_prefs::PrefRegistrySyncable* registry) {
  // Without SYNCABLE_PREF: that is for the names in Chromium's own list, and
  // with an Incognito window open Chromium ends the browser when any other
  // one changes. PreferenceRecorder syncs these.
  registry->RegisterBooleanPref(kFingerprintingProtectionPref, true);
  registry->RegisterBooleanPref(kStripTrackingParamsPref, true);
  registry->RegisterBooleanPref(kWebKitContentBlockingPref, true);
}

void RegisterPrivacyLocalStatePrefs(PrefRegistrySimple* registry) {
  registry->RegisterStringPref(kComponentUpdaterProxyUrlPref, std::string());
  registry->RegisterStringPref(kExtensionUpdateProxyUrlPref, std::string());
}

void ApplyLocalStateProxyPrefs(const PrefService* local_state) {
  if (!local_state) {
    return;
  }
  if (local_state->FindPreference(kExtensionUpdateProxyUrlPref)) {
    SetExtensionUpdateProxyUrl(
        local_state->GetString(kExtensionUpdateProxyUrlPref));
  }
}

}  // namespace tangent::privacy
