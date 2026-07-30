// Copyright 2026 The Tangent Authors

#include "tangent/browser/boosts/boost_registry.h"

#include <string>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/bind.h"
#include "base/test/scoped_path_override.h"
#include "chrome/common/chrome_paths.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

constexpr char kDefaultProfile[] = "Default";

TEST(BoostRegistryTest, FailedWriteKeepsLastDurableState) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath user_data_dir = temp_dir.GetPath().Append("user-data");
  ASSERT_TRUE(base::CreateDirectory(user_data_dir));
  base::ScopedPathOverride user_data_override(chrome::DIR_USER_DATA,
                                              user_data_dir);

  BoostRegistry* registry = BoostRegistry::GetInstance();
  BoostMutationReceipt receipt =
      registry->SetBoost(kDefaultProfile, "https://example.com",
                         "body { color: green; }", "", true);
  ASSERT_EQ(receipt.status, BoostMutationStatus::kCommitted);
  ASSERT_NE(registry->FindByOrigin(kDefaultProfile, "https://example.com"),
            nullptr);

  // A regular file at DIR_USER_DATA makes the atomic child-file write fail
  // deterministically without depending on platform permission behavior.
  ASSERT_TRUE(base::DeletePathRecursively(user_data_dir));
  ASSERT_TRUE(base::WriteFile(user_data_dir, "not a directory"));

  receipt = registry->SetBoost(kDefaultProfile, "https://example.com",
                               "body { color: red; }", "", false);

  EXPECT_EQ(receipt.status, BoostMutationStatus::kFailed);
  EXPECT_FALSE(receipt.error.empty());
  const Boost* boost =
      registry->FindByOrigin(kDefaultProfile, "https://example.com");
  ASSERT_NE(boost, nullptr);
  EXPECT_EQ(boost->css, "body { color: green; }");
  EXPECT_TRUE(boost->enabled);
}

TEST(BoostRegistryTest, FailedCreatePublishesNoDurableIdentity) {
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      base::FilePath(FILE_PATH_LITERAL("TangentBoosts-test.json")),
      base::BindRepeating(
          [](const base::FilePath&, std::string_view) { return false; }));

  const BoostMutationReceipt receipt = registry->SetBoost(
      kDefaultProfile, "https://new.example", "body {}", "", true);

  EXPECT_EQ(receipt.status, BoostMutationStatus::kFailed);
  EXPECT_EQ(registry->FindByOrigin(kDefaultProfile, "https://new.example"),
            nullptr);
  EXPECT_TRUE(registry->boosts().empty());
}

TEST(BoostRegistryTest, FailedToggleAndDeleteReplayExactPriorVector) {
  bool fail_writes = false;
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      base::FilePath(FILE_PATH_LITERAL("TangentBoosts-test.json")),
      base::BindRepeating([](bool* fail_writes, const base::FilePath&,
                             std::string_view) { return !*fail_writes; },
                          &fail_writes));
  ASSERT_EQ(registry
                ->SetBoost(kDefaultProfile, "https://one.example", "one",
                           "script-one", true)
                .status,
            BoostMutationStatus::kCommitted);
  ASSERT_EQ(registry
                ->SetBoost(kDefaultProfile, "https://two.example", "two",
                           "script-two", false)
          .status,
      BoostMutationStatus::kCommitted);

  fail_writes = true;
  EXPECT_EQ(registry->SetEnabled(kDefaultProfile, "https://one.example", false)
                .status,
            BoostMutationStatus::kFailed);
  EXPECT_EQ(
      registry->RemoveBoost(kDefaultProfile, "https://two.example").status,
            BoostMutationStatus::kFailed);

  ASSERT_EQ(registry->boosts().size(), 2u);
  EXPECT_EQ(registry->boosts()[0].origin, "https://one.example");
  EXPECT_TRUE(registry->boosts()[0].enabled);
  EXPECT_EQ(registry->boosts()[1].origin, "https://two.example");
  EXPECT_EQ(registry->boosts()[1].css, "two");
  EXPECT_EQ(registry->boosts()[1].js, "script-two");
  EXPECT_FALSE(registry->boosts()[1].enabled);
}

TEST(BoostRegistryTest, DuplicateOriginsCannotSurviveOneDeleteReceipt) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  ASSERT_TRUE(base::WriteFile(path, R"json({
    "boosts": [
      {"profile":"Default","origin":"https://duplicate.example","css":"first","enabled":true},
      {"profile":"Default","origin":"https://duplicate.example","js":"second","enabled":true}
    ]
  })json"));
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path, base::BindRepeating(
                [](const base::FilePath&, std::string_view) { return true; }));
  ASSERT_TRUE(registry->boosts().empty());

  EXPECT_EQ(registry->RemoveBoost(kDefaultProfile, "https://duplicate.example")
                .status,
            BoostMutationStatus::kFailed);
  EXPECT_EQ(
      registry->FindByOrigin(kDefaultProfile, "https://duplicate.example"),
      nullptr);
  EXPECT_TRUE(registry->boosts().empty());
}

TEST(BoostRegistryTest, MissingProfileKeyIsInvalidInput) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  const std::string invalid_bytes = R"json({
    "boosts": [
      {"origin":"https://unowned.example","css":"x","enabled":true}
    ]
  })json";
  ASSERT_TRUE(base::WriteFile(path, invalid_bytes));

  size_t write_calls = 0;
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));

  EXPECT_TRUE(registry->boosts().empty());
  EXPECT_EQ(
      registry
          ->SetBoost(kDefaultProfile, "https://unowned.example", "", "", true)
          .status,
      BoostMutationStatus::kFailed);
  EXPECT_EQ(write_calls, 0u);
  std::string after;
  ASSERT_TRUE(base::ReadFileToString(path, &after));
  EXPECT_EQ(after, invalid_bytes);
}

TEST(BoostRegistryTest, OversizedFileIsRejectedBeforeJsonParsing) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  std::string oversized(4 * 1024 * 1024 + 1, ' ');
  oversized.append(
      R"json({"boosts":[{"profile":"Default","origin":"https://private.example"}]})json");
  ASSERT_TRUE(base::WriteFile(path, oversized));

  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path, base::BindRepeating(
                [](const base::FilePath&, std::string_view) { return true; }));

  EXPECT_TRUE(registry->boosts().empty());
}

TEST(BoostRegistryTest,
     ExistingUnreadableRegistryBlocksEveryReplacementAttempt) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  ASSERT_TRUE(base::WriteFile(path, R"json({
    "boosts": [{
      "origin": "https://durable.example",
      "css": "body { color: green; }",
      "enabled": true
    }]
  })json"));
  ASSERT_TRUE(base::SetPosixFilePermissions(path, 0));

  size_t write_calls = 0;
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));
  const BoostMutationReceipt receipt =
      registry->SetBoost(kDefaultProfile, "https://invented.example",
                         "body { color: red; }", "", true);

  EXPECT_EQ(receipt.status, BoostMutationStatus::kFailed);
  EXPECT_FALSE(receipt.error.empty());
  EXPECT_EQ(write_calls, 0u);
  EXPECT_TRUE(registry->boosts().empty());

  ASSERT_TRUE(base::SetPosixFilePermissions(
      path, base::FILE_PERMISSION_READ_BY_USER |
                base::FILE_PERMISSION_WRITE_BY_USER));
}

TEST(BoostRegistryTest,
     ExistingReadableButInvalidRegistryBlocksEveryReplacementAttempt) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  const std::string corrupt_bytes = R"json({"boosts":"not-a-list"})json";
  ASSERT_TRUE(base::WriteFile(path, corrupt_bytes));

  size_t write_calls = 0;
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));
  const BoostMutationReceipt receipt =
      registry->SetBoost(kDefaultProfile, "https://invented.example",
                         "body { color: red; }", "", true);

  EXPECT_EQ(receipt.status, BoostMutationStatus::kFailed);
  EXPECT_FALSE(receipt.error.empty());
  EXPECT_EQ(write_calls, 0u);
  EXPECT_TRUE(registry->boosts().empty());
  std::string after;
  ASSERT_TRUE(base::ReadFileToString(path, &after));
  EXPECT_EQ(after, corrupt_bytes);
}

TEST(BoostRegistryTest,
     PartiallyParseableRegistryBlocksUpdateDeleteAndCreateGateways) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  const std::string corrupt_bytes = R"json({
    "boosts": [
      {"profile":"Default","origin":"https://real.example","enabled":true},
      {"profile":"Default","origin":"https://damaged.example","css":42,"enabled":"yes"}
    ]
  })json";
  ASSERT_TRUE(base::WriteFile(path, corrupt_bytes));

  size_t write_calls = 0;
  std::unique_ptr<BoostRegistry> registry = BoostRegistry::CreateForTesting(
      path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));
  ASSERT_TRUE(registry->boosts().empty());

  EXPECT_EQ(registry->SetEnabled(kDefaultProfile, "https://real.example", false)
                .status,
            BoostMutationStatus::kFailed);
  EXPECT_EQ(
      registry->RemoveBoost(kDefaultProfile, "https://real.example").status,
      BoostMutationStatus::kFailed);
  EXPECT_EQ(
      registry
          ->SetBoost(kDefaultProfile, "https://invented.example", "", "", true)
          .status,
      BoostMutationStatus::kFailed);
  EXPECT_EQ(registry->FindByOrigin(kDefaultProfile, "https://real.example"),
            nullptr);
  EXPECT_EQ(write_calls, 0u);
  std::string after;
  ASSERT_TRUE(base::ReadFileToString(path, &after));
  EXPECT_EQ(after, corrupt_bytes);
}

TEST(BoostRegistryTest,
     MutationCannotCommitAFileThatTheNextProcessRejectsWholesale) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  std::unique_ptr<BoostRegistry> registry =
      BoostRegistry::CreateForTesting(path, {});
  const std::string css(800 * 1024, 'x');

  for (int index = 0; index < 5; ++index) {
    const BoostMutationReceipt receipt = registry->SetBoost(
        kDefaultProfile, "https://site-" + std::to_string(index) + ".example",
        css, "", true);
    ASSERT_EQ(receipt.status, BoostMutationStatus::kCommitted) << receipt.error;
  }
  const BoostMutationReceipt rejected = registry->SetBoost(
      kDefaultProfile, "https://site-5.example", css, "", true);
  EXPECT_EQ(rejected.status, BoostMutationStatus::kFailed);
  EXPECT_EQ(registry->boosts().size(), 5u);
  registry.reset();

  // The failed sixth mutation must leave the prior atomic file intact and
  // fully loadable by a fresh process.
  registry = BoostRegistry::CreateForTesting(path, {});
  EXPECT_EQ(registry->boosts().size(), 5u);
  EXPECT_NE(registry->FindByOrigin(kDefaultProfile, "https://site-0.example"),
            nullptr);
  EXPECT_EQ(registry->FindByOrigin(kDefaultProfile, "https://site-5.example"),
            nullptr);
}

TEST(BoostRegistryTest, SameOriginIsIsolatedByProfileAtEveryGateway) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path = temp_dir.GetPath().Append("TangentBoosts.json");
  std::unique_ptr<BoostRegistry> registry =
      BoostRegistry::CreateForTesting(path, {});
  ASSERT_EQ(
      registry->SetBoost("Profile A", "https://shared.example", "a", "", true)
          .status,
      BoostMutationStatus::kCommitted);
  ASSERT_EQ(
      registry->SetBoost("Profile B", "https://shared.example", "b", "", true)
          .status,
      BoostMutationStatus::kCommitted);

  const Boost* profile_a =
      registry->FindByOrigin("Profile A", "https://shared.example");
  const Boost* profile_b =
      registry->FindByOrigin("Profile B", "https://shared.example");
  ASSERT_NE(profile_a, nullptr);
  ASSERT_NE(profile_b, nullptr);
  EXPECT_EQ(profile_a->css, "a");
  EXPECT_EQ(profile_b->css, "b");
  ASSERT_EQ(registry->BoostsForProfile("Profile A").size(), 1u);
  ASSERT_EQ(registry->BoostsForProfile("Profile B").size(), 1u);
  EXPECT_EQ(
      registry->SetEnabled("Profile B", "https://shared.example", false).status,
      BoostMutationStatus::kCommitted);
  EXPECT_TRUE(
      registry->FindByOrigin("Profile A", "https://shared.example")->enabled);
  EXPECT_FALSE(
      registry->FindByOrigin("Profile B", "https://shared.example")->enabled);
  EXPECT_EQ(registry->RemoveBoost("Profile B", "https://shared.example").status,
            BoostMutationStatus::kCommitted);
  EXPECT_EQ(registry->FindByOrigin("Profile B", "https://shared.example"),
            nullptr);
  ASSERT_NE(registry->FindByOrigin("Profile A", "https://shared.example"),
            nullptr);

  registry.reset();
  registry = BoostRegistry::CreateForTesting(path, {});
  ASSERT_EQ(registry->boosts().size(), 1u);
  EXPECT_EQ(registry->boosts()[0].profile_key, "Profile A");
  EXPECT_EQ(registry->boosts()[0].css, "a");
  EXPECT_TRUE(registry->boosts()[0].enabled);
}

TEST(BoostRegistryOriginRoutingTest,
     MutationNeverTargetsAnotherOriginsActivePage) {
  EXPECT_TRUE(BoostOriginMatchesUrl("https://target.example",
                                    GURL("https://target.example/path")));
  EXPECT_FALSE(BoostOriginMatchesUrl("https://target.example",
                                     GURL("https://other.example/path")));
  EXPECT_FALSE(
      BoostOriginMatchesUrl("https://target.example", GURL("about:blank")));
}

}  // namespace
}  // namespace tangent
