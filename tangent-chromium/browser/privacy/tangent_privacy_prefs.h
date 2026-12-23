// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_
#define TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_

#include <string_view>

class PrefRegistrySimple;
class PrefService;

namespace user_prefs {
class PrefRegistrySyncable;
}

namespace tangent::privacy {

void RegisterPrivacyProfilePrefs(user_prefs::PrefRegistrySyncable* registry);
void RegisterPrivacyLocalStatePrefs(PrefRegistrySimple* registry);

// Syncs user-configured proxy URLs from Local State into runtime holders
// (Extension Update proxy), and repairs Secure DNS. Safe to call repeatedly.
void ApplyLocalStateProxyPrefs(PrefService* local_state);

// Secure DNS is two Local State preferences, a mode and the servers. Chromium
// uses them as they are: in the mode "secure" without a server no address
// resolves and no website opens. Tangent writes them only here, so that a
// server is stored exactly while the mode is "secure".
//
// Stores `servers` and turns them on. False, with nothing changed, unless
// every one is a valid DNS-over-HTTPS server.
bool UseSecureDnsServers(PrefService& local_state, std::string_view servers);
// Automatic, or off, and forgets the servers.
void UseSecureDnsWithoutServers(PrefService& local_state, bool automatic);
// What an older Tangent stored: "secure" without a usable server becomes
// Automatic, and servers left behind by another mode are forgotten.
void RepairSecureDns(PrefService& local_state);

}  // namespace tangent::privacy

#endif  // TANGENT_BROWSER_PRIVACY_TANGENT_PRIVACY_PREFS_H_
