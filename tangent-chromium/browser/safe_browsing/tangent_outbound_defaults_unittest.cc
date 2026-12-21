// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The defaults behind Tangent's outbound network policy. Each of these is what
// keeps a background request from leaving the machine, and each is one flag or
// one build argument away from silently coming back.

#include <string>

#include "base/feature_list.h"
#include "build/branding_buildflags.h"
#include "components/autofill/core/common/autofill_debug_features.h"
#include "components/network_time/network_time_tracker.h"
#include "components/prefs/testing_pref_service.h"
#include "components/safe_browsing/core/browser/client_side_detection/client_side_detection_service_base.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_config.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_manager_util.h"
#include "components/safe_browsing/core/browser/password_protection/password_protection_service_base.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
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

TEST(TangentOutboundDefaultsTest, SafeBrowsingIsOffWithoutAProxy) {
  ASSERT_FALSE(safe_browsing::IsConfigured());
  TestingPrefServiceSimple prefs;
  ::safe_browsing::RegisterProfilePrefs(prefs.registry());

  EXPECT_FALSE(::safe_browsing::IsSafeBrowsingEnabled(prefs));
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
