// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The defaults behind Tangent's outbound network policy. Each of these is what
// keeps a background request from leaving the machine, and each is one flag or
// one build argument away from silently coming back.

#include <string>

#include "base/feature_list.h"
#include "base/values.h"
#include "build/branding_buildflags.h"
#include "chrome/browser/preloading/preloading_prefs.h"
#include "components/autofill/core/common/autofill_debug_features.h"
#include "components/network_time/network_time_tracker.h"
#include "components/prefs/testing_pref_service.h"
#include "components/safe_browsing/core/browser/client_side_detection/client_side_detection_service_base.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_config.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_manager_util.h"
#include "components/safe_browsing/core/browser/password_protection/password_protection_service_base.h"
#include "components/safe_browsing/core/common/features.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "components/sync_preferences/testing_pref_service_syncable.h"
#include "content/public/browser/preloading.h"
#include "google_apis/google_api_keys.h"
#include "tangent/browser/safe_browsing/tangent_sb_config.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent {
namespace {

// Variations seed fetches, UMA, UKM and Domain Reliability are all off because
// this is not a Google-branded build.
TEST(TangentOutboundDefaultsTest, TheBuildIsNotGoogleBranded) {
  EXPECT_FALSE(BUILDFLAG(GOOGLE_CHROME_BRANDING));
}

// Optimization Guide's hint and model fetches are off because no key exists.
TEST(TangentOutboundDefaultsTest, NoGoogleApiKeyIsBuiltIn) {
  EXPECT_FALSE(google_apis::HasAPIKeyConfigured());
}

TEST(TangentOutboundDefaultsTest, GooglesTimeServiceIsNotQueried) {
  EXPECT_EQ(network_time::kNetworkTimeServiceQuerying.GetDefaultState(),
            base::FEATURE_DISABLED_BY_DEFAULT);
}

TEST(TangentOutboundDefaultsTest, FormsAreNotSentToGooglesAutofillServer) {
  EXPECT_EQ(autofill::features::debug::kAutofillServerCommunication
                .GetDefaultState(),
            base::FEATURE_DISABLED_BY_DEFAULT);
}

// A page may have its own site's next document loaded early. Everything that
// asks this setting instead is a guess by the browser, and stays off.
TEST(TangentOutboundDefaultsTest, TheBrowserPredictsNothing) {
  sync_preferences::TestingPrefServiceSyncable prefs;
  prefetch::RegisterPredictionOptionsProfilePrefs(prefs.registry());
  EXPECT_TRUE(prefetch::IsOwnSiteOnly(prefs));
  EXPECT_EQ(prefetch::GetPreloadPagesState(prefs),
            prefetch::PreloadPagesState::kNoPreloading);
  EXPECT_EQ(prefetch::IsSomePreloadingEnabled(prefs),
            content::PreloadingEligibility::kPreloadingDisabled);
}

// It is on exactly where there is a server to ask. Without one a profile, a
// synced setting or a policy can't start it either, and it never falls back to
// Google's own address.
TEST(TangentOutboundDefaultsTest, SafeBrowsingNeedsAServer) {
  TestingPrefServiceSimple prefs;
  ::safe_browsing::RegisterProfilePrefs(prefs.registry());
  EXPECT_EQ(::safe_browsing::IsSafeBrowsingEnabled(prefs),
            safe_browsing::IsConfigured());

  ::safe_browsing::SetSafeBrowsingState(
      &prefs, ::safe_browsing::SafeBrowsingState::STANDARD_PROTECTION);
  prefs.SetManagedPref(prefs::kSafeBrowsingEnabled, base::Value(true));
  EXPECT_EQ(::safe_browsing::IsSafeBrowsingEnabled(prefs),
            safe_browsing::IsConfigured());
  EXPECT_EQ(::safe_browsing::GetSafeBrowsingState(prefs),
            safe_browsing::IsConfigured()
                ? ::safe_browsing::SafeBrowsingState::STANDARD_PROTECTION
                : ::safe_browsing::SafeBrowsingState::NO_SAFE_BROWSING);
}

TEST(TangentOutboundDefaultsTest, SafeBrowsingSpeaksV5) {
  // v4 is deprecated, and Tangent's server doesn't know it.
  EXPECT_EQ(::safe_browsing::kLocalListsUseSBv5.GetDefaultState(),
            base::FEATURE_ENABLED_BY_DEFAULT);
}

// Reports, telemetry, live lookups and deep scans all depend on these two. A
// profile, a synced setting or a policy must not bring them back.
TEST(TangentOutboundDefaultsTest, NoSettingTurnsReportsToGoogleOn) {
  TestingPrefServiceSimple prefs;
  ::safe_browsing::RegisterProfilePrefs(prefs.registry());
  prefs.SetBoolean(prefs::kSafeBrowsingEnabled, true);
  prefs.SetBoolean(prefs::kSafeBrowsingEnhanced, true);
  prefs.SetBoolean(prefs::kSafeBrowsingScoutReportingEnabled, true);
  prefs.SetBoolean(prefs::kSafeBrowsingExtendedReportingOptInAllowed, true);

  EXPECT_FALSE(::safe_browsing::IsEnhancedProtectionEnabled(prefs));
  EXPECT_FALSE(::safe_browsing::IsExtendedReportingEnabled(prefs));
  EXPECT_FALSE(::safe_browsing::IsExtendedReportingOptInAllowed(prefs));
  EXPECT_NE(::safe_browsing::GetSafeBrowsingState(prefs),
            ::safe_browsing::SafeBrowsingState::ENHANCED_PROTECTION);
}

TEST(TangentOutboundDefaultsTest, SafeBrowsingSendersCarryNoKey) {
  ASSERT_EQ(safe_browsing::ApiKeyForRequest(), "");

  EXPECT_FALSE(::safe_browsing::ClientSideDetectionServiceBase::
                   GetClientReportUrl("https://report.test/phishing")
                       .has_query());
  EXPECT_FALSE(::safe_browsing::PasswordProtectionServiceBase::
                   GetPasswordProtectionRequestUrl()
                       .has_query());
  const std::string report_url = ::safe_browsing::GetReportUrl(
      ::safe_browsing::GetSBProtocolConfig("chromium", false), "report");
  EXPECT_EQ(report_url.find("key="), std::string::npos);
}

}  // namespace
}  // namespace tangent
