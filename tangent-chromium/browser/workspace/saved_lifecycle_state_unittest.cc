// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/saved_lifecycle_state.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <random>
#include <set>
#include <string>
#include <vector>

#include "testing/gtest/include/gtest/gtest.h"

extern "C" int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size);

namespace tangent::workspace {
namespace {

void ExpectValid(const SavedLifecycleState &state) {
  std::string error;
  EXPECT_TRUE(state.Validate(&error)) << error;

  std::set<std::string> saved_tab_ids;
  for (const auto &[saved_id, row] : state.rows()) {
    EXPECT_EQ(saved_id, row.saved_id);
    EXPECT_TRUE(saved_tab_ids.insert(row.tab_id).second);
    const bool independently_loaded =
        std::ranges::find(state.host_order(), row.tab_id) !=
        state.host_order().end();
    EXPECT_EQ(state.IsLoaded(saved_id), independently_loaded);
    if (!independently_loaded) {
      EXPECT_EQ(state.IsFavorite(saved_id),
                row.unloaded_favorite.value_or(false));
    } else {
      EXPECT_EQ(state.IsFavorite(saved_id), state.IsHostPinned(row.tab_id));
      EXPECT_FALSE(row.unloaded_favorite.has_value());
    }
  }

  std::vector<std::string> independent_today;
  for (const std::string &tab_id : state.host_order()) {
    if (!saved_tab_ids.contains(tab_id)) {
      independent_today.push_back(tab_id);
    }
  }
  EXPECT_EQ(state.TodayProjection(), independent_today);
}

TEST(SavedLifecycleStateTest,
     TwoSavedRowsNeverDuplicateIntoTodayAndUnloadCleanly) {
  SavedLifecycleState state;
  ASSERT_TRUE(state.AddRow("saved-example", "tab-example"));
  ASSERT_TRUE(state.AddRow("saved-iana", "tab-iana"));

  ASSERT_TRUE(state.Materialize("saved-example"));
  ASSERT_TRUE(state.Materialize("saved-iana"));
  EXPECT_TRUE(state.TodayProjection().empty());
  ASSERT_EQ(state.active_tab(), std::optional<std::string>("tab-iana"));

  ASSERT_TRUE(state.BeginUnload("saved-iana"));
  ASSERT_TRUE(state.FinishUnload("tab-iana", true));
  EXPECT_EQ(state.active_tab(), std::optional<std::string>("tab-example"));
  ASSERT_TRUE(state.BeginUnload("saved-example"));
  ASSERT_TRUE(state.FinishUnload("tab-example", true));

  EXPECT_TRUE(state.host_order().empty());
  EXPECT_FALSE(state.active_tab().has_value());
  EXPECT_FALSE(state.IsLoaded("saved-example"));
  EXPECT_FALSE(state.IsLoaded("saved-iana"));
  EXPECT_TRUE(state.TodayProjection().empty());
  ExpectValid(state);
}

TEST(SavedLifecycleStateTest, BeforeUnloadCancellationChangesNothingCommitted) {
  SavedLifecycleState state;
  ASSERT_TRUE(state.AddRow("saved", "tab"));
  ASSERT_TRUE(state.Materialize("saved"));
  ASSERT_TRUE(state.SetFavorite("saved", true));
  ASSERT_TRUE(state.BeginUnload("saved"));
  EXPECT_TRUE(state.HasPendingUnload("tab"));

  ASSERT_TRUE(state.FinishUnload("tab", false));
  EXPECT_FALSE(state.HasPendingUnload("tab"));
  EXPECT_TRUE(state.IsLoaded("saved"));
  EXPECT_TRUE(state.IsFavorite("saved"));
  EXPECT_EQ(state.active_tab(), std::optional<std::string>("tab"));
  EXPECT_TRUE(state.TodayProjection().empty());
  ExpectValid(state);
}

TEST(SavedLifecycleStateTest, FavoriteAuthorityMovesOnlyAtLifecycleCommit) {
  SavedLifecycleState state;
  ASSERT_TRUE(state.AddRow("saved", "tab"));
  ASSERT_TRUE(state.SetFavorite("saved", false));
  ASSERT_TRUE(state.rows().at("saved").unloaded_favorite.has_value());
  EXPECT_FALSE(*state.rows().at("saved").unloaded_favorite);

  ASSERT_TRUE(state.Materialize("saved"));
  EXPECT_FALSE(state.rows().at("saved").unloaded_favorite.has_value());
  EXPECT_FALSE(state.IsHostPinned("tab"));
  ASSERT_TRUE(state.SetFavorite("saved", true));
  EXPECT_TRUE(state.IsHostPinned("tab"));

  ASSERT_TRUE(state.BeginUnload("saved"));
  EXPECT_FALSE(state.rows().at("saved").unloaded_favorite.has_value());
  ASSERT_TRUE(state.FinishUnload("tab", true));
  ASSERT_EQ(state.rows().at("saved").unloaded_favorite,
            std::optional<bool>(true));
  EXPECT_TRUE(state.IsFavorite("saved"));
  ExpectValid(state);
}

TEST(SavedLifecycleStateTest,
     UnsaveAndRemoteGroupDeletionLeaveLoadedTabsOrdinary) {
  SavedLifecycleState state;
  ASSERT_TRUE(state.AddRow("saved-live", "live"));
  ASSERT_TRUE(state.AddRow("saved-unloaded", "unloaded"));
  ASSERT_TRUE(state.Materialize("saved-live"));

  ASSERT_TRUE(state.RemoveRow("saved-unloaded"));
  ASSERT_TRUE(state.RemoveRow("saved-live"));
  EXPECT_EQ(state.TodayProjection(), std::vector<std::string>({"live"}));
  EXPECT_EQ(state.host_order(), std::vector<std::string>({"live"}));

  ASSERT_TRUE(state.AddRow("saved-a", "a"));
  ASSERT_TRUE(state.AddRow("saved-b", "b"));
  ASSERT_TRUE(state.Materialize("saved-a"));
  ASSERT_TRUE(state.Materialize("saved-b"));
  state.RemoveGroup();
  EXPECT_TRUE(state.rows().empty());
  EXPECT_EQ(state.TodayProjection(),
            std::vector<std::string>({"live", "a", "b"}));
  ExpectValid(state);
}

TEST(SavedLifecycleStateTest,
     IdentityCollisionsAndInvalidTransitionsFailClosed) {
  SavedLifecycleState state;
  ASSERT_TRUE(state.AddRow("saved-a", "tab-a"));
  EXPECT_FALSE(state.AddRow("saved-a", "tab-b"));
  EXPECT_FALSE(state.AddRow("saved-b", "tab-a"));
  EXPECT_FALSE(state.AddOrdinaryTab("tab-a"));
  EXPECT_FALSE(state.Materialize("missing"));
  EXPECT_FALSE(state.BeginUnload("saved-a"));
  EXPECT_FALSE(state.FinishUnload("tab-a", true));

  ASSERT_TRUE(state.AddOrdinaryTab("ordinary", true));
  EXPECT_FALSE(state.AddRow("saved-ordinary", "ordinary"));
  EXPECT_FALSE(state.CloseOrdinaryTab("missing"));
  EXPECT_TRUE(state.CloseOrdinaryTab("ordinary"));
  ExpectValid(state);
}

TEST(SavedLifecycleStateTest, DeterministicRandomizedLifecycleStress) {
  constexpr int kSeeds = 100;
  constexpr int kOperationsPerSeed = 2000;
  for (int seed = 0; seed < kSeeds; ++seed) {
    std::minstd_rand random(seed + 1);
    SavedLifecycleState state;
    for (int operation = 0; operation < kOperationsPerSeed; ++operation) {
      const int opcode = random() % 10;
      const int a = random() % 12;
      const std::string saved = "saved-" + std::to_string(a);
      const std::string tab = "tab-" + std::to_string(a);
      switch (opcode) {
      case 0:
        state.AddRow(saved, tab);
        break;
      case 1:
        state.Materialize(saved);
        break;
      case 2:
        state.SetFavorite(saved, (random() & 1) != 0);
        break;
      case 3:
        state.BeginUnload(saved);
        break;
      case 4:
        state.FinishUnload(tab, (random() & 1) != 0);
        break;
      case 5:
        state.RemoveRow(saved);
        break;
      case 6:
        state.AddOrdinaryTab(tab, (random() & 1) != 0);
        break;
      case 7:
        state.CloseOrdinaryTab(tab);
        break;
      case 8:
        state.Activate(tab);
        break;
      case 9:
        state.RemoveGroup();
        break;
      }
      SCOPED_TRACE(testing::Message()
                   << "seed=" << seed << " operation=" << operation);
      ExpectValid(state);
    }
  }
}

TEST(SavedLifecycleStateTest, FuzzerEntryPointAcceptsGeneratedByteSequences) {
  std::minstd_rand random(0x51A7ED);
  for (int input = 0; input < 1000; ++input) {
    std::array<uint8_t, 256> bytes;
    for (uint8_t &byte : bytes) {
      byte = static_cast<uint8_t>(random());
    }
    EXPECT_EQ(LLVMFuzzerTestOneInput(bytes.data(), bytes.size()), 0);
  }
}

} // namespace
} // namespace tangent::workspace
