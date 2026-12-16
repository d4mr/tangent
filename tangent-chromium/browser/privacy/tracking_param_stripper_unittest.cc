// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tracking_param_stripper.h"

#include <optional>

#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent::privacy {
namespace {

TEST(TrackingParamStripperTest, StripsKnownTrackingParamsAndPreservesFunctional) {
  const GURL input(
      "https://example.com/article?id=42&utm_source=newsletter&fbclid=abc123&"
      "page=2&gclid=xyz#section");
  const std::optional<GURL> cleaned = StripTrackingQueryParams(input);
  ASSERT_TRUE(cleaned.has_value());
  EXPECT_EQ(cleaned->spec(), "https://example.com/article?id=42&page=2#section");
}

TEST(TrackingParamStripperTest, RemovesEntireQueryWhenOnlyTrackingParamsPresent) {
  const GURL input("https://example.com/post?UTM_MEDIUM=social&igsh=999");
  const std::optional<GURL> cleaned = StripTrackingQueryParams(input);
  ASSERT_TRUE(cleaned.has_value());
  EXPECT_EQ(cleaned->spec(), "https://example.com/post");
}

TEST(TrackingParamStripperTest, LeavesOAuthAndCleanUrlsUntouched) {
  const GURL oauth(
      "https://auth.example.com/callback?code=abc&state=def&redirect_uri=foo");
  EXPECT_FALSE(StripTrackingQueryParams(oauth).has_value());

  const GURL clean("https://example.com/docs");
  EXPECT_FALSE(StripTrackingQueryParams(clean).has_value());

  const GURL chrome_url("chrome://settings/?utm_source=test");
  EXPECT_FALSE(StripTrackingQueryParams(chrome_url).has_value());
}

}  // namespace
}  // namespace tangent::privacy
