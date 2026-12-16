// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_COMMON_TANGENT_PRIVACY_PREFS_H_
#define TANGENT_COMMON_TANGENT_PRIVACY_PREFS_H_

namespace tangent::privacy {

// Profile preferences (per-profile, user-toggleable in tangent://settings).
inline constexpr char kFingerprintingProtectionPref[] =
    "tangent.privacy.fingerprinting_protection";
inline constexpr char kStripTrackingParamsPref[] =
    "tangent.privacy.strip_tracking_params";
inline constexpr char kWebKitContentBlockingPref[] =
    "tangent.privacy.webkit_content_blocking";

// Local State preferences (browser-wide optional user-configured HTTPS proxies;
// Tangent does not host proxy infrastructure). Empty string means default/off.
inline constexpr char kSafeBrowsingProxyUrlPref[] =
    "tangent.privacy.safe_browsing_proxy_url";
inline constexpr char kComponentUpdaterProxyUrlPref[] =
    "tangent.privacy.component_updater_proxy_url";
inline constexpr char kExtensionUpdateProxyUrlPref[] =
    "tangent.privacy.extension_update_proxy_url";

}  // namespace tangent::privacy

#endif  // TANGENT_COMMON_TANGENT_PRIVACY_PREFS_H_
