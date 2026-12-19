// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAFE_STORAGE_SAFE_STORAGE_GUARD_H_
#define TANGENT_BROWSER_SAFE_STORAGE_SAFE_STORAGE_GUARD_H_

#include <Security/Security.h>

#include "base/files/file_path.h"
#include "base/functional/callback.h"

namespace os_crypt_async {
class KeychainKeyProvider;
}

namespace tangent::safe_storage {

// Only an interaction-required result pauses the first-run provider. The
// presenting window may arrive before or after that result.
void ConfigureForOnboarding(os_crypt_async::KeychainKeyProvider& provider);
void WhenInteractionRequired(base::OnceClosure show);
void ContinueAfterExplanation();

enum class KeyProblem {
  kMissing,
  kLocked,
  kEntitlement,
  kDamaged,
  kOther,
};

// Classifies a macOS Security.framework OSStatus into a user-facing category.
KeyProblem ClassifyKeyProblem(OSStatus status);

// Returns true only when `user_data_dir` can be proven to contain neither
// Local State nor any profile directory holding encrypted/tracked state
// (Preferences, Secure Preferences, Cookies, Login Data, Web Data).
// Fails closed (returns false) on empty paths or filesystem stat errors.
bool IsFreshUserDataDir(const base::FilePath& user_data_dir);

// Installs Tangent's Safe Storage key-creation gate and fail-closed Keychain
// error handler before Local State or OSCryptAsync initializes.
//
// Must be called once during early macOS browser startup (after
// chrome::DIR_USER_DATA is registered in PathService, before Local State is
// written). Under --use-mock-keychain, the modal NSAlert handler is omitted so
// headless/automated tests are never blocked.
void InstallSafeStorageGuard();

// Test hooks for exercising the creation gate without launching a full browser.
void ResetSafeStorageGuardForTesting(bool fresh_user_data_dir);
bool IsKeyCreationAllowedForTesting();
void GrantOneTimeStartOverForTesting();

}  // namespace tangent::safe_storage

#endif  // TANGENT_BROWSER_SAFE_STORAGE_SAFE_STORAGE_GUARD_H_
