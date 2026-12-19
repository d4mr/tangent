// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "components/os_crypt/common/keychain_password_mac.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

// No Keychain access. Both channels ship the same binary.
TEST(TangentKeychainIdentityTest, SafeStorageFollowsTheOuterBundle) {
  EXPECT_EQ(KeychainPassword::AccountForBundleId("place.tangent.browser"),
            "Tangent");
  EXPECT_EQ(KeychainPassword::AccountForBundleId("place.tangent.browser.dev"),
            "Tangent Dev");
  EXPECT_EQ(KeychainPassword::AccountForBundleId("place.tangent.browser.nightly"),
            "Tangent Nightly");
  EXPECT_EQ(KeychainPassword::AccountForBundleId(""), "Tangent Test");
  EXPECT_EQ(KeychainPassword::GetServiceName(),
            KeychainPassword::GetAccountName() + " Safe Storage");
}

}  // namespace
}  // namespace tangent
