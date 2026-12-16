// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <Security/Security.h>

#include <array>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "base/base64.h"
#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/run_loop.h"
#include "base/strings/string_view_util.h"
#include "base/test/bind.h"
#include "base/test/scoped_feature_list.h"
#include "base/test/task_environment.h"
#include "base/test/test_future.h"
#include "base/values.h"
#include "components/os_crypt/async/browser/keychain_key_provider.h"
#include "components/os_crypt/async/browser/os_crypt_async.h"
#include "components/os_crypt/async/common/encryptor.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/testing_pref_service.h"
#include "crypto/aes_cbc.h"
#include "crypto/apple/fake_keychain_v2.h"
#include "crypto/hash.h"
#include "services/preferences/public/cpp/tracked/configuration.h"
#include "services/preferences/public/cpp/tracked/pref_names.h"
#include "services/preferences/tracked/dictionary_hash_store_contents.h"
#include "services/preferences/tracked/features.h"
#include "services/preferences/tracked/pref_hash_filter.h"
#include "services/preferences/tracked/pref_hash_store_impl.h"
#include "services/preferences/tracked/pref_hash_store_transaction.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::safe_storage {

namespace {

using EnforcementLevel =
    prefs::mojom::TrackedPreferenceMetadata::EnforcementLevel;
using PrefTrackingStrategy =
    prefs::mojom::TrackedPreferenceMetadata::PrefTrackingStrategy;
using ValueType = prefs::mojom::TrackedPreferenceMetadata::ValueType;

constexpr char kExtensionsPref[] = "extensions.settings";
constexpr char kStartupPref[] = "session.restore_on_startup";
constexpr char kSeed[] = "tangent-test-seed";

std::vector<prefs::mojom::TrackedPreferenceMetadataPtr> MakeTrackedConfig() {
  constexpr prefs::TrackedPreferenceMetadata kTrackedPrefs[] = {
      {0, kExtensionsPref, EnforcementLevel::ENFORCE_ON_LOAD,
       PrefTrackingStrategy::SPLIT, ValueType::PERSONAL},
      {1, kStartupPref, EnforcementLevel::ENFORCE_ON_LOAD,
       PrefTrackingStrategy::ATOMIC, ValueType::PERSONAL},
  };
  return prefs::ConstructTrackedConfiguration(kTrackedPrefs);
}

class PrefHashMigrationTest : public ::testing::Test {
 protected:
  void SetUp() override {
    feature_list_.InitAndEnableFeature(tracked::kEncryptedPrefHashing);
    fake_keychain_.set_find_generic_result(noErr);
  }

  std::unique_ptr<os_crypt_async::OSCryptAsync> MakeOSCrypt(
      std::string tag = "v10",
      std::vector<uint8_t> salt = {'s', 'a', 'l', 't', 'y', 's', 'a', 'l',
                                   't'}) {
    std::vector<std::pair<os_crypt_async::OSCryptAsync::Precedence,
                          std::unique_ptr<os_crypt_async::KeyProvider>>>
        providers;
    providers.emplace_back(
        10u, os_crypt_async::KeychainKeyProvider::CreateForTesting(
                 &fake_keychain_, std::move(tag), salt));
    return std::make_unique<os_crypt_async::OSCryptAsync>(std::move(providers));
  }

  scoped_refptr<const os_crypt_async::Encryptor> GetEncryptor(
      os_crypt_async::OSCryptAsync* os_crypt) {
    base::test::TestFuture<scoped_refptr<os_crypt_async::Encryptor>> future;
    os_crypt->GetInstance(future.GetCallback());
    return future.Take();
  }

  std::unique_ptr<TestingPrefServiceSimple> MakePrefService() {
    auto prefs = std::make_unique<TestingPrefServiceSimple>();
    prefs->registry()->RegisterDictionaryPref(kExtensionsPref);
    prefs->registry()->RegisterIntegerPref(kStartupPref, 0);
    prefs->registry()->RegisterListPref(user_prefs::kTrackedPreferencesReset);
    prefs->registry()->RegisterStringPref(user_prefs::kPreferenceResetTime, "");
    prefs->registry()->RegisterStringPref(user_prefs::kScheduleToFlushToDisk,
                                          "");
    return prefs;
  }

  // Runs one full PrefHashFilter load + deferred encryptor revalidation +
  // serialize cycle, returning the serialized pref dictionary as it would be
  // written back to disk.
  base::DictValue RunLaunchCycle(base::DictValue on_disk,
                                 os_crypt_async::OSCryptAsync* os_crypt,
                                 const std::string& seed,
                                 TestingPrefServiceSimple* pref_service,
                                 base::DictValue* out_loaded = nullptr) {
    auto store = std::make_unique<PrefHashStoreImpl>(
        seed, /*use_super_hmac=*/true, /*use_super_encrypted_hash=*/true);
    PrefHashFilter filter(std::move(store),
                          PrefHashFilter::StoreContentsPair(),
                          MakeTrackedConfig(), mojo::NullRemote(), nullptr,
                          /*reporting_ids_count=*/10, os_crypt);
    filter.SetPrefService(pref_service);

    base::DictValue loaded;
    base::RunLoop deferred_loop;
    filter.SetOnDeferredRevalidationCompleteForTesting(
        deferred_loop.QuitClosure());

    filter.FilterOnLoad(
        base::BindLambdaForTesting([&](base::DictValue contents, bool) {
          loaded = std::move(contents);
          // Seed the live TestingPrefServiceSimple with Pass 1's loaded values
          // before Pass 2 runs on the message loop.
          if (const base::DictValue* ext =
                  loaded.FindDictByDottedPath(kExtensionsPref)) {
            pref_service->SetDict(kExtensionsPref, ext->Clone());
          } else {
            pref_service->ClearPref(kExtensionsPref);
          }
          if (const base::Value* startup =
                  loaded.FindByDottedPath(kStartupPref)) {
            pref_service->Set(kStartupPref, startup->Clone());
          } else {
            pref_service->ClearPref(kStartupPref);
          }
          if (out_loaded) {
            *out_loaded = loaded.Clone();
          }
        }),
        std::move(on_disk));

    deferred_loop.Run();

    // Simulate PrefService flushing its live values back through
    // FilterSerializeData.
    if (pref_service->HasPrefPath(kExtensionsPref)) {
      loaded.SetByDottedPath(kExtensionsPref,
                             pref_service->GetDict(kExtensionsPref).Clone());
    } else {
      loaded.RemoveByDottedPath(kExtensionsPref);
    }
    if (pref_service->HasPrefPath(kStartupPref)) {
      loaded.SetByDottedPath(kStartupPref,
                             pref_service->GetValue(kStartupPref).Clone());
    } else {
      loaded.RemoveByDottedPath(kStartupPref);
    }
    filter.FilterUpdate(kExtensionsPref);
    filter.FilterUpdate(kStartupPref);
    filter.FilterSerializeData(loaded);
    return loaded;
  }

  // Builds a valid on-disk pref store sealed with `encryptor` and `old_seed`.
  base::DictValue SealProfile(
      const std::string& old_seed,
      scoped_refptr<const os_crypt_async::Encryptor> encryptor) {
    base::DictValue disk;
    base::DictValue ext_entry;
    ext_entry.Set("first_install_time", "13380000000000000");
    ext_entry.Set("path", "/extensions/ublock");
    base::DictValue exts;
    exts.Set("cjpalhdlnbpafiamejdnhcphjbkeiagm", std::move(ext_entry));
    disk.SetByDottedPath(kExtensionsPref, std::move(exts));
    disk.SetByDottedPath(kStartupPref, 4);

    PrefHashStoreImpl store(old_seed, /*use_super_hmac=*/true,
                            /*use_super_encrypted_hash=*/true);
    DictionaryHashStoreContents contents(disk);
    auto tx = store.BeginTransaction(&contents, std::move(encryptor));
    tx->StoreSplitHmac(kExtensionsPref,
                       disk.FindDictByDottedPath(kExtensionsPref));
    tx->StoreSplitEncryptedHash(kExtensionsPref,
                                disk.FindDictByDottedPath(kExtensionsPref));
    tx->StoreHmac(kStartupPref, disk.FindByDottedPath(kStartupPref));
    tx->StoreEncryptedHash(kStartupPref, disk.FindByDottedPath(kStartupPref));
    tx->StampSuperHmac();
    return disk;
  }

  base::test::TaskEnvironment task_environment_{
      base::test::TaskEnvironment::MainThreadType::UI,
      base::test::TaskEnvironment::ThreadPoolExecutionMode::ASYNC};
  base::test::ScopedFeatureList feature_list_;
  crypto::apple::FakeKeychainV2 fake_keychain_{"test-access-group"};
};

TEST_F(PrefHashMigrationTest,
       RestoresExtensionsAndAtomicPrefAfterHardwareIdChange) {
  auto os_crypt = MakeOSCrypt();
  auto encryptor = GetEncryptor(os_crypt.get());

  // Seal with the real Safe Storage key, then corrupt the legacy HMACs to
  // simulate moving the profile to a Mac with a different IOPlatformUUID
  // (where the Keychain item migrated intact).
  base::DictValue disk = SealProfile(kSeed, encryptor);
  disk.SetByDottedPath("protection.macs.extensions.settings."
                       "cjpalhdlnbpafiamejdnhcphjbkeiagm",
                       "00000000000000000000000000000000"
                       "00000000000000000000000000000000");
  disk.SetByDottedPath("protection.macs.session.restore_on_startup",
                       "00000000000000000000000000000000"
                       "00000000000000000000000000000000");

  // Launch 1 on the new Mac: Pass 1 sets aside both entries, Pass 2 verifies
  // them against Safe Storage and stamps this Mac's HMAC.
  auto prefs1 = MakePrefService();
  base::DictValue loaded1;
  disk = RunLaunchCycle(std::move(disk), os_crypt.get(), kSeed, prefs1.get(),
                        &loaded1);
  const base::DictValue* exts_launch1 =
      loaded1.FindDictByDottedPath(kExtensionsPref);
  EXPECT_TRUE(!exts_launch1 ||
              !exts_launch1->contains("cjpalhdlnbpafiamejdnhcphjbkeiagm"));
  EXPECT_FALSE(loaded1.FindByDottedPath(kStartupPref));
  EXPECT_TRUE(
      prefs1->GetList(user_prefs::kTrackedPreferencesReset).empty());
  ASSERT_TRUE(disk.FindDict("tangent_awaiting_safe_storage"));

  // Launch 2 on the new Mac: Pass 1 restores both entries before PrefService
  // publishes; Pass 2 re-verifies strictly and clears the awaiting store.
  auto prefs2 = MakePrefService();
  base::DictValue loaded2;
  disk = RunLaunchCycle(std::move(disk), os_crypt.get(), kSeed, prefs2.get(),
                        &loaded2);
  const base::DictValue* restored_exts =
      loaded2.FindDictByDottedPath(kExtensionsPref);
  ASSERT_TRUE(restored_exts);
  EXPECT_TRUE(restored_exts->contains("cjpalhdlnbpafiamejdnhcphjbkeiagm"));
  EXPECT_EQ(loaded2.FindIntByDottedPath(kStartupPref), 4);
  EXPECT_FALSE(disk.FindDict("tangent_awaiting_safe_storage"));
  EXPECT_TRUE(
      prefs2->GetList(user_prefs::kTrackedPreferencesReset).empty());
}

TEST_F(PrefHashMigrationTest, RejectsPublicEmptyFallbackKeyForgery) {
  auto os_crypt = MakeOSCrypt();
  base::DictValue disk;
  disk.SetByDottedPath(kStartupPref, 99);

  // Forge an encrypted hash using Chromium's hardcoded public kEmptyKey for
  // AES-128-CBC (components/os_crypt/async/common/encryptor.cc).
  crypto::hash::Hasher hasher(crypto::hash::kSha256);
  hasher.Update(base::as_byte_span(std::string_view(kSeed)));
  hasher.Update(base::as_byte_span(std::string_view(kStartupPref)));
  hasher.Update(base::as_byte_span(std::string_view("99")));
  std::array<uint8_t, crypto::hash::kSha256Size> digest;
  hasher.Finish(digest);

  constexpr auto kEmptyKey = std::to_array<uint8_t>(
      {0xd0, 0xd0, 0xec, 0x9c, 0x7d, 0x77, 0xd4, 0x3a, 0xc5, 0x41, 0x87, 0xfa,
       0x48, 0x18, 0xd1, 0x7f});
  constexpr std::array<uint8_t, crypto::aes_cbc::kBlockSize> kIv{
      ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' ',
      ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' ',
  };
  std::vector<uint8_t> ciphertext =
      crypto::aes_cbc::Encrypt(kEmptyKey, kIv, digest);
  std::vector<uint8_t> tagged = {'v', '1', '0'};
  tagged.insert(tagged.end(), ciphertext.begin(), ciphertext.end());

  disk.SetByDottedPath("protection.macs.session.restore_on_startup",
                       "00000000000000000000000000000000"
                       "00000000000000000000000000000000");
  disk.SetByDottedPath(
      "protection.macs.session.restore_on_startup_encrypted_hash",
      base::Base64Encode(tagged));

  auto prefs = MakePrefService();
  disk = RunLaunchCycle(std::move(disk), os_crypt.get(), kSeed, prefs.get());

  // Must be rejected and recorded in prefs.tracked_preferences_reset.
  EXPECT_FALSE(disk.FindDict("tangent_awaiting_safe_storage"));
  EXPECT_TRUE(prefs->GetList(user_prefs::kTrackedPreferencesReset)
                  .contains(kStartupPref));
}

TEST_F(PrefHashMigrationTest, SupportsV11CustomUserDataDirKeyTag) {
  auto os_crypt = MakeOSCrypt("v11", {'p', 'e', 'p', 'p', 'e', 'r'});
  auto encryptor = GetEncryptor(os_crypt.get());

  base::DictValue disk = SealProfile(kSeed, encryptor);
  disk.SetByDottedPath("protection.macs.session.restore_on_startup",
                       "00000000000000000000000000000000"
                       "00000000000000000000000000000000");

  auto prefs1 = MakePrefService();
  disk = RunLaunchCycle(std::move(disk), os_crypt.get(), kSeed, prefs1.get());
  ASSERT_TRUE(disk.FindDict("tangent_awaiting_safe_storage"));

  auto prefs2 = MakePrefService();
  base::DictValue loaded2;
  disk = RunLaunchCycle(std::move(disk), os_crypt.get(), kSeed, prefs2.get(),
                        &loaded2);
  EXPECT_EQ(loaded2.FindIntByDottedPath(kStartupPref), 4);
  EXPECT_FALSE(disk.FindDict("tangent_awaiting_safe_storage"));
}

}  // namespace

}  // namespace tangent::safe_storage
