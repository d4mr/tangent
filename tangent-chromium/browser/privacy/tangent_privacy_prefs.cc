// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tangent_privacy_prefs.h"

#include "chrome/browser/net/secure_dns_config.h"
#include "chrome/common/pref_names.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "net/dns/public/dns_over_https_config.h"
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

void ApplyLocalStateProxyPrefs(PrefService* local_state) {
  if (!local_state) {
    return;
  }
  RepairSecureDns(*local_state);
  if (local_state->FindPreference(kExtensionUpdateProxyUrlPref)) {
    SetExtensionUpdateProxyUrl(
        local_state->GetString(kExtensionUpdateProxyUrlPref));
  }
}

// Chromium acts on each write by itself, so the servers are there before the
// mode that needs them, and go after it.
bool UseSecureDnsServers(PrefService& local_state, std::string_view servers) {
  const auto config = net::DnsOverHttpsConfig::FromString(servers);
  if (!config || config->servers().empty()) {
    return false;
  }
  local_state.SetString(prefs::kDnsOverHttpsTemplates, config->ToString());
  local_state.SetString(prefs::kDnsOverHttpsMode,
                        SecureDnsConfig::kModeSecure);
  return true;
}

void UseSecureDnsWithoutServers(PrefService& local_state, bool automatic) {
  local_state.SetString(prefs::kDnsOverHttpsMode,
                        automatic ? SecureDnsConfig::kModeAutomatic
                                  : SecureDnsConfig::kModeOff);
  local_state.ClearPref(prefs::kDnsOverHttpsTemplates);
}

void RepairSecureDns(PrefService& local_state) {
  // A policy decides both and isn't repaired.
  if (!local_state.FindPreference(prefs::kDnsOverHttpsMode) ||
      local_state.IsManagedPreference(prefs::kDnsOverHttpsMode) ||
      local_state.IsManagedPreference(prefs::kDnsOverHttpsTemplates)) {
    return;
  }
  if (local_state.GetString(prefs::kDnsOverHttpsMode) !=
      SecureDnsConfig::kModeSecure) {
    local_state.ClearPref(prefs::kDnsOverHttpsTemplates);
  } else if (net::DnsOverHttpsConfig::FromStringLax(
                 local_state.GetString(prefs::kDnsOverHttpsTemplates))
                 .servers()
                 .empty()) {
    UseSecureDnsWithoutServers(local_state, /*automatic=*/true);
  }
}

}  // namespace tangent::privacy
