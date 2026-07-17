// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_restore_plan.h"

#include <vector>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

TEST(WorkspaceRestorePlanTest, ExplicitLifecycleBeatsRecoveryPayloadPresence) {
  EXPECT_EQ(PlanTabMaterialization(RestoreTabLifecycle::kSavedUnloaded,
                                   /*has_saved_guid=*/true,
                                   /*has_navigation_recovery=*/true),
            false);
  EXPECT_EQ(PlanTabMaterialization(RestoreTabLifecycle::kLive,
                                   /*has_saved_guid=*/true,
                                   /*has_navigation_recovery=*/false),
            true);
  EXPECT_EQ(PlanTabMaterialization(RestoreTabLifecycle::kLegacyUnspecified,
                                   /*has_saved_guid=*/true,
                                   /*has_navigation_recovery=*/true),
            true);
  EXPECT_FALSE(PlanTabMaterialization(RestoreTabLifecycle::kSavedUnloaded,
                                      /*has_saved_guid=*/false,
                                      /*has_navigation_recovery=*/true));
  EXPECT_FALSE(PlanTabMaterialization(RestoreTabLifecycle::kClosed,
                                      /*has_saved_guid=*/false,
                                      /*has_navigation_recovery=*/true));
}

TEST(WorkspaceRestorePlanTest, PreservesFinalHostOrder) {
  const std::vector<RestoreSpaceRecord> spaces = {
      {"space-a", "Default", {"tab-2", "tab-1"}},
      {"space-b", "Default", {"tab-3"}},
      {"other", "Profile 1", {"foreign"}},
  };
  const std::vector<RestoreTabRecord> tabs = {
      {"tab-1", "Default", "space-a", true},
      {"tab-2", "Default", "space-a", true},
      {"tab-3", "Default", "space-b", true},
      {"unloaded", "Default", "space-a", false},
      {"foreign", "Profile 1", "other", true},
  };
  const auto plan = PlanProfileRestore("Default", spaces, tabs);
  ASSERT_TRUE(plan);
  EXPECT_EQ(*plan, (std::vector<RestorePlacement>{{"space-a", "tab-2"},
                                                  {"space-a", "tab-1"},
                                                  {"space-b", "tab-3"}}));
}

TEST(WorkspaceRestorePlanTest, PlansNativeGroupsSplitsOpenersAndSelection) {
  NativeRestoreSpaceRecord space{
      .tabs = {{"pinned-a", true, "pinned-group", ""},
               {"pinned-b", true, "pinned-group", "pinned-a"},
               {"today-a", false, "today-group", ""},
               {"today-b", false, "today-group", "today-a"}},
      .groups = {{"pinned-group"}, {"today-group"}},
      .splits = {{"pinned-a", "pinned-b"}, {"today-a", "today-b"}},
      .active_tab_id = "today-b"};
  const std::optional<NativeRestorePlan> plan = PlanNativeRestore(space);
  ASSERT_TRUE(plan);
  EXPECT_EQ(plan->groups,
            (std::vector<NativeRestoreGroupPlacement>{
                {"pinned-group", {0, 1}}, {"today-group", {2, 3}}}));
  EXPECT_EQ(plan->splits,
            (std::vector<NativeRestoreSplitPlacement>{{0, 1}, {2, 3}}));
  EXPECT_EQ(plan->openers,
            (std::vector<NativeRestoreOpenerPlacement>{{1, 0}, {3, 2}}));
  EXPECT_EQ(plan->active_index, 3);
}

TEST(WorkspaceRestorePlanTest, RejectsInvalidNativeRelationships) {
  NativeRestoreSpaceRecord valid{
      .tabs = {{"a", true, "group", ""}, {"b", true, "group", "a"}},
      .groups = {{"group"}},
      .splits = {{"a", "b"}},
      .active_tab_id = "b"};
  ASSERT_TRUE(PlanNativeRestore(valid));

  NativeRestoreSpaceRecord pinned_after_today = valid;
  pinned_after_today.tabs = {{"a", false, "", ""}, {"b", true, "", ""}};
  pinned_after_today.groups.clear();
  pinned_after_today.splits.clear();
  EXPECT_FALSE(PlanNativeRestore(pinned_after_today));

  NativeRestoreSpaceRecord noncontiguous_group = valid;
  noncontiguous_group.tabs = {{"a", false, "group", ""},
                              {"x", false, "", ""},
                              {"b", false, "group", ""}};
  noncontiguous_group.splits.clear();
  EXPECT_FALSE(PlanNativeRestore(noncontiguous_group));

  NativeRestoreSpaceRecord mismatched_split = valid;
  mismatched_split.tabs[1].group_id.clear();
  EXPECT_FALSE(PlanNativeRestore(mismatched_split));

  NativeRestoreSpaceRecord duplicate_split = valid;
  duplicate_split.splits.push_back({"a", "b"});
  EXPECT_FALSE(PlanNativeRestore(duplicate_split));

  NativeRestoreSpaceRecord opener_cycle = valid;
  opener_cycle.tabs[0].opener_tab_id = "b";
  EXPECT_FALSE(PlanNativeRestore(opener_cycle));

  NativeRestoreSpaceRecord missing_active = valid;
  missing_active.active_tab_id = "missing";
  EXPECT_FALSE(PlanNativeRestore(missing_active));
}

TEST(WorkspaceRestorePlanTest, RejectsMissingAndDuplicatePlacement) {
  const std::vector<RestoreTabRecord> tabs = {
      {"tab-1", "Default", "space-a"},
      {"tab-2", "Default", "space-a"},
  };
  EXPECT_FALSE(
      PlanProfileRestore("Default", {{"space-a", "Default", {"tab-1"}}}, tabs));
  EXPECT_FALSE(PlanProfileRestore("Default",
                                  {{"space-a", "Default", {"tab-1", "tab-1"}}},
                                  {{"tab-1", "Default", "space-a"}}));
}

TEST(WorkspaceRestorePlanTest, RejectsCrossSpaceAndDuplicateIdentity) {
  EXPECT_FALSE(PlanProfileRestore("Default",
                                  {{"space-a", "Default", {"tab-1"}}},
                                  {{"tab-1", "Default", "space-b"}}));
  EXPECT_FALSE(PlanProfileRestore(
      "Default", {{"space-a", "Default", {"tab-1"}}},
      {{"tab-1", "Default", "space-a"}, {"tab-1", "Default", "space-a"}}));
  EXPECT_FALSE(PlanProfileRestore(
      "Default", {{"space-a", "Default", {}}, {"space-a", "Default", {}}}, {}));
}

} // namespace
} // namespace tangent::workspace
