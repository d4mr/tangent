// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_storage/safe_storage_guard.h"

#include <Security/Security.h>
#include <unistd.h>

#include <deque>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/to_vector.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/run_loop.h"
#include "base/strings/string_view_util.h"
#include "base/test/bind.h"
#include "base/test/task_environment.h"
#include "base/test/test_future.h"
#include "chrome/common/chrome_constants.h"
#include "components/os_crypt/async/browser/keychain_key_provider.h"
#include "components/os_crypt/async/common/encryptor.h"
#include "components/os_crypt/common/keychain_password_mac.h"
#include "crypto/apple/fake_keychain_v2.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::safe_storage {

namespace {

class ScriptedKeychain : public crypto::apple::FakeKeychainV2 {
 public:
  ScriptedKeychain() : FakeKeychainV2("test-access-group") {}

  void QueueFind(base::expected<std::string, OSStatus> result) {
    finds_.push_back(std::move(result));
  }
  void QueueAddIfAbsent(OSStatus result) { adds_.push_back(result); }

  base::expected<std::vector<uint8_t>, OSStatus> FindGenericPassword(
      std::string_view service_name,
      std::string_view account_name) override {
    ++find_calls_;
    if (finds_.empty()) {
      return base::unexpected(errSecItemNotFound);
    }
    base::expected<std::string, OSStatus> next = finds_.front();
    if (finds_.size() > 1) {
      finds_.pop_front();
    }
    if (!next.has_value()) {
      return base::unexpected(next.error());
    }
    return base::ToVector(base::as_byte_span(*next));
  }

  OSStatus AddGenericPasswordIfAbsent(
      std::string_view service_name,
      std::string_view account_name,
      base::span<const uint8_t> password) override {
    ++add_if_absent_calls_;
    OSStatus status = adds_.empty() ? noErr : adds_.front();
    if (adds_.size() > 1) {
      adds_.pop_front();
    }
    if (status == noErr) {
      added_password_ = std::string(base::as_string_view(password));
    }
    return status;
  }

  OSStatus AddGenericPassword(std::string_view service_name,
                              std::string_view account_name,
                              base::span<const uint8_t> password) override {
    ++add_or_update_calls_;
    return errSecUnimplemented;
  }

  int find_calls() const { return find_calls_; }
  int add_if_absent_calls() const { return add_if_absent_calls_; }
  int add_or_update_calls() const { return add_or_update_calls_; }
  const std::string& added_password() const { return added_password_; }

 private:
  std::deque<base::expected<std::string, OSStatus>> finds_;
  std::deque<OSStatus> adds_;
  int find_calls_ = 0;
  int add_if_absent_calls_ = 0;
  int add_or_update_calls_ = 0;
  std::string added_password_;
};

class SafeStorageGuardTest : public ::testing::Test {
 protected:
  void TearDown() override {
    KeychainPassword::SetKeyCreationAllowedCallback(base::NullCallback());
    os_crypt_async::SetSafeStorageUnreadableHandler(base::NullCallback());
  }

  base::test::TaskEnvironment task_environment_{
      base::test::TaskEnvironment::MainThreadType::UI,
      base::test::TaskEnvironment::ThreadPoolExecutionMode::ASYNC};
};

TEST_F(SafeStorageGuardTest, ClassifiesKeychainErrors) {
  EXPECT_EQ(ClassifyKeyProblem(errSecItemNotFound), KeyProblem::kMissing);
  EXPECT_EQ(ClassifyKeyProblem(errSecAuthFailed), KeyProblem::kLocked);
  EXPECT_EQ(ClassifyKeyProblem(errSecUserCanceled), KeyProblem::kLocked);
  EXPECT_EQ(ClassifyKeyProblem(errSecInteractionRequired), KeyProblem::kLocked);
  EXPECT_EQ(ClassifyKeyProblem(errSecMissingEntitlement),
            KeyProblem::kEntitlement);
  EXPECT_EQ(ClassifyKeyProblem(errSecDecode), KeyProblem::kDamaged);
  EXPECT_EQ(ClassifyKeyProblem(errSecIO), KeyProblem::kOther);
}

TEST_F(SafeStorageGuardTest, FreshUserDataDirDetection) {
  EXPECT_FALSE(IsFreshUserDataDir(base::FilePath()));

  base::ScopedTempDir temp;
  ASSERT_TRUE(temp.CreateUniqueTempDir());

  // Non-existent path is fresh.
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath().AppendASCII("does-not-exist")));

  // Empty directory and non-profile directories (e.g. Crashpad) are fresh.
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath()));
  ASSERT_TRUE(base::CreateDirectory(temp.GetPath().AppendASCII("Crashpad")));
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath()));

  // A permanent UUID profile directory with encrypted/tracked data is NOT
  // fresh.
  const base::FilePath uuid_profile =
      temp.GetPath().AppendASCII("3f06419b-f880-4046-adf2-8190ccee51e6");
  ASSERT_TRUE(base::CreateDirectory(uuid_profile.AppendASCII("Network")));
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath()));

  ASSERT_TRUE(base::WriteFile(
      uuid_profile.AppendASCII("Network").Append(chrome::kCookieFilename),
      "x"));
  EXPECT_FALSE(IsFreshUserDataDir(temp.GetPath()));
  ASSERT_TRUE(base::DeleteFile(
      uuid_profile.AppendASCII("Network").Append(chrome::kCookieFilename)));
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath()));

  ASSERT_TRUE(base::WriteFile(
      uuid_profile.Append(chrome::kSecurePreferencesFilename), "{}"));
  EXPECT_FALSE(IsFreshUserDataDir(temp.GetPath()));
  ASSERT_TRUE(base::DeleteFile(
      uuid_profile.Append(chrome::kSecurePreferencesFilename)));
  EXPECT_TRUE(IsFreshUserDataDir(temp.GetPath()));

  // Local State alone marks the directory non-fresh.
  ASSERT_TRUE(
      base::WriteFile(temp.GetPath().Append(chrome::kLocalStateFilename), "{}"));
  EXPECT_FALSE(IsFreshUserDataDir(temp.GetPath()));
}

TEST_F(SafeStorageGuardTest, FreshUserDataDirWithProcessSymlinks) {
  base::ScopedTempDir temp;
  ASSERT_TRUE(temp.CreateUniqueTempDir());
  const auto dir = temp.GetPath().AppendASCII("User Data");
  ASSERT_TRUE(base::CreateDirectory(dir.AppendASCII("Crashpad")));
  const auto lock = dir.Append(chrome::kSingletonLockFilename);
  const auto cookie = dir.Append(chrome::kSingletonCookieFilename);
  const auto version = dir.AppendASCII("RunningChromeVersion");
  const auto socket = dir.Append(chrome::kSingletonSocketFilename);
  const auto target = temp.GetPath().AppendASCII("socket");
  ASSERT_TRUE(base::WriteFile(target, "x"));
  ASSERT_EQ(0, symlink("host-123", lock.value().c_str()));
  ASSERT_EQ(0, symlink("456", cookie.value().c_str()));
  ASSERT_EQ(0, symlink("160.0.0.0", version.value().c_str()));
  ASSERT_EQ(0, symlink(target.value().c_str(), socket.value().c_str()));
  ASSERT_TRUE(IsFreshUserDataDir(dir));

  const auto local_state = dir.Append(chrome::kLocalStateFilename);
  ASSERT_TRUE(base::WriteFile(local_state, "{}"));
  EXPECT_FALSE(IsFreshUserDataDir(dir));
  ASSERT_TRUE(base::DeleteFile(local_state));

  const auto profile = dir.AppendASCII("Default");
  const auto network = profile.Append(chrome::kNetworkDataDirname);
  ASSERT_TRUE(base::CreateDirectory(network));
  ASSERT_TRUE(base::WriteFile(network.Append(chrome::kCookieFilename), "x"));
  EXPECT_FALSE(IsFreshUserDataDir(dir));
  ASSERT_TRUE(base::DeletePathRecursively(profile));

  ASSERT_TRUE(base::DeleteFile(target));
  EXPECT_TRUE(IsFreshUserDataDir(dir));
  ASSERT_EQ(0, symlink("unmounted", profile.value().c_str()));
  EXPECT_FALSE(IsFreshUserDataDir(dir));
  ASSERT_EQ(0, unlink(profile.value().c_str()));

  ASSERT_EQ(0, unlink(lock.value().c_str()));
  ASSERT_TRUE(base::CreateDirectory(lock));
  ASSERT_TRUE(base::WriteFile(lock.Append(chrome::kPreferencesFilename), "{}"));
  EXPECT_FALSE(IsFreshUserDataDir(dir));
}

TEST_F(SafeStorageGuardTest, NeverOverwritesExistingKeyAndRefusesOnExistingDir) {
  ScriptedKeychain keychain;
  KeychainPassword kp(keychain);

  // Existing profile directory: refuse to mint a new key when missing.
  ResetSafeStorageGuardForTesting(/*fresh_user_data_dir=*/false);
  keychain.QueueFind(base::unexpected(errSecItemNotFound));
  auto result = kp.GetPasswordWithStatus();
  ASSERT_FALSE(result.has_value());
  EXPECT_EQ(result.error(), errSecItemNotFound);
  EXPECT_EQ(keychain.add_if_absent_calls(), 0);
  EXPECT_EQ(keychain.add_or_update_calls(), 0);

  // One-time start-over token allows exactly one creation, using
  // AddGenericPasswordIfAbsent (never AddGenericPassword/ItemUpdate).
  GrantOneTimeStartOverForTesting();
  keychain.QueueFind(base::unexpected(errSecItemNotFound));
  keychain.QueueAddIfAbsent(noErr);
  result = kp.GetPasswordWithStatus();
  ASSERT_TRUE(result.has_value());
  EXPECT_FALSE(result->empty());
  EXPECT_EQ(*result, keychain.added_password());
  EXPECT_EQ(keychain.add_if_absent_calls(), 1);
  EXPECT_EQ(keychain.add_or_update_calls(), 0);

  // Token was consumed: a second missing lookup refuses again.
  EXPECT_FALSE(IsKeyCreationAllowedForTesting());
}

TEST_F(SafeStorageGuardTest, DuplicateRaceReReadsExistingKeyWithoutOverwrite) {
  ScriptedKeychain keychain;
  KeychainPassword kp(keychain);
  ResetSafeStorageGuardForTesting(/*fresh_user_data_dir=*/true);

  keychain.QueueFind(base::unexpected(errSecItemNotFound));
  keychain.QueueAddIfAbsent(errSecDuplicateItem);
  keychain.QueueFind("existing-peer-secret");

  auto result = kp.GetPasswordWithStatus();
  ASSERT_TRUE(result.has_value());
  EXPECT_EQ(*result, "existing-peer-secret");
  EXPECT_EQ(keychain.add_if_absent_calls(), 1);
  EXPECT_EQ(keychain.add_or_update_calls(), 0);
}

TEST_F(SafeStorageGuardTest, EmptyStoredKeychainItemReportedAsDamaged) {
  ScriptedKeychain keychain;
  KeychainPassword kp(keychain);
  keychain.QueueFind(std::string());

  auto result = kp.GetPasswordWithStatus();
  ASSERT_FALSE(result.has_value());
  EXPECT_EQ(result.error(), errSecDecode);
}

using KeyResult = base::test::TestFuture<
    const std::string&,
    base::expected<os_crypt_async::Encryptor::Key,
                   os_crypt_async::KeyProvider::KeyError>>;

TEST_F(SafeStorageGuardTest, FirstRunCreatesOrReadsWithoutExplanation) {
  for (bool fresh : {true, false}) {
    ScriptedKeychain keychain;
    ResetSafeStorageGuardForTesting(fresh);
    if (!fresh) {
      keychain.QueueFind(std::string("test-only"));
    }
    auto provider = os_crypt_async::KeychainKeyProvider::CreateForTesting(&keychain);
    ConfigureForOnboarding(*provider);
    base::test::TestFuture<void> shown;
    WhenInteractionRequired(shown.GetCallback());
    KeyResult result;
    static_cast<os_crypt_async::KeyProvider&>(*provider).GetKey(result.GetCallback());
    ASSERT_TRUE(std::get<1>(result.Get()).has_value());
    task_environment_.RunUntilIdle();
    EXPECT_FALSE(shown.IsReady());
    EXPECT_EQ(keychain.find_calls(), 1);
    EXPECT_EQ(keychain.add_if_absent_calls(), fresh ? 1 : 0);
    EXPECT_EQ(keychain.add_or_update_calls(), 0);
  }
}

TEST_F(SafeStorageGuardTest, InteractionRequiresOneExplainedRetry) {
  for (bool window_first : {false, true}) {
    ScriptedKeychain keychain;
    keychain.QueueFind(base::unexpected(errSecInteractionNotAllowed));
    keychain.QueueFind(std::string("test-only"));
    auto provider = os_crypt_async::KeychainKeyProvider::CreateForTesting(&keychain);
    ConfigureForOnboarding(*provider);
    KeyResult result;
    base::test::TestFuture<void> shown;
    if (window_first) {
      WhenInteractionRequired(shown.GetCallback());
    }
    static_cast<os_crypt_async::KeyProvider&>(*provider).GetKey(result.GetCallback());
    task_environment_.RunUntilIdle();
    if (!window_first) {
      EXPECT_FALSE(shown.IsReady());
      WhenInteractionRequired(shown.GetCallback());
    }
    ASSERT_TRUE(shown.Wait());
    EXPECT_FALSE(result.IsReady());
    EXPECT_EQ(keychain.find_calls(), 1);
    ContinueAfterExplanation();
    ContinueAfterExplanation();
    ASSERT_TRUE(std::get<1>(result.Get()).has_value());
    EXPECT_EQ(keychain.find_calls(), 2);
    EXPECT_EQ(keychain.add_if_absent_calls(), 0);
  }
}

TEST_F(SafeStorageGuardTest, ProviderFailsClosedAndRecoversOnStartOver) {
  ScriptedKeychain keychain;
  ResetSafeStorageGuardForTesting(/*fresh_user_data_dir=*/false);
  keychain.QueueFind(base::unexpected(errSecItemNotFound));

  OSStatus seen_status = noErr;
  base::OnceClosure retry_closure;
  base::RunLoop handler_loop;
  os_crypt_async::SetSafeStorageUnreadableHandler(
      base::BindLambdaForTesting([&](OSStatus status, base::OnceClosure retry) {
        seen_status = status;
        retry_closure = std::move(retry);
        handler_loop.Quit();
      }));

  std::unique_ptr<os_crypt_async::KeyProvider> provider =
      os_crypt_async::KeychainKeyProvider::CreateForTesting(&keychain);
  base::test::TestFuture<
      const std::string&,
      base::expected<os_crypt_async::Encryptor::Key,
                     os_crypt_async::KeyProvider::KeyError>>
      key_future;
  provider->GetKey(key_future.GetCallback());

  handler_loop.Run();
  EXPECT_EQ(seen_status, errSecItemNotFound);
  // Fail-closed invariant: OSCrypt callback has NOT been invoked without a key.
  EXPECT_FALSE(key_future.IsReady());
  EXPECT_EQ(keychain.add_if_absent_calls(), 0);

  // User explicitly chooses "Start Over with a New Key".
  GrantOneTimeStartOverForTesting();
  keychain.QueueFind(base::unexpected(errSecItemNotFound));
  keychain.QueueAddIfAbsent(noErr);
  std::move(retry_closure).Run();

  auto& [tag, key_result] = key_future.Get();
  EXPECT_EQ(tag, "v10");
  ASSERT_TRUE(key_result.has_value());
  EXPECT_EQ(keychain.add_if_absent_calls(), 1);
}

TEST_F(SafeStorageGuardTest, ProviderRetriesTransientErrorWithoutPrompting) {
  ScriptedKeychain keychain;
  keychain.QueueFind(base::unexpected(errSecNotAvailable));
  keychain.QueueFind("recovered-secret");

  bool handler_called = false;
  os_crypt_async::SetSafeStorageUnreadableHandler(base::BindLambdaForTesting(
      [&](OSStatus, base::OnceClosure) { handler_called = true; }));

  std::unique_ptr<os_crypt_async::KeyProvider> provider =
      os_crypt_async::KeychainKeyProvider::CreateForTesting(&keychain);
  base::test::TestFuture<
      const std::string&,
      base::expected<os_crypt_async::Encryptor::Key,
                     os_crypt_async::KeyProvider::KeyError>>
      key_future;
  provider->GetKey(key_future.GetCallback());

  auto& [tag, key_result] = key_future.Get();
  EXPECT_EQ(tag, "v10");
  ASSERT_TRUE(key_result.has_value());
  EXPECT_FALSE(handler_called);
  EXPECT_EQ(keychain.find_calls(), 2);
}

}  // namespace

}  // namespace tangent::safe_storage
