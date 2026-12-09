// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/import/tangent_import_coordinator.h"
#include "tangent/browser/import/tangent_onboarding_service.h"

#include "base/command_line.h"
#include "components/prefs/testing_pref_service.h"
#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {

TEST(TangentOnboardingServiceTest, PrefGateAndCommandLineOverrides) {
  TestingPrefServiceSimple local_state;
  RegisterOnboardingLocalStatePrefs(local_state.registry());

  base::CommandLine normal_cmd(base::CommandLine::NO_PROGRAM);
  EXPECT_FALSE(IsOnboardingCompleted(&local_state));
  EXPECT_TRUE(ShouldPresentOnboarding(&local_state, normal_cmd));

  base::CommandLine skip_cmd(base::CommandLine::NO_PROGRAM);
  skip_cmd.AppendSwitch(kSkipOnboardingSwitch);
  EXPECT_FALSE(ShouldPresentOnboarding(&local_state, skip_cmd));

  MarkOnboardingCompleted(&local_state, /*skipped=*/false);
  EXPECT_TRUE(IsOnboardingCompleted(&local_state));
  EXPECT_FALSE(ShouldPresentOnboarding(&local_state, normal_cmd));
}

TEST(TangentImportCoordinatorTest, ValidatesWireMigrationPlanStrictly) {
  constexpr char kValidJson[] = R"json({
    "targets": [
      {
        "id": "tangent-profile-1",
        "name": "Personal",
        "is_existing": false,
        "primary_session_source_id": "arc:Default",
        "sources": [
          {
            "source_id": "arc:Default",
            "browser": "arc",
            "profile_dir_name": "Default",
            "profile_path": "/Users/test/Library/Application Support/Arc/User Data/Default",
            "categories": {
              "spaces": true,
              "bookmarks": true,
              "history": true,
              "logins": true,
              "sessions": true
            }
          }
        ]
      }
    ]
  })json";

  auto plan = ParseMigrationPlanJson(kValidJson);
  ASSERT_TRUE(plan.has_value());
  ASSERT_EQ(plan->targets.size(), 1u);
  EXPECT_EQ(plan->targets[0].name, "Personal");
  ASSERT_EQ(plan->targets[0].sources.size(), 1u);
  EXPECT_EQ(plan->targets[0].sources[0].browser, ImportBrowserKind::kArc);

  // Rejects parent-directory traversal paths.
  constexpr char kTraversalJson[] = R"json({
    "targets": [
      {
        "id": "t1",
        "name": "Personal",
        "is_existing": false,
        "sources": [
          {
            "source_id": "chrome:Default",
            "browser": "chrome",
            "profile_dir_name": "Default",
            "profile_path": "/Users/test/../etc/passwd",
            "categories": { "bookmarks": true }
          }
        ]
      }
    ]
  })json";
  EXPECT_FALSE(ParseMigrationPlanJson(kTraversalJson).has_value());
}

TEST(TangentImportCoordinatorTest, ChromiumBookmarksFeedPlanBookmarkImport) {
  constexpr char kBookmarksJson[] = R"json({
    "roots": {
      "bookmark_bar": {
        "name": "Bookmarks Bar",
        "type": "folder",
        "children": [
          { "name": "Tangent", "type": "url", "url": "https://tangent.browser/" },
          { "name": "Bad", "type": "url", "url": "javascript:alert(1)" },
          {
            "name": "Design",
            "type": "folder",
            "children": [
              { "name": "Spec", "type": "url", "url": "https://example.com/spec" }
            ]
          }
        ]
      }
    }
  })json";

  const auto entries = ParseChromiumBookmarksJson(kBookmarksJson);
  ASSERT_EQ(entries.size(), 2u);

  const TangentBookmarkImportPlan import_plan = PlanBookmarkImport(entries);
  EXPECT_EQ(import_plan.dropped, 0u);
  // 1 top-level URL + 1 folder ("Design") + 1 nested URL = 3 visible rows.
  EXPECT_EQ(import_plan.visible.size(), 3u);
}

TEST(TangentImportCoordinatorTest, ExtractsArcSpacesAndFavoritesPerProfile) {
  constexpr char kArcSidebar[] = R"json({
    "sidebar": {
      "containers": [
        { "global": {} },
        {
          "topAppsContainerIDs": [ { "default": true }, "top-def" ],
          "spaces": [
            "sp-1", {
              "id": "sp-1",
              "title": "Atelier",
              "profile": { "default": true },
              "containerIDs": [ "pinned", "c-1" ]
            }
          ],
          "items": [
            "it-1", {
              "id": "it-1",
              "parentID": "c-1",
              "title": "Studio",
              "data": { "tab": { "savedURL": "https://studio.example/" } }
            },
            "it-2", {
              "id": "it-2",
              "parentID": "top-def",
              "title": "Mail",
              "data": { "tab": { "savedURL": "https://mail.example/" } }
            }
          ]
        }
      ]
    }
  })json";

  const auto extract = ParseArcSidebarSpacesJson(kArcSidebar, "Default");
  ASSERT_EQ(extract.spaces.size(), 1u);
  EXPECT_EQ(extract.spaces[0].title, "Atelier");
  ASSERT_EQ(extract.spaces[0].saved_entries.size(), 1u);
  EXPECT_EQ(extract.spaces[0].saved_entries[0].url, GURL("https://studio.example/"));
  ASSERT_EQ(extract.favorites.size(), 1u);
  EXPECT_EQ(extract.favorites[0].url, GURL("https://mail.example/"));
}

}  // namespace tangent
