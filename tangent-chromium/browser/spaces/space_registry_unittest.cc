// Copyright 2026 The Tangent Authors

#include "tangent/browser/spaces/space_registry.h"

#include <algorithm>
#include <cstdint>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/bind.h"
#include "base/strings/strcat.h"
#include "base/test/task_environment.h"
#include "base/time/time.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(SpaceRegistryTest, AbsentStorageSeedsExactlyOneFirstRunSpace) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  ASSERT_FALSE(base::PathExists(storage_path));
  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(storage_path, {});

  CatalogInitializationPlan plan = PlanCatalogInitialization(
      registry->TakeLoadedCatalogForHydration(), "aaaaaaaa-1111-4111-8111-111111111111");

  ASSERT_EQ(plan.load_outcome, SpaceRegistry::LoadOutcome::kAbsent);
  ASSERT_EQ(plan.seeds.size(), 1u);
  EXPECT_EQ(plan.seeds.front().name, "Personal");
  EXPECT_EQ(plan.seeds.front().profile_key.value(), "aaaaaaaa-1111-4111-8111-111111111111");
  EXPECT_EQ(plan.startup_active_space_id, plan.seeds.front().id.value());
  workspace::WorkspaceState state;
  EXPECT_EQ(state.InitializeCatalog(std::move(plan.seeds)),
            workspace::Status::kOk);
  ASSERT_EQ(state.Snapshot().spaces.size(), 1u);
  EXPECT_EQ(state.Snapshot().spaces.front().name, "Personal");
}

TEST(SpaceRegistryTest,
     StructurallyInvalidStorageCannotFabricatePersonalSpace) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  ASSERT_TRUE(base::WriteFile(
      storage_path,
      R"json({"schema_version":2,"spaces":[{"id":"not-a-uuid","profile":"aaaaaaaa-1111-4111-8111-111111111111"}]})json"));
  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(storage_path, {});

  SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  ASSERT_EQ(loaded.outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  CatalogInitializationPlan plan =
      PlanCatalogInitialization(std::move(loaded), "aaaaaaaa-1111-4111-8111-111111111111");

  EXPECT_EQ(plan.load_outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  EXPECT_TRUE(plan.seeds.empty())
      << "corrupt storage fabricated a replacement catalog";
  EXPECT_TRUE(std::ranges::none_of(plan.seeds, [](const auto& seed) {
    return seed.name == "Personal";
  })) << "corrupt storage fabricated the fictional Personal space";
  EXPECT_TRUE(plan.startup_active_space_id.empty());
}

TEST(SpaceRegistryTest, ValidEmptyStorageRemainsAnEmptyLoadedCatalog) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  ASSERT_TRUE(base::WriteFile(storage_path, R"json({"schema_version":2,"spaces":[]})json"));
  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(storage_path, {});

  CatalogInitializationPlan plan = PlanCatalogInitialization(
      registry->TakeLoadedCatalogForHydration(), "aaaaaaaa-1111-4111-8111-111111111111");

  EXPECT_EQ(plan.load_outcome, SpaceRegistry::LoadOutcome::kLoaded);
  EXPECT_TRUE(plan.seeds.empty())
      << "a valid empty catalog was reinterpreted as first run";
  EXPECT_TRUE(plan.startup_active_space_id.empty());
  workspace::WorkspaceState state;
  EXPECT_EQ(state.InitializeCatalog(std::move(plan.seeds)),
            workspace::Status::kOk);
  EXPECT_TRUE(state.Snapshot().spaces.empty());
}

TEST(SpaceRegistryTest, MissingRequiredSpaceShapeDiscardsCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Incomplete",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111"
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, UnknownDurableFieldsDiscardCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "unexpected": true,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Complete",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, UnknownSpaceFieldsDiscardCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Complete",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "unexpected": true,
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, UnknownThemeFieldsDiscardCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Complete",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0,
        "unexpected": true
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, RemovedPerSurfaceGlassFieldsDiscardCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Old glass shape",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0,
        "sidebar_glass": 0.0,
        "palette_glass": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, RemovedLucideIconShapeDiscardsCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Legacy icon",
      "icon": "lucide:globe",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, NonCanonicalThemeNumberTypesDiscardCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Integer grain",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, OutOfRangeThemeValueDiscardsCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Out of range",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 2.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, InvalidThemeColorDiscardsCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Invalid color",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": ["not-a-color"],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, UnknownActiveSpaceDiscardsCatalogWholesale) {
  const std::string catalog = R"json({
    "schema_version": 2,
    "active_space": "22222222-2222-4222-8222-222222222222",
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Only space",
      "icon": "",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "colors": [],
        "grain": 0.0,
        "appearance": 0,
        "translucency": 0.0
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
  EXPECT_FALSE(valid);
}

TEST(SpaceRegistryTest, DuplicateIdDiscardsCatalogWholesale) {
  const std::string duplicate_catalog = R"json({
    "schema_version": 2,
    "active_space": "11111111-1111-4111-8111-111111111111",
    "spaces": [
      {
        "id": "11111111-1111-4111-8111-111111111111",
        "name": "One",
        "icon": "",
        "profile": "aaaaaaaa-1111-4111-8111-111111111111"
      },
      {
        "id": "11111111-1111-4111-8111-111111111111",
        "name": "Duplicate",
        "icon": "",
        "profile": "bbbbbbbb-2222-4222-8222-222222222222"
      }
    ]
  })json";
  bool valid = true;
  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(duplicate_catalog, &valid);
  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
  EXPECT_TRUE(parsed.startup_active_space_id.empty());
}

TEST(SpaceRegistryTest, EmptyProfileDiscardsCatalogWholesale) {
  const std::string empty_profile_catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "22222222-2222-4222-8222-222222222222",
      "name": "Invalid",
      "profile": ""
    }]
  })json";
  bool valid = true;
  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(empty_profile_catalog, &valid);
  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
}

TEST(SpaceRegistryTest, UnsafeProfileBasenamesLeaveAuthorityUnestablished) {
  const std::vector<std::string> unsafe_profile_json = {
      R"json("..")json",          R"json("../Default")json",
      R"json("Default/Other")json", R"json("/tmp/Default")json",
      R"json("Default\u0000Other")json", R"json(".")json",
      R"json("Default")json", R"json("Profile 1")json",
      R"json("Guest Profile")json", R"json("System Profile")json",
      R"json("AAAAAAAA-1111-4111-8111-111111111111")json",
      R"json("aaaaaaaa-1111-4111-8111-111111111111#otr@42")json",
      R"json("Default/")json"};
  for (const std::string& profile : unsafe_profile_json) {
    const std::string catalog =
        R"json({"schema_version":2,"spaces":[{"id":"22222222-2222-4222-8222-222222222222","name":"Invalid","icon":"","profile":)json" +
        profile +
        R"json(,"theme":{"colors":[],"grain":0.0,"appearance":0,"translucency":0.0}}]})json";
    bool valid = true;
    const SpaceRegistry::LoadedCatalog parsed =
        SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
    EXPECT_FALSE(valid) << profile;
    EXPECT_EQ(parsed.outcome,
              SpaceRegistry::LoadOutcome::kAuthorityUnestablished)
        << profile;
    EXPECT_TRUE(parsed.spaces.empty()) << profile;
  }
}

TEST(SpaceRegistryTest, OutOfRangeAppearanceDiscardsCatalogBeforeIntegerCast) {
  const std::string out_of_range_catalog = R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "33333333-3333-4333-8333-333333333333",
      "name": "Invalid appearance",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111",
      "theme": {
        "appearance": 1e100
      }
    }]
  })json";
  bool valid = true;
  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(out_of_range_catalog, &valid);
  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
}

TEST(SpaceRegistryTest, OversizedCatalogIsRejectedBeforeJsonParsing) {
  std::string oversized(4 * 1024 * 1024 + 1, ' ');
  oversized.append(R"json({"schema_version":2,"spaces":[]})json");
  bool valid = true;

  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(oversized, &valid);

  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
}

TEST(SpaceRegistryTest,
     RejectedRenameCannotOverwriteCatalogWithUnreadableSnapshot) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(storage_path, {});

  workspace::WorkspaceSnapshot snapshot;
  snapshot.revision = 1;
  snapshot.spaces.push_back(
      {workspace::SpaceId("11111111-1111-4111-8111-111111111111"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"), "Personal", "phosphor:house"});
  snapshot.spaces.push_back(
      {workspace::SpaceId("22222222-2222-4222-8222-222222222222"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"), "Work", "phosphor:briefcase"});
  std::string error;
  ASSERT_TRUE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error))
      << error;

  workspace::WorkspaceSnapshot unreadable_candidate = snapshot;
  unreadable_candidate.revision = 2;
  unreadable_candidate.spaces[1].name.assign(1025, 'x');
  EXPECT_FALSE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(unreadable_candidate),
      &error));
  registry.reset();

  // A rejected candidate must leave the prior atomic file intact, and a fresh
  // process must hydrate every row from that exact persisted representation.
  registry = SpaceRegistry::CreateForTesting(storage_path, {});
  SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  ASSERT_EQ(loaded.spaces.size(), 2u);
  EXPECT_EQ(loaded.spaces[0].name, "Personal");
  EXPECT_EQ(loaded.spaces[1].name, "Work");
}

TEST(SpaceRegistryTest,
     ExistingUnreadableCatalogBlocksEveryReplacementAttempt) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  ASSERT_TRUE(base::WriteFile(storage_path, R"json({
    "schema_version": 2,
    "spaces": [{
      "id": "11111111-1111-4111-8111-111111111111",
      "name": "Durable",
      "profile": "aaaaaaaa-1111-4111-8111-111111111111"
    }]
  })json"));
  ASSERT_TRUE(base::SetPosixFilePermissions(storage_path, 0));

  size_t write_calls = 0;
  std::unique_ptr<SpaceRegistry> registry = SpaceRegistry::CreateForTesting(
      storage_path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));
  workspace::WorkspaceSnapshot invented;
  invented.revision = 1;
  invented.spaces.push_back(
      {workspace::SpaceId("22222222-2222-4222-8222-222222222222"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"), "Invented", "phosphor:house"});
  std::string error;

  EXPECT_FALSE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(invented), &error));
  EXPECT_FALSE(error.empty());
  EXPECT_EQ(write_calls, 0u);

  ASSERT_TRUE(base::SetPosixFilePermissions(
      storage_path, base::FILE_PERMISSION_READ_BY_USER |
                        base::FILE_PERMISSION_WRITE_BY_USER));
}

TEST(SpaceRegistryTest,
     ExistingReadableButInvalidCatalogBlocksEveryReplacementAttempt) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const std::string corrupt_bytes =
      R"json({"schema_version":2,"spaces":[{"id":"not-a-uuid","profile":"aaaaaaaa-1111-4111-8111-111111111111"}]})json";
  ASSERT_TRUE(base::WriteFile(storage_path, corrupt_bytes));

  size_t write_calls = 0;
  std::unique_ptr<SpaceRegistry> registry = SpaceRegistry::CreateForTesting(
      storage_path,
      base::BindRepeating(
          [](size_t* write_calls, const base::FilePath&, std::string_view) {
            ++*write_calls;
            return true;
          },
          &write_calls));
  SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  EXPECT_EQ(loaded.outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  workspace::WorkspaceSnapshot invented;
  invented.revision = 1;
  invented.spaces.push_back(
      {workspace::SpaceId("22222222-2222-4222-8222-222222222222"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"), "Invented", "phosphor:house"});
  std::string error;

  EXPECT_FALSE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(invented), &error));
  EXPECT_FALSE(error.empty());
  EXPECT_EQ(write_calls, 0u);
  std::string after;
  ASSERT_TRUE(base::ReadFileToString(storage_path, &after));
  EXPECT_EQ(after, corrupt_bytes);
}

TEST(SpaceRegistryTest,
     FirstProfileDeletionUsesAnAvailableProfileEvenWhenNoSpaceReferencesIt) {
  workspace::WorkspaceSnapshot snapshot;
  snapshot.spaces.push_back(
      {workspace::SpaceId("11111111-1111-4111-8111-111111111111"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"),
       "Only space",
       "phosphor:house",
       {"#112233"},
       0.0,
       0,
       0.0,
       std::nullopt});

  EXPECT_EQ(SpaceRegistry::ProfileDeletionTargetForTesting(
                "aaaaaaaa-1111-4111-8111-111111111111", snapshot,
                {"aaaaaaaa-1111-4111-8111-111111111111",
                 "bbbbbbbb-2222-4222-8222-222222222222"}),
            "bbbbbbbb-2222-4222-8222-222222222222");
}

TEST(SpaceRegistryTest,
     ProfileDeletionRebindRetriesARejectedDurableTransaction) {
  base::test::TaskEnvironment task_environment(
      base::test::TaskEnvironment::TimeSource::MOCK_TIME);
  size_t calls = 0;
  ProfileDeletionRebindQueue queue(base::BindRepeating(
      [](size_t* calls, const std::string&, const std::string&,
        ProfileDeletionRebindQueue::Completion completion) {
        ++*calls;
        std::move(completion).Run(
            *calls > 1
                ? ProfileDeletionRebindQueue::Result::kCommitted
                : ProfileDeletionRebindQueue::Result::kRetryableFailure);
      },
      &calls));

  queue.Start({"11111111-1111-4111-8111-111111111111"}, "bbbbbbbb-2222-4222-8222-222222222222");
  task_environment.RunUntilIdle();
  task_environment.FastForwardBy(base::Seconds(1));

  EXPECT_EQ(calls, 2u);
}

TEST(SpaceRegistryTest,
     ProfileDeletionRebindPermanentFailureDoesNotStarveLaterSpace) {
  base::test::TaskEnvironment task_environment(
      base::test::TaskEnvironment::TimeSource::MOCK_TIME);
  const std::string first = "11111111-1111-4111-8111-111111111111";
  const std::string second = "22222222-2222-4222-8222-222222222222";
  std::map<std::string, size_t> calls;
  ProfileDeletionRebindQueue queue(base::BindRepeating(
      [](std::map<std::string, size_t>* calls, const std::string& space_id,
        const std::string&, ProfileDeletionRebindQueue::Completion completion) {
        ++(*calls)[space_id];
        std::move(completion).Run(
            space_id == "11111111-1111-4111-8111-111111111111"
                ? ProfileDeletionRebindQueue::Result::kTerminalFailure
                : ProfileDeletionRebindQueue::Result::kCommitted);
      },
      &calls));

  queue.Start({first, second}, "bbbbbbbb-2222-4222-8222-222222222222");
  task_environment.RunUntilIdle();
  task_environment.FastForwardBy(base::Seconds(10));

  EXPECT_EQ(calls[first], 1u);
  EXPECT_EQ(calls[second], 1u);
}

// A space in retry backoff never holds the spaces queued after it.
TEST(SpaceRegistryTest,
     ProfileDeletionRebindRetryingSpaceDoesNotBlockTheNext) {
  base::test::TaskEnvironment task_environment(
      base::test::TaskEnvironment::TimeSource::MOCK_TIME);
  const std::string first = "11111111-1111-4111-8111-111111111111";
  const std::string second = "22222222-2222-4222-8222-222222222222";
  std::map<std::string, size_t> calls;
  ProfileDeletionRebindQueue queue(base::BindRepeating(
      [](std::map<std::string, size_t>* calls, const std::string& space_id,
         const std::string&, ProfileDeletionRebindQueue::Completion completion) {
        ++(*calls)[space_id];
        std::move(completion).Run(
            space_id == "11111111-1111-4111-8111-111111111111"
                ? ProfileDeletionRebindQueue::Result::kRetryableFailure
                : ProfileDeletionRebindQueue::Result::kCommitted);
      },
      &calls));

  queue.Start({first, second}, "bbbbbbbb-2222-4222-8222-222222222222");
  // No time passes: the second space runs while the first backs off.
  task_environment.RunUntilIdle();
  EXPECT_EQ(calls[first], 1u);
  EXPECT_EQ(calls[second], 1u);
}

// A retryable failure does not retry forever.
TEST(SpaceRegistryTest, ProfileDeletionRebindGivesUpAfterBoundedRetries) {
  base::test::TaskEnvironment task_environment(
      base::test::TaskEnvironment::TimeSource::MOCK_TIME);
  size_t calls = 0;
  ProfileDeletionRebindQueue queue(base::BindRepeating(
      [](size_t* calls, const std::string&, const std::string&,
         ProfileDeletionRebindQueue::Completion completion) {
        ++*calls;
        std::move(completion).Run(
            ProfileDeletionRebindQueue::Result::kRetryableFailure);
      },
      &calls));

  queue.Start({"11111111-1111-4111-8111-111111111111"}, "bbbbbbbb-2222-4222-8222-222222222222");
  task_environment.FastForwardBy(base::Minutes(10));
  // The first attempt plus one retry per backoff delay.
  EXPECT_EQ(calls, 5u);
  task_environment.FastForwardBy(base::Hours(1));
  EXPECT_EQ(calls, 5u);
}

TEST(SpaceRegistryTest,
     DirtySnapshotRetriesWithBackoffAndSurfacesPermanentFailureReceipt) {
  base::test::TaskEnvironment task_environment(
      base::test::TaskEnvironment::TimeSource::MOCK_TIME);
  bool fail_writes = true;
  size_t write_calls = 0;
  std::unique_ptr<SpaceRegistry> registry = SpaceRegistry::CreateForTesting(
      base::FilePath(FILE_PATH_LITERAL("TangentSpaces-test.json")),
      base::BindRepeating(
          [](bool* fail_writes, size_t* write_calls, const base::FilePath&,
             std::string_view) {
            ++*write_calls;
            return !*fail_writes;
          },
          &fail_writes, &write_calls));

  workspace::WorkspaceSnapshot snapshot;
  snapshot.revision = 7;
  snapshot.spaces.push_back(
      {workspace::SpaceId("11111111-1111-4111-8111-111111111111"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"),
       "Durable",
       "phosphor:house",
       {"#112233"},
       0.0,
       0,
       0.0,
       std::nullopt});
  registry->ProjectSnapshot(
      workspace::ProjectDurableCatalogSnapshot(snapshot));
  task_environment.RunUntilIdle();

  EXPECT_EQ(write_calls, 1u);
  EXPECT_TRUE(registry->has_dirty_snapshot_for_testing());
  EXPECT_EQ(registry->persistence_receipt().status,
            SpaceRegistry::PersistenceStatus::kRetrying);
  EXPECT_EQ(registry->persistence_receipt().revision, 7u);
  EXPECT_EQ(registry->persistence_receipt().attempts, 1u);

  // A newer authoritative snapshot cancels the scheduled retry and is tried
  // immediately; a stopped timer must never strand retained dirty state.
  snapshot.revision = 8;
  registry->ProjectSnapshot(
      workspace::ProjectDurableCatalogSnapshot(snapshot));
  task_environment.RunUntilIdle();
  EXPECT_EQ(write_calls, 2u);
  EXPECT_EQ(registry->persistence_receipt().revision, 8u);
  EXPECT_EQ(registry->persistence_receipt().attempts, 1u);

  task_environment.FastForwardBy(base::Milliseconds(100));
  task_environment.FastForwardBy(base::Seconds(1));
  task_environment.FastForwardBy(base::Seconds(10));
  EXPECT_EQ(write_calls, 5u);
  EXPECT_TRUE(registry->has_dirty_snapshot_for_testing());
  EXPECT_EQ(registry->persistence_receipt().status,
            SpaceRegistry::PersistenceStatus::kFailed);
  EXPECT_EQ(registry->persistence_receipt().revision, 8u);
  EXPECT_EQ(registry->persistence_receipt().attempts, 4u);
  EXPECT_FALSE(registry->persistence_receipt().error.empty());

  // A later authoritative publication retries the newest complete snapshot
  // immediately and clears dirty state only after the checked atomic write.
  fail_writes = false;
  snapshot.revision = 9;
  registry->ProjectSnapshot(
      workspace::ProjectDurableCatalogSnapshot(snapshot));
  task_environment.RunUntilIdle();
  // One failed backup write per attempt so far, then backup and primary.
  EXPECT_EQ(write_calls, 7u);
  EXPECT_FALSE(registry->has_dirty_snapshot_for_testing());
  EXPECT_EQ(registry->persistence_receipt().status,
            SpaceRegistry::PersistenceStatus::kClean);
  EXPECT_EQ(registry->persistence_receipt().revision, 9u);
  EXPECT_EQ(registry->persistence_receipt().attempts, 1u);
}


// A complete, readable catalog for backup recovery.
std::string CurrentCatalog(std::string_view name) {
  return base::StrCat(
      {R"json({"schema_version":2,"spaces":[{"id":"11111111-1111-4111-8111-111111111111","name":")json",
       name,
       R"json(","icon":"","profile":"aaaaaaaa-1111-4111-8111-111111111111","theme":{"colors":[],"grain":0.0,"appearance":0,"translucency":0.0}}]})json"});
}

workspace::WorkspaceSnapshot NamedSnapshot(uint64_t revision,
                                           const std::string& name) {
  workspace::WorkspaceSnapshot snapshot;
  snapshot.revision = revision;
  snapshot.spaces.push_back(
      {workspace::SpaceId("11111111-1111-4111-8111-111111111111"),
       workspace::ProfileKey("aaaaaaaa-1111-4111-8111-111111111111"),
       name,
       "phosphor:house",
       {"#112233"},
       0.0,
       0,
       0.0,
       std::nullopt});
  return snapshot;
}

std::string ReadOrEmpty(const base::FilePath& path) {
  std::string contents;
  return base::ReadFileToString(path, &contents) ? contents : std::string();
}

TEST(SpaceRegistryTest, SavedCatalogIsVersionedReloadsAndCopiesItsBackup) {
  base::test::TaskEnvironment task_environment;
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const base::FilePath backup = SpaceRegistry::BackupPathFor(path);
  EXPECT_EQ(backup.BaseName().value(), "TangentSpaces.json.bak");

  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(path, {});
  registry->ProjectSnapshot(
      workspace::ProjectDurableCatalogSnapshot(NamedSnapshot(1, "First")));
  task_environment.RunUntilIdle();
  const std::string first = ReadOrEmpty(path);
  EXPECT_NE(first.find("\"schema_version\": 2"), std::string::npos);
  EXPECT_EQ(ReadOrEmpty(backup), first);

  registry->ProjectSnapshot(
      workspace::ProjectDurableCatalogSnapshot(NamedSnapshot(2, "Second")));
  task_environment.RunUntilIdle();
  EXPECT_NE(ReadOrEmpty(path), first);
  EXPECT_EQ(ReadOrEmpty(backup), ReadOrEmpty(path));

  std::unique_ptr<SpaceRegistry> reloaded =
      SpaceRegistry::CreateForTesting(path, {});
  SpaceRegistry::LoadedCatalog loaded =
      reloaded->TakeLoadedCatalogForHydration();
  ASSERT_EQ(loaded.outcome, SpaceRegistry::LoadOutcome::kLoaded);
  ASSERT_EQ(loaded.spaces.size(), 1u);
  EXPECT_EQ(loaded.spaces.front().name, "Second");
  EXPECT_FALSE(reloaded->recovered_from_backup());
}

TEST(SpaceRegistryTest, UnversionedCatalogIsAlsoAnOlderSchema) {
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  const auto path = dir.GetPath().AppendASCII("TangentSpaces.json");
  const std::string old = R"({"spaces":[]})";
  ASSERT_TRUE(base::WriteFile(path, old));
  auto registry = SpaceRegistry::CreateForTesting(path, {});
  EXPECT_TRUE(registry->older_schema());
  EXPECT_TRUE(registry->durable_authority_unestablished());
  EXPECT_EQ(ReadOrEmpty(path), old);
}

TEST(SpaceRegistryTest, CorruptPrimaryRecoversFromBackupAndKeepsTheBadBytes) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const std::string truncated = R"json({"schema_version":2,"spaces":[{"id":"1111)json";
  ASSERT_TRUE(base::WriteFile(path, truncated));
  ASSERT_TRUE(base::WriteFile(SpaceRegistry::BackupPathFor(path),
                              CurrentCatalog("Backup")));

  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(path, {});

  EXPECT_TRUE(registry->recovered_from_backup());
  SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  ASSERT_EQ(loaded.outcome, SpaceRegistry::LoadOutcome::kLoaded);
  ASSERT_EQ(loaded.spaces.size(), 1u);
  EXPECT_EQ(loaded.spaces.front().name, "Backup");
  EXPECT_EQ(ReadOrEmpty(path.AddExtensionASCII("corrupt")), truncated);
}

// The newest space is the one a backup a save behind would lose.
TEST(SpaceRegistryTest, CorruptPrimaryRecoversTheSpaceItsLastSaveAdded) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  workspace::WorkspaceSnapshot snapshot = NamedSnapshot(1, "First");
  std::string error;
  auto registry = SpaceRegistry::CreateForTesting(path, {});
  ASSERT_TRUE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  snapshot.revision = 2;
  snapshot.spaces.push_back(snapshot.spaces.front());
  snapshot.spaces.back().id =
      workspace::SpaceId("22222222-2222-4222-8222-222222222222");
  snapshot.spaces.back().name = "Newest";
  ASSERT_TRUE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  ASSERT_TRUE(base::WriteFile(path, "not json"));

  registry = SpaceRegistry::CreateForTesting(path, {});

  EXPECT_TRUE(registry->recovered_from_backup());
  const SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  ASSERT_EQ(loaded.spaces.size(), 2u);
  EXPECT_EQ(loaded.spaces.back().name, "Newest");
}

TEST(SpaceRegistryTest, RejectedSaveLeavesBothFilesOnTheLastCatalog) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  bool fail_primary = false;
  auto registry = SpaceRegistry::CreateForTesting(
      path, base::BindRepeating(
                [](const base::FilePath& primary, bool* fail_primary,
                   const base::FilePath& target, std::string_view contents) {
                  return !(*fail_primary && target == primary) &&
                         base::WriteFile(target, contents);
                },
                path, &fail_primary));
  std::string error;
  ASSERT_TRUE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(NamedSnapshot(1, "Kept")),
      &error));
  const std::string kept = ReadOrEmpty(path);

  fail_primary = true;
  EXPECT_FALSE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(NamedSnapshot(2, "Rejected")),
      &error));

  EXPECT_EQ(ReadOrEmpty(path), kept);
  EXPECT_EQ(ReadOrEmpty(SpaceRegistry::BackupPathFor(path)), kept);
}

TEST(SpaceRegistryTest, CorruptPrimaryAndBackupRefuseWithoutWritingAnything) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const base::FilePath backup = SpaceRegistry::BackupPathFor(path);
  ASSERT_TRUE(base::WriteFile(path, "not json"));
  ASSERT_TRUE(base::WriteFile(backup, "also not json"));
  size_t writes = 0;

  std::unique_ptr<SpaceRegistry> registry = SpaceRegistry::CreateForTesting(
      path, base::BindRepeating(
                [](size_t* writes, const base::FilePath&, std::string_view) {
                  ++*writes;
                  return true;
                },
                &writes));

  EXPECT_FALSE(registry->recovered_from_backup());
  EXPECT_EQ(registry->TakeLoadedCatalogForHydration().outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  EXPECT_EQ(writes, 0u);
  EXPECT_EQ(ReadOrEmpty(path), "not json");
  EXPECT_EQ(ReadOrEmpty(backup), "also not json");
}

TEST(SpaceRegistryTest, OlderSchemaIsPreservedEvenWithAReadableBackup) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const auto path = temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const auto backup = SpaceRegistry::BackupPathFor(path);
  const std::string old = R"({"schema_version":1,"spaces":[]})";
  const auto good = CurrentCatalog("Backup");
  ASSERT_TRUE(base::WriteFile(path, old));
  ASSERT_TRUE(base::WriteFile(backup, good));
  auto registry = SpaceRegistry::CreateForTesting(path, {});
  EXPECT_TRUE(registry->older_schema());
  EXPECT_TRUE(registry->durable_authority_unestablished());
  EXPECT_FALSE(registry->recovered_from_backup());
  std::string error;
  EXPECT_FALSE(registry->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(NamedSnapshot(1, "New")), &error));
  EXPECT_EQ(ReadOrEmpty(path), old);
  EXPECT_EQ(ReadOrEmpty(backup), good);
  EXPECT_FALSE(base::PathExists(path.AddExtensionASCII("corrupt")));
}

TEST(SpaceRegistryTest, NewerSchemaIsRefusedAndNeverFallsBackToBackup) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const std::string newer = R"json({"schema_version":3,"spaces":[]})json";
  ASSERT_TRUE(base::WriteFile(path, newer));
  ASSERT_TRUE(base::WriteFile(SpaceRegistry::BackupPathFor(path),
                              CurrentCatalog("Backup")));

  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(path, {});

  EXPECT_FALSE(registry->recovered_from_backup());
  EXPECT_EQ(registry->TakeLoadedCatalogForHydration().outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  EXPECT_EQ(ReadOrEmpty(path), newer);
  EXPECT_FALSE(base::PathExists(path.AddExtensionASCII("corrupt")));
}

TEST(SpaceRegistryTest, MalformedSchemaVersionIsACorruptCatalog) {
  for (const char* catalog : {R"json({"schema_version":"1","spaces":[]})json",
                              R"json({"schema_version":0,"spaces":[]})json",
                              R"json({"schema_version":1.5,"spaces":[]})json"}) {
    bool valid = true;
    SpaceRegistry::ParseCatalogForTesting(catalog, &valid);
    EXPECT_FALSE(valid) << catalog;
  }
}

TEST(SpaceRegistryTest, UnreadablePrimaryNeverFallsBackToBackup) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  // A directory exists but cannot be read as a file: a read failure, which
  // says nothing about whether the catalog is good.
  ASSERT_TRUE(base::CreateDirectory(path));
  ASSERT_TRUE(base::WriteFile(SpaceRegistry::BackupPathFor(path),
                              CurrentCatalog("Backup")));

  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(path, {});

  EXPECT_FALSE(registry->recovered_from_backup());
  EXPECT_EQ(registry->TakeLoadedCatalogForHydration().outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
}

TEST(SpaceRegistryTest, RecoveryIsRefusedWhenTheBadBytesCannotBePreserved) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  ASSERT_TRUE(base::WriteFile(path, "not json"));
  ASSERT_TRUE(base::WriteFile(SpaceRegistry::BackupPathFor(path),
                              CurrentCatalog("Backup")));

  std::unique_ptr<SpaceRegistry> registry = SpaceRegistry::CreateForTesting(
      path, base::BindRepeating(
                [](const base::FilePath&, std::string_view) { return false; }));

  EXPECT_FALSE(registry->recovered_from_backup());
  EXPECT_EQ(registry->TakeLoadedCatalogForHydration().outcome,
            SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
  EXPECT_EQ(ReadOrEmpty(path), "not json");
}

TEST(SpaceRegistryTest, UnchangedCatalogSkipsRedundantDurableWrites) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  const base::FilePath backup = SpaceRegistry::BackupPathFor(path);
  size_t writes = 0;
  auto counting_writer = base::BindRepeating(
      [](size_t* count, const base::FilePath& target,
         std::string_view contents) {
        ++*count;
        return base::WriteFile(target, contents);
      },
      &writes);

  workspace::WorkspaceSnapshot snapshot = NamedSnapshot(1, "Steady");
  std::string error;
  auto first = SpaceRegistry::CreateForTesting(path, counting_writer);
  ASSERT_TRUE(first->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  ASSERT_EQ(writes, 2u);

  // Fresh launch with identical catalog and intact backup performs zero writes.
  writes = 0;
  auto reloaded = SpaceRegistry::CreateForTesting(path, counting_writer);
  ASSERT_TRUE(reloaded->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  EXPECT_EQ(writes, 0u);

  // Missing backup must still trigger a durable repair write.
  ASSERT_TRUE(base::DeleteFile(backup));
  ASSERT_TRUE(reloaded->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  EXPECT_EQ(writes, 2u);

  // Any real mutation must still persist both primary and backup.
  snapshot.revision = 2;
  snapshot.spaces.front().name = "Renamed";
  ASSERT_TRUE(reloaded->PersistSnapshotNow(
      workspace::ProjectDurableCatalogSnapshot(snapshot), &error));
  EXPECT_EQ(writes, 4u);
}

}  // namespace
}  // namespace tangent
