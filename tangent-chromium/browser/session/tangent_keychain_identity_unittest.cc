// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "components/os_crypt/common/keychain_password_mac.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

// Tangent's encryption key is its own login-keychain item, so it never prompts
// for, or shares a key with, a Chromium on the same machine. These getters read
// constants: nothing here opens the keychain.
TEST(TangentKeychainIdentityTest, SafeStorageItemIsTangents) {
  EXPECT_EQ(KeychainPassword::GetServiceName(), "Tangent Safe Storage");
  EXPECT_EQ(KeychainPassword::GetAccountName(), "Tangent");
}

}  // namespace
}  // namespace tangent
