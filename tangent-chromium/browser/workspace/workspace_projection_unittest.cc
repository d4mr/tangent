// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_projection.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

TEST(WorkspaceProjectionTest, SavedMaterializationIsNotDuplicatedIntoToday) {
  std::optional<TodayProjection> projection = ProjectTodayTabs(
      {"today-a", "saved-live", "today-b"}, {"saved-live"}, "saved-live");
  ASSERT_TRUE(projection);
  EXPECT_EQ(projection->ordered_tab_ids,
            (std::vector<std::string>{"today-a", "today-b"}));
  EXPECT_FALSE(projection->active_tab_id.has_value());
}

TEST(WorkspaceProjectionTest, HostOrderAndTodaySelectionArePreserved) {
  std::optional<TodayProjection> projection =
      ProjectTodayTabs({"a", "b", "c"}, {}, "b");
  ASSERT_TRUE(projection);
  EXPECT_EQ(projection->ordered_tab_ids,
            (std::vector<std::string>{"a", "b", "c"}));
  EXPECT_EQ(projection->active_tab_id, "b");
}

TEST(WorkspaceProjectionTest, InvalidAuthorityInputFailsClosed) {
  EXPECT_FALSE(ProjectTodayTabs({"a", "a"}, {}, "a"));
  EXPECT_FALSE(ProjectTodayTabs({"a"}, {}, "missing"));
  EXPECT_FALSE(ProjectTodayTabs({""}, {}, std::nullopt));
}

TEST(WorkspaceProjectionTest, SavedSelectionIsExclusiveAndClearsAtEmpty) {
  auto loaded = ProjectSavedMaterializations(
      {"live-a", "live-b"},
      {{"saved-a", "live-a"}, {"saved-b", "live-b"}}, "live-b");
  ASSERT_TRUE(loaded);
  EXPECT_FALSE((*loaded)[0].is_active);
  EXPECT_TRUE((*loaded)[1].is_active);

  auto empty = ProjectSavedMaterializations(
      {}, {{"saved-a", std::nullopt}, {"saved-b", std::nullopt}},
      std::nullopt);
  ASSERT_TRUE(empty);
  EXPECT_FALSE((*empty)[0].is_loaded);
  EXPECT_FALSE((*empty)[0].is_active);
  EXPECT_FALSE((*empty)[1].is_loaded);
  EXPECT_FALSE((*empty)[1].is_active);
}

TEST(WorkspaceProjectionTest, SavedRowsCannotShareOneMaterialization) {
  EXPECT_FALSE(ProjectSavedMaterializations(
      {"live"}, {{"saved-a", "live"}, {"saved-b", "live"}}, "live"));
  EXPECT_FALSE(ProjectSavedMaterializations(
      {"live"}, {{"saved-a", "missing"}}, "live"));
  EXPECT_FALSE(ProjectSavedMaterializations(
      {"live"}, {{"saved-a", "live"}, {"saved-a", std::nullopt}},
      "live"));
}

}  // namespace
}  // namespace tangent::workspace
