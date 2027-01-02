// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/page_prefetch.h"

#include <optional>

#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::privacy {
namespace {

bool Allowed(const char* page, const char* url, bool strips = true) {
  return IsOwnSitePrefetch(url::Origin::Create(GURL(page)), GURL(url), strips);
}

TEST(TangentPagePrefetchRuleTest, OnlyThePagesOwnSite) {
  EXPECT_TRUE(Allowed("https://example.com/", "https://example.com/next"));
  EXPECT_TRUE(Allowed("https://www.example.com/", "https://shop.example.com/"));

  EXPECT_FALSE(Allowed("https://example.com/", "https://example.org/"));
  EXPECT_FALSE(Allowed("https://a.github.io/", "https://b.github.io/"));
  EXPECT_FALSE(Allowed("https://example.com/", "http://example.com/"));
}

TEST(TangentPagePrefetchRuleTest, NothingTheBrowserPredicts) {
  EXPECT_FALSE(IsOwnSitePrefetch(std::nullopt, GURL("https://example.com/"),
                                 /*strips_tracking_params=*/true));
  // A sandboxed page has no site.
  EXPECT_FALSE(IsOwnSitePrefetch(url::Origin(), GURL("https://example.com/"),
                                 /*strips_tracking_params=*/true));
}

TEST(TangentPagePrefetchRuleTest, NoAddressThatStillHasToBeCleaned) {
  const char kTracked[] = "https://example.com/next?id=1&fbclid=abc";
  EXPECT_FALSE(Allowed("https://example.com/", kTracked));
  EXPECT_TRUE(Allowed("https://example.com/", kTracked, /*strips=*/false));
  EXPECT_TRUE(Allowed("https://example.com/", "https://example.com/next?id=1"));
}

}  // namespace
}  // namespace tangent::privacy
