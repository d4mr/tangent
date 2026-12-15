// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_state.h"

#include <cstdint>
#include <random>
#include <string>
#include <utility>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

SpaceId Space(int value) {
  return SpaceId("space-" + std::to_string(value));
}

ViewportId Viewport(int value) {
  return ViewportId("viewport-" + std::to_string(value));
}

ProfileKey Profile(int value) {
  return ProfileKey("ca000000-0000-4000-8000-00000000000" + std::to_string(value));
}

DisplayedTab SpaceTab(const std::string& id) {
  return DisplayedTab{TabId(id), /*is_favorite=*/false};
}

DisplayedTab Favorite(const std::string& id) {
  return DisplayedTab{TabId(id), /*is_favorite=*/true};
}

DisplayedSplit Split(const std::string& split_id,
                     DisplayedTab first,
                     DisplayedTab second,
                     int active_pane = 0) {
  return DisplayedSplit{
      TabId(split_id), {std::move(first), std::move(second)}, active_pane};
}

SpaceSeed Seed(int value,
               int profile,
               std::string name,
               std::string icon = {}) {
  return SpaceSeed{Space(value),
                   Profile(profile),
                   std::move(name),
                   std::move(icon),
                   {"#112233", "#445566"},
                   0.25,
                   1,
                   0.4};
}

void ExpectValid(const WorkspaceState& state) {
  std::string error;
  EXPECT_TRUE(state.CheckInvariants(&error)) << error;
}

// The production rebind commit with the complete affected set it requires.
Status Rebind(WorkspaceState& state,
              const SpaceId& space,
              ProfileKey profile) {
  std::vector<ViewportId> affected;
  for (const ViewportRecord& viewport : state.Snapshot().viewports) {
    if (viewport.committed_space_id == space ||
        (viewport.pending && viewport.pending->token.target_space_id == space)) {
      affected.push_back(viewport.id);
    }
  }
  return state.CommitRebindSpaceProfile(space, std::move(profile),
                                        std::nullopt, affected, {});
}

SelectionToken BeginAndReady(WorkspaceState& state,
                             const ViewportId& viewport,
                             const SpaceId& space) {
  BeginSelectionResult begin = state.BeginSelection(viewport, space);
  EXPECT_EQ(begin.status, Status::kOk);
  EXPECT_TRUE(begin.token.has_value());
  SelectionToken token = *begin.token;
  EXPECT_EQ(state.AdvanceSelection(token, SelectionStage::kEnsuringHost),
            Status::kOk);
  EXPECT_EQ(state.AdvanceSelection(token, SelectionStage::kReadyToAttach),
            Status::kOk);
  return token;
}

TEST(WorkspaceStateTest, InitializeCatalogIsAtomicOrderedAndOneShot) {
  WorkspaceState state;
  std::vector<SpaceSeed> seeds;
  seeds.push_back(Seed(2, 1, "Second", "two"));
  seeds.push_back(Seed(1, 2, "First", "one"));

  EXPECT_EQ(state.InitializeCatalog(seeds), Status::kOk);
  EXPECT_EQ(state.revision(), 1u);
  const WorkspaceSnapshot snapshot = state.Snapshot();
  ASSERT_EQ(snapshot.spaces.size(), 2u);
  EXPECT_EQ(snapshot.spaces[0].id, Space(2));
  EXPECT_EQ(snapshot.spaces[1].id, Space(1));
  EXPECT_EQ(snapshot.spaces[0].name, "Second");
  EXPECT_EQ(snapshot.spaces[0].icon, "two");
  EXPECT_EQ(snapshot.spaces[0].theme_colors,
            (std::vector<std::string>{"#112233", "#445566"}));
  EXPECT_EQ(snapshot.spaces[0].theme_grain, 0.25);
  EXPECT_EQ(snapshot.spaces[0].theme_appearance, 1);
  EXPECT_EQ(snapshot.spaces[0].theme_translucency, 0.4);
  EXPECT_FALSE(snapshot.spaces[0].host.has_value());

  EXPECT_EQ(state.InitializeCatalog({}), Status::kAlreadyExists);
  EXPECT_EQ(state.revision(), 1u);
  EXPECT_EQ(state.Snapshot(), snapshot);
  ExpectValid(state);

  WorkspaceState duplicate_ids;
  EXPECT_EQ(
      duplicate_ids.InitializeCatalog(
          {Seed(1, 1, "A"), Seed(1, 2, "duplicate")}),
      Status::kAlreadyExists);
  EXPECT_TRUE(duplicate_ids.Snapshot().spaces.empty());
  EXPECT_EQ(duplicate_ids.revision(), 0u);
  ExpectValid(duplicate_ids);
  EXPECT_EQ(duplicate_ids.InitializeCatalog({Seed(1, 1, "valid retry")}),
            Status::kOk)
      << "duplicate ids must not consume the one-shot initialization";
  EXPECT_EQ(duplicate_ids.revision(), 1u);
  ASSERT_EQ(duplicate_ids.Snapshot().spaces.size(), 1u);
  ExpectValid(duplicate_ids);
}

TEST(WorkspaceStateTest, InitializeCatalogAcceptsEmptyCatalog) {
  WorkspaceState state;

  EXPECT_EQ(state.InitializeCatalog({}), Status::kOk);
  EXPECT_EQ(state.revision(), 1u);
  EXPECT_TRUE(state.Snapshot().spaces.empty());
  ExpectValid(state);

  EXPECT_EQ(state.InitializeCatalog({}), Status::kAlreadyExists);
  EXPECT_EQ(state.revision(), 1u);
  EXPECT_TRUE(state.Snapshot().spaces.empty());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, CatalogMutationsPreserveExplicitRailOrder) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog(
                {Seed(3, 1, "Three"), Seed(1, 1, "One"), Seed(2, 1, "Two")}),
            Status::kOk);

  EXPECT_EQ(state.RenameSpace(Space(1), "Renamed"), Status::kOk);
  EXPECT_EQ(state.SetSpaceIcon(Space(1), "icon"), Status::kOk);
  EXPECT_EQ(state.SetSpaceTheme(Space(1), {"#abcdef"}, 0.75, 0, 0.8),
            Status::kOk);
  EXPECT_EQ(state.ReorderSpace(Space(2), 0), Status::kOk);

  const WorkspaceSnapshot snapshot = state.Snapshot();
  ASSERT_EQ(snapshot.spaces.size(), 3u);
  EXPECT_EQ(snapshot.spaces[0].id, Space(2));
  EXPECT_EQ(snapshot.spaces[1].id, Space(3));
  EXPECT_EQ(snapshot.spaces[2].id, Space(1));
  EXPECT_EQ(snapshot.spaces[2].name, "Renamed");
  EXPECT_EQ(snapshot.spaces[2].icon, "icon");
  EXPECT_EQ(snapshot.spaces[2].theme_colors,
            (std::vector<std::string>{"#abcdef"}));
  EXPECT_EQ(snapshot.spaces[2].theme_grain, 0.75);
  EXPECT_EQ(snapshot.spaces[2].theme_appearance, 0);
  EXPECT_EQ(snapshot.spaces[2].theme_translucency, 0.8);

  const uint64_t revision = state.revision();
  EXPECT_EQ(state.ReorderSpace(Space(2), 0), Status::kOk);
  EXPECT_EQ(state.RenameSpace(Space(1), "Renamed"), Status::kOk);
  EXPECT_EQ(state.revision(), revision);
  EXPECT_EQ(state.ReorderSpace(Space(2), 3), Status::kInvalidArgument);
  EXPECT_EQ(state.ReorderSpace(Space(9), 0), Status::kNotFound);
  ExpectValid(state);
}

namespace {

std::vector<SpaceId> SpaceOrder(const WorkspaceState& state) {
  std::vector<SpaceId> order;
  for (const auto& space : state.Snapshot().spaces) {
    order.push_back(space.id);
  }
  return order;
}

}  // namespace

TEST(WorkspaceStateTest, ReorderSpaceBeforeLandsInFrontOfItsAnchor) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog(
                {Seed(1, 1, "One"), Seed(2, 1, "Two"), Seed(3, 1, "Three")}),
            Status::kOk);

  EXPECT_EQ(state.ReorderSpaceBefore(Space(3), Space(1)), Status::kOk);
  EXPECT_EQ(SpaceOrder(state),
            (std::vector<SpaceId>{Space(3), Space(1), Space(2)}));
  EXPECT_EQ(state.ReorderSpaceBefore(Space(3), std::nullopt), Status::kOk);
  EXPECT_EQ(SpaceOrder(state),
            (std::vector<SpaceId>{Space(1), Space(2), Space(3)}));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ReorderSpaceBeforeRefusesAVanishedAnchor) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog({Seed(1, 1, "One"), Seed(2, 1, "Two")}),
            Status::kOk);
  const uint64_t revision = state.revision();

  EXPECT_EQ(state.ReorderSpaceBefore(Space(2), Space(9)), Status::kNotFound);
  EXPECT_EQ(state.ReorderSpaceBefore(Space(9), Space(1)), Status::kNotFound);
  EXPECT_EQ(SpaceOrder(state), (std::vector<SpaceId>{Space(1), Space(2)}));
  EXPECT_EQ(state.revision(), revision);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ReorderSpaceBeforeThatChangesNothingKeepsRevision) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog({Seed(1, 1, "One"), Seed(2, 1, "Two")}),
            Status::kOk);
  const uint64_t revision = state.revision();

  EXPECT_EQ(state.ReorderSpaceBefore(Space(1), Space(1)), Status::kOk);
  EXPECT_EQ(state.ReorderSpaceBefore(Space(1), Space(2)), Status::kOk);
  EXPECT_EQ(state.ReorderSpaceBefore(Space(2), std::nullopt), Status::kOk);
  EXPECT_EQ(state.revision(), revision);
}

TEST(WorkspaceStateTest, SpaceMoveAnchorsStepOnePlaceAndStopAtTheEnds) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog(
                {Seed(1, 1, "One"), Seed(2, 1, "Two"), Seed(3, 1, "Three")}),
            Status::kOk);

  EXPECT_FALSE(state.SpaceMoveLeftAnchor(Space(1)));
  EXPECT_FALSE(state.SpaceMoveRightAnchor(Space(3)));
  EXPECT_FALSE(state.SpaceMoveLeftAnchor(Space(9)));

  const auto left = state.SpaceMoveLeftAnchor(Space(2));
  ASSERT_TRUE(left);
  EXPECT_EQ(left->before, Space(1));
  const auto right = state.SpaceMoveRightAnchor(Space(1));
  ASSERT_TRUE(right);
  EXPECT_EQ(right->before, Space(3));
  // One place right of the second-to-last space is the end.
  const auto to_end = state.SpaceMoveRightAnchor(Space(2));
  ASSERT_TRUE(to_end);
  EXPECT_EQ(to_end->before, std::nullopt);

  ASSERT_EQ(state.ReorderSpaceBefore(Space(2), to_end->before), Status::kOk);
  EXPECT_EQ(SpaceOrder(state),
            (std::vector<SpaceId>{Space(1), Space(3), Space(2)}));
}

TEST(WorkspaceStateTest, InvalidThemeShapesAreRejectedWithoutMutation) {
  const auto expect_initialize_rejected = [](SpaceSeed seed) {
    WorkspaceState candidate;
    EXPECT_EQ(candidate.InitializeCatalog({std::move(seed)}),
              Status::kInvalidArgument);
    EXPECT_TRUE(candidate.Snapshot().spaces.empty());
    EXPECT_EQ(candidate.revision(), 0u);
  };
  const auto expect_mutation_rejected =
      [](std::vector<std::string> colors, double grain, int appearance,
         double translucency) {
        WorkspaceState candidate;
        EXPECT_EQ(candidate.InitializeCatalog({Seed(1, 1, "One")}),
                  Status::kOk);
        const WorkspaceSnapshot before = candidate.Snapshot();
        EXPECT_EQ(candidate.SetSpaceTheme(Space(1), std::move(colors), grain,
                                          appearance, translucency),
                  Status::kInvalidArgument);
        EXPECT_EQ(candidate.Snapshot(), before);
      };

  SpaceSeed too_many = Seed(1, 1, "Too many");
  too_many.theme_colors = {"#112233", "#223344", "#334455", "#445566"};
  expect_initialize_rejected(std::move(too_many));
  SpaceSeed noncanonical = Seed(1, 1, "Uppercase");
  noncanonical.theme_colors = {"#AABBCC"};
  expect_initialize_rejected(std::move(noncanonical));
  SpaceSeed bad_grain = Seed(1, 1, "Bad grain");
  bad_grain.theme_grain = 2.0;
  expect_initialize_rejected(std::move(bad_grain));
  SpaceSeed bad_appearance = Seed(1, 1, "Bad appearance");
  bad_appearance.theme_appearance = 2;
  expect_initialize_rejected(std::move(bad_appearance));
  SpaceSeed bad_translucency = Seed(1, 1, "Bad translucency");
  bad_translucency.theme_translucency = 2.0;
  expect_initialize_rejected(std::move(bad_translucency));

  expect_mutation_rejected(
      {"#112233", "#223344", "#334455", "#445566"}, 0.5, 0, 0.5);
  expect_mutation_rejected({"#AABBCC"}, 0.5, 0, 0.5);
  expect_mutation_rejected({"#112233"}, 2.0, 0, 0.5);
  expect_mutation_rejected({"#112233"}, 0.5, 2, 0.5);
  expect_mutation_rejected({"#112233"}, 0.5, 0, 2.0);
}

TEST(WorkspaceStateTest, AddSpaceRequiresProfileExistenceReceipt) {
  WorkspaceState state;
  EXPECT_EQ(state.AddSpaceForTesting(Seed(1, 1, "Rejected"),
                           /*profile_exists=*/false),
            Status::kInvalidArgument);
  EXPECT_TRUE(state.Snapshot().spaces.empty());
  EXPECT_EQ(state.revision(), 0u);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DetachedSpaceCommitsWithoutAViewportOrHost) {
  WorkspaceState state;
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  const uint64_t before = state.revision();
  const SpaceSeed seed = Seed(1, 2, "Claude", "phosphor:robot");

  EXPECT_EQ(state.CreateDetachedSpace(seed, /*profile_exists=*/false),
            Status::kInvalidArgument);
  EXPECT_EQ(state.CreateDetachedSpace(Seed(1, 2, ""), /*profile_exists=*/true),
            Status::kInvalidArgument);
  EXPECT_EQ(state.revision(), before);
  ASSERT_EQ(state.CreateDetachedSpace(seed, /*profile_exists=*/true),
            Status::kOk);
  EXPECT_EQ(state.revision(), before + 1);
  EXPECT_EQ(state.CreateDetachedSpace(seed, /*profile_exists=*/true),
            Status::kAlreadyExists);

  const WorkspaceSnapshot snapshot = state.Snapshot();
  ASSERT_EQ(snapshot.spaces.size(), 1u);
  EXPECT_EQ(snapshot.spaces[0].name, "Claude");
  EXPECT_FALSE(snapshot.spaces[0].host);
  // No viewport moved: the user's view is not the agent's to change.
  EXPECT_FALSE(state.FindViewport(Viewport(1))->committed_space_id);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, CreateSpaceAndViewportCommitShareOneRevision) {
  WorkspaceState state;
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  const uint64_t before = state.revision();
  const SpaceSeed seed = Seed(1, 2, "Exact", "phosphor:briefcase");

  EXPECT_EQ(state.ValidateCreateSpaceForViewport(
                seed, /*profile_exists=*/false, Viewport(1), std::nullopt),
            Status::kInvalidArgument);
  EXPECT_EQ(state.CreateSpaceForViewport(
                seed, /*profile_exists=*/true, Viewport(1), std::nullopt),
            Status::kOk);
  EXPECT_EQ(state.revision(), before + 1);
  const WorkspaceSnapshot snapshot = state.Snapshot();
  ASSERT_EQ(snapshot.spaces.size(), 1u);
  ASSERT_EQ(snapshot.viewports.size(), 1u);
  EXPECT_EQ(snapshot.spaces.front().name, "Exact");
  EXPECT_EQ(snapshot.spaces.front().icon, "phosphor:briefcase");
  EXPECT_EQ(snapshot.viewports.front().committed_space_id, Space(1));
  EXPECT_FALSE(snapshot.viewports.front().displayed.has_value());
  ExpectValid(state);
}

// The state must refuse whatever the durable parser refuses, or a committed
// value would make the whole catalog unreadable on the next launch. One rule
// judges both.
TEST(WorkspaceStateTest, ACreateTheCatalogCouldNotReadBackIsRefused) {
  WorkspaceState state;
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  const uint64_t before = state.revision();
  for (SpaceSeed seed :
       {Seed(1, 1, "Icon namespace", "lucide:briefcase"),
        Seed(1, 1, std::string(WorkspaceState::kMaxSpaceNameBytes + 1, 'n'),
             "phosphor:briefcase"),
        Seed(1, 1, "No icon")}) {
    EXPECT_EQ(state.CreateSpaceForViewport(seed, /*profile_exists=*/true,
                                           Viewport(1), std::nullopt),
              Status::kInvalidArgument)
        << seed.name;
  }
  SpaceSeed upper_case = Seed(1, 1, "Upper-case hex", "phosphor:briefcase");
  upper_case.theme_colors = {"#ABCDEF"};
  EXPECT_EQ(state.CreateSpaceForViewport(upper_case, /*profile_exists=*/true,
                                         Viewport(1), std::nullopt),
            Status::kInvalidArgument);
  EXPECT_TRUE(state.Snapshot().spaces.empty());
  EXPECT_EQ(state.revision(), before);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ARenameTheCatalogCouldNotReadBackIsRefused) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  const uint64_t before = state.revision();
  const std::string name = state.Snapshot().spaces.front().name;
  EXPECT_EQ(
      state.RenameSpace(
          Space(1), std::string(WorkspaceState::kMaxSpaceNameBytes + 1, 'n')),
      Status::kInvalidArgument);
  EXPECT_EQ(state.Snapshot().spaces.front().name, name);
  EXPECT_EQ(state.revision(), before);
  EXPECT_EQ(state.RenameSpace(
                Space(1), std::string(WorkspaceState::kMaxSpaceNameBytes, 'n')),
            Status::kOk);
  // The empty name is durable and the parser reads it back, so a rename to it
  // commits.
  EXPECT_EQ(state.RenameSpace(Space(1), ""), Status::kOk);
  EXPECT_EQ(state.Snapshot().spaces.front().name, "");
  ExpectValid(state);
}

TEST(WorkspaceStateTest, HostBindingIsOneToOneAndProfileChecked) {
  WorkspaceState state;
  EXPECT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  EXPECT_EQ(state.AddSpaceForTesting(Space(2), Profile(2)), Status::kOk);

  EXPECT_EQ(state.BindHost(Space(1), Profile(2), HostHandle(1)),
            Status::kProfileMismatch);
  EXPECT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(1)), Status::kOk);
  EXPECT_EQ(state.BindHost(Space(2), Profile(2), HostHandle(1)),
            Status::kHostConflict);
  EXPECT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(2)),
            Status::kHostConflict);

  EXPECT_EQ(state.UnbindHost(Space(1), HostHandle(2)), Status::kStaleRequest);
  EXPECT_EQ(state.UnbindHost(Space(1), HostHandle(1)), Status::kOk);
  EXPECT_EQ(state.BindHost(Space(2), Profile(2), HostHandle(1)), Status::kOk);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, FocusActivationMovesAndExpectedDeactivationClears) {
  WorkspaceState state;
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);

  ASSERT_EQ(state.SetFocusedViewport(Viewport(1)), Status::kOk);
  EXPECT_TRUE(state.FindViewport(Viewport(1))->focused);
  EXPECT_FALSE(state.FindViewport(Viewport(2))->focused);
  const uint64_t first_rank = state.FindViewport(Viewport(1))->last_focus_rank;
  EXPECT_GT(first_rank, 0u);
  EXPECT_EQ(state.ClearFocusedViewport(Viewport(2)), Status::kStaleRequest);
  EXPECT_TRUE(state.FindViewport(Viewport(1))->focused);

  ASSERT_EQ(state.SetFocusedViewport(Viewport(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->focused);
  EXPECT_TRUE(state.FindViewport(Viewport(2))->focused);
  const uint64_t second_rank = state.FindViewport(Viewport(2))->last_focus_rank;
  EXPECT_GT(second_rank, first_rank);
  // A delayed deactivation from viewport 1 cannot clear viewport 2.
  EXPECT_EQ(state.ClearFocusedViewport(Viewport(1)), Status::kStaleRequest);
  EXPECT_TRUE(state.FindViewport(Viewport(2))->focused);

  ASSERT_EQ(state.ClearFocusedViewport(Viewport(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->focused);
  EXPECT_FALSE(state.FindViewport(Viewport(2))->focused);
  EXPECT_EQ(state.FindViewport(Viewport(1))->last_focus_rank, first_rank);
  EXPECT_EQ(state.FindViewport(Viewport(2))->last_focus_rank, second_rank);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, MultipleViewportsMayCommitTheSameSpace) {
  // Multi-window same-space: spaces are not exclusively claimed. Two viewports
  // commit the same space concurrently.
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  EXPECT_EQ(state.BeginSelection(Viewport(2), Space(1)).status, Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);

  SelectionToken second = BeginAndReady(state, Viewport(2), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);
  EXPECT_EQ(state.CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(state.CommittedSpace(Viewport(2))->id, Space(1));
  ExpectValid(state);
}

TEST(WorkspaceStateTest,
     AtomicSelectionRejectsInvalidSplitAndForeignClaimWithoutMutation) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);

  SelectionToken claimant = BeginAndReady(state, Viewport(2), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(
                claimant, DisplayedPresentation(SpaceTab("claimed"))),
            Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(2));

  const WorkspaceSnapshot before_invalid = state.Snapshot();
  EXPECT_EQ(state.CommitSelectionWithPresentation(
                token, DisplayedPresentation(Split(
                           "split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
                           /*active_pane=*/2))),
            Status::kInvalidArgument);
  EXPECT_EQ(state.Snapshot(), before_invalid);

  const WorkspaceSnapshot before_claim = state.Snapshot();
  EXPECT_EQ(state.CommitSelectionWithPresentation(
                token, DisplayedPresentation(Split(
                           "split-1", SpaceTab("tab-1"),
                           SpaceTab("claimed"), /*active_pane=*/0))),
            Status::kClaimedByOtherViewport);
  EXPECT_EQ(state.Snapshot(), before_claim);
  // The token survives both rejections unchanged; the caller may fail it or
  // retry only after repairing the backend contract.
  ASSERT_TRUE(state.FindViewport(Viewport(1))->pending);
  EXPECT_EQ(state.FindViewport(Viewport(1))->pending->token, token);
  ExpectValid(state);
}

TEST(WorkspaceStateTest,
     AtomicSelectionCommitsSpaceAndPresentationInOneRevision) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  const uint64_t before_revision = state.revision();
  const DisplayedSplit split =
      Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
            /*active_pane=*/1);

  ASSERT_EQ(state.CommitSelectionWithPresentation(
                token, DisplayedPresentation(split)),
            Status::kOk);

  EXPECT_EQ(state.revision(), before_revision + 1);
  const ViewportRecord* viewport = state.FindViewport(Viewport(1));
  ASSERT_NE(viewport, nullptr);
  EXPECT_EQ(viewport->committed_space_id, Space(1));
  EXPECT_EQ(viewport->displayed, DisplayedPresentation(split));
  EXPECT_FALSE(viewport->pending);
  const DisplayedTab* remembered =
      state.LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(remembered, nullptr);
  EXPECT_EQ(*remembered, SpaceTab("tab-2"));
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(1));
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2"))->id,
            Viewport(1));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DisplayedTabClaimIsDerivedAndExclusive) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);

  // A displayed tab requires a committed space.
  EXPECT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-1")),
            Status::kInvalidStage);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(3), SpaceTab("tab-1")),
            Status::kNotFound);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("")),
            Status::kInvalidArgument);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  SelectionToken second = BeginAndReady(state, Viewport(2), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);

  EXPECT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-1")), Status::kOk);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(1));

  // The tab claim is exclusive — regardless of host kind (a favorite
  // instance is one shared tab); another tab in the same space is fine.
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-1")),
            Status::kClaimedByOtherViewport);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), Favorite("tab-1")),
            Status::kClaimedByOtherViewport);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-2")), Status::kOk);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2"))->id,
            Viewport(2));

  // Same-value set is an Ok no-op without a revision bump.
  const uint64_t revision = state.revision();
  EXPECT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-1")), Status::kOk);
  EXPECT_EQ(state.revision(), revision);

  // Clearing releases the derived claim; the other viewport may then take
  // the tab (its own previous claim on tab-2 is simply replaced).
  EXPECT_EQ(state.SetDisplayedTab(Viewport(1), std::nullopt), Status::kOk);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-1")), Status::kOk);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(2));
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2")), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DisplayedTabClaimsUseProfileScopedRuntimeIdentity) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(2)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(1), Space(1)), std::nullopt),
            Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(2), Space(2)), std::nullopt),
            Status::kOk);

  // The same durable UUID may materialize once in each profile. The second
  // claim must not see the first profile's carrier as "elsewhere."
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("shared-uuid")),
            Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("shared-uuid")),
            Status::kOk);

  ASSERT_NE(
      state.DisplayingViewport(Profile(1), TabId("shared-uuid")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("shared-uuid"))->id,
            Viewport(1));
  ASSERT_NE(
      state.DisplayingViewport(Profile(2), TabId("shared-uuid")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(2), TabId("shared-uuid"))->id,
            Viewport(2));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DisplayedSplitClaimsBothPanes) {
  // A Split presentation claims EVERY pane — display exclusivity spans every
  // pane Chromium considers visible together.
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(token, std::nullopt), Status::kOk);

  ASSERT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
                             /*active_pane=*/1)),
      Status::kOk);
  // BOTH pane ids resolve to the displaying viewport.
  ASSERT_NE(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(1));
  ASSERT_NE(state.DisplayingViewport(Profile(1), TabId("tab-2")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2"))->id,
            Viewport(1));

  // The member helpers: active pane and all panes.
  const ViewportRecord* record = state.FindViewport(Viewport(1));
  ASSERT_NE(record, nullptr);
  ASSERT_NE(record->active_displayed_tab(), nullptr);
  EXPECT_EQ(*record->active_displayed_tab(), SpaceTab("tab-2"));
  EXPECT_EQ(record->all_displayed_tabs().size(), 2u);

  // Per-space memory records the ACTIVE pane (never the shape of the split).
  const DisplayedTab* memory =
      state.LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(memory, nullptr);
  EXPECT_EQ(*memory, SpaceTab("tab-2"));
  ExpectValid(state);

  // Clearing via the Single/Landing setter releases both claims.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), std::nullopt), Status::kOk);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2")), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DisplayedSplitPaneClaimsAreExclusiveBothDirections) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  SelectionToken second = BeginAndReady(state, Viewport(2), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);

  // Split-then-single: a split claims both panes, so another viewport can
  // display NEITHER pane — regardless of host kind.
  ASSERT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"))),
      Status::kOk);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-1")),
            Status::kClaimedByOtherViewport);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-2")),
            Status::kClaimedByOtherViewport);
  EXPECT_EQ(state.SetDisplayedTab(Viewport(2), Favorite("tab-2")),
            Status::kClaimedByOtherViewport);
  // Split-then-split: a foreign split may not take either claimed pane.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(2), Split("split-2", SpaceTab("tab-2"), SpaceTab("tab-3"))),
      Status::kClaimedByOtherViewport);
  // An unclaimed pair is fine.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(2), Split("split-2", SpaceTab("tab-3"), SpaceTab("tab-4"))),
      Status::kOk);
  ExpectValid(state);

  // Single-then-split: a split may not take a pane displayed as another
  // viewport's single tab. Reset both to set up the direction cleanly.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-2")), Status::kOk);
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"))),
      Status::kClaimedByOtherViewport);
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-2"), SpaceTab("tab-1"))),
      Status::kClaimedByOtherViewport);
  // The rejected split left no partial claim behind.
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DisplayedSplitValidatesPanesAndActivePane) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  // Unregistered viewport / no committed space fail like SetDisplayedTab.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(9), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"))),
      Status::kNotFound);
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"))),
      Status::kInvalidStage);

  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(token, std::nullopt), Status::kOk);

  // Empty host split identity rejected.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("", SpaceTab("tab-1"), SpaceTab("tab-2"))),
      Status::kInvalidArgument);
  // Duplicate panes rejected — a split of a tab with itself is not a thing.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-1"))),
      Status::kInvalidArgument);
  // Empty pane ids rejected.
  EXPECT_EQ(state.SetDisplayedPresentation(
                Viewport(1), Split("split-1", SpaceTab(""), SpaceTab("tab-2"))),
            Status::kInvalidArgument);
  EXPECT_EQ(state.SetDisplayedPresentation(
                Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab(""))),
            Status::kInvalidArgument);
  // active_pane out of range rejected.
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
                             /*active_pane=*/2)),
      Status::kInvalidArgument);
  EXPECT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
                             /*active_pane=*/-1)),
      Status::kInvalidArgument);
  // Nothing was claimed by the rejected sets.
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2")), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, EqualDisplayedSplitReSetIsNoOpWithoutRevisionBump) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(token, std::nullopt), Status::kOk);

  const DisplayedSplit split =
      Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"), /*active_pane=*/0);
  ASSERT_EQ(state.SetDisplayedPresentation(Viewport(1), split), Status::kOk);
  const uint64_t revision = state.revision();
  EXPECT_EQ(state.SetDisplayedPresentation(Viewport(1), split), Status::kOk);
  EXPECT_EQ(state.revision(), revision);

  // Any component change IS a change: flipping the active pane re-sets (and
  // re-records the new active pane in the per-space memory).
  EXPECT_EQ(state.SetDisplayedPresentation(
                Viewport(1), Split("split-1", SpaceTab("tab-1"),
                                   SpaceTab("tab-2"), /*active_pane=*/1)),
            Status::kOk);
  EXPECT_GT(state.revision(), revision);
  const DisplayedTab* memory =
      state.LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(memory, nullptr);
  EXPECT_EQ(*memory, SpaceTab("tab-2"));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, InvariantsHoldUnderSplitsAndSpaceTeardown) {
  // CheckInvariants understands splits: per-pane exclusivity, distinct
  // panes, bounded active_pane, memory agreement with the ACTIVE pane, and
  // teardown paths (space removal / profile rebind) clear split
  // presentations like single ones.
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  SelectionToken second = BeginAndReady(state, Viewport(2), Space(2));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);

  ASSERT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-1", SpaceTab("tab-1"), Favorite("fav-1"))),
      Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-2")), Status::kOk);
  ExpectValid(state);

  // Committing another space clears the split presentation (and releases
  // both claims) exactly like a single display.
  SelectionToken third = BeginAndReady(state, Viewport(1), Space(2));
  ASSERT_EQ(state.CommitSelectionWithPresentation(third, std::nullopt), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("fav-1")), nullptr);
  ExpectValid(state);

  // Space removal retires a split presentation atomically.
  ASSERT_EQ(
      state.SetDisplayedPresentation(
          Viewport(1), Split("split-2", SpaceTab("tab-3"), SpaceTab("tab-4"))),
      Status::kOk);
  ASSERT_EQ(state.RemoveSpace(Space(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-3")), nullptr);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-4")), nullptr);
  ExpectValid(state);
}

// The overlay never offers a tab another viewport displays from another space's
// host, which this viewport's host cannot present. The overlay and the transfer
// share ClaimTransferSource.
TEST(WorkspaceStateTest, RemoteActiveNeedsAClaimantThisViewportCanTakeFrom) {
  for (const DisplayedTab& remembered : {SpaceTab("tab-1"), Favorite("fav-1")}) {
    WorkspaceState state;
    ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
    ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
    ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
    ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
    ASSERT_EQ(state.CommitSelectionWithPresentation(
                  BeginAndReady(state, Viewport(1), Space(1)), remembered),
              Status::kOk);
    ASSERT_EQ(state.CommitSelectionWithPresentation(
                  BeginAndReady(state, Viewport(2), Space(1)), std::nullopt),
              Status::kOk);
    // Viewport 2 takes the tab; viewport 1 keeps it as its space's memory.
    ASSERT_EQ(state.TransferDisplayedPresentation(Viewport(2), Viewport(1),
                                                  remembered, remembered),
              Status::kOk);
    ASSERT_NE(state.RemoteActiveTab(Viewport(1)), nullptr);

    // Viewport 2 moves to another space, still showing the tab.
    ASSERT_EQ(state.CommitSelectionWithPresentation(
                  BeginAndReady(state, Viewport(2), Space(2)), remembered),
              Status::kOk);
    const ViewportRecord* source =
        state.ClaimTransferSource(Viewport(1), Profile(1), remembered.tab_id);
    if (remembered.is_favorite) {
      // A favorite lives in the profile's favorites host, which both spaces
      // present from, so it can still be taken back.
      EXPECT_NE(source, nullptr);
      EXPECT_NE(state.RemoteActiveTab(Viewport(1)), nullptr);
    } else {
      // A space tab now sits in a host viewport 1 cannot present from.
      EXPECT_EQ(source, nullptr);
      EXPECT_EQ(state.RemoteActiveTab(Viewport(1)), nullptr);
      EXPECT_FALSE(state.Snapshot().remote_active.contains(Viewport(1)));
    }
    ExpectValid(state);
  }
}

// The transfer reducer itself refuses a claim it could not honour: a space
// tab displayed by a viewport committed to ANOTHER space lives in that
// space's host, which the winner cannot present from. Before the reducer
// checked ClaimTransferSource only the coordinator did, and the state fuzzer
// reached a committed transfer whose loser had no remote-active overlay.
TEST(WorkspaceStateTest, TransferRefusesAClaimantInAnotherSpace) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(
                BeginAndReady(state, Viewport(1), Space(1)), SpaceTab("tab-1")),
            Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(
                BeginAndReady(state, Viewport(2), Space(2)), std::nullopt),
            Status::kOk);
  const uint64_t revision = state.revision();
  EXPECT_EQ(state.TransferDisplayedPresentation(Viewport(2), Viewport(1),
                                                SpaceTab("tab-1"),
                                                SpaceTab("tab-1")),
            Status::kInvalidArgument);
  EXPECT_EQ(state.revision(), revision);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(1));

  // Taking the favorite would also take three tabs outside their space.
  DisplayedSplit mixed{TabId("split-1"),
                       {SpaceTab("tab-1"), SpaceTab("tab-2"),
                        SpaceTab("tab-3"), Favorite("fav-1")},
                       0};
  ASSERT_EQ(state.SetDisplayedPresentation(Viewport(1), mixed), Status::kOk);
  const auto before = state.Snapshot();
  mixed.active_pane = 3;
  EXPECT_EQ(state.ClaimTransferSource(Viewport(2), Profile(1), TabId("fav-1")),
            nullptr);
  EXPECT_EQ(state.TransferDisplayedPresentation(Viewport(2), Viewport(1),
                                                Favorite("fav-1"), mixed),
            Status::kInvalidArgument);
  EXPECT_EQ(state.Snapshot(), before);

  // A favorite lives in the profile's favorites host, which both spaces
  // present from, so the same transfer of a favorite is allowed.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("fav-1")),
            Status::kOk);
  EXPECT_EQ(state.TransferDisplayedPresentation(Viewport(2), Viewport(1),
                                                Favorite("fav-1"),
                                                Favorite("fav-1")),
            Status::kOk);
  ExpectValid(state);
}

TEST(WorkspaceStateTest,
     RemoteActiveIsDerivedAndTransferPreservesLoserMemory) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(1), Space(1)), std::nullopt),
            Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(2), Space(1)), std::nullopt),
            Status::kOk);
  const DisplayedSplit split =
      Split("split-1", SpaceTab("tab-1"), SpaceTab("tab-2"),
            /*active_pane=*/0);
  ASSERT_EQ(state.SetDisplayedPresentation(Viewport(1), split), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-3")), Status::kOk);
  const DisplayedTab loser_memory =
      *state.LastDisplayedForSpace(Viewport(1), Space(1));
  const uint64_t revision = state.revision();

  DisplayedSplit transferred = split;
  transferred.active_pane = 1;
  ASSERT_EQ(state.TransferDisplayedPresentation(
                Viewport(2), Viewport(1), SpaceTab("tab-2"), transferred),
            Status::kOk);

  EXPECT_EQ(state.revision(), revision + 1);
  // The loser holds nothing; "active in another window" is derived from
  // its own memory being displayed by the winner.
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  ASSERT_NE(state.RemoteActiveTab(Viewport(1)), nullptr);
  EXPECT_EQ(*state.RemoteActiveTab(Viewport(1)), loser_memory);
  EXPECT_EQ(state.Snapshot().remote_active.at(Viewport(1)), loser_memory);
  EXPECT_EQ(state.RemoteActiveTab(Viewport(2)), nullptr);
  EXPECT_EQ(*state.LastDisplayedForSpace(Viewport(1), Space(1)), loser_memory);
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1"))->id,
            Viewport(2));
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-2"))->id,
            Viewport(2));
  ExpectValid(state);

  // When the claimant leaves the remembered tab, the derivation reads
  // Landing in that same mutation; there is nothing stored to orphan.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), SpaceTab("tab-3")), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  EXPECT_EQ(state.RemoteActiveTab(Viewport(1)), nullptr);
  EXPECT_FALSE(state.Snapshot().remote_active.contains(Viewport(1)));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, PerSpaceMemoryFollowsDisplayedTab) {
  // Every displayed-tab set records the per-(viewport, space) memory entry; a
  // clear erases it; commits keep the OLD space's entry so returning to that
  // space can consult it.
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("fav-1")), Status::kOk);
  const DisplayedTab* memory =
      state.LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(memory, nullptr);
  EXPECT_EQ(*memory, Favorite("fav-1"));

  // Committing space 2 clears the displayed tab but keeps space 1's memory.
  SelectionToken second = BeginAndReady(state, Viewport(1), Space(2));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  memory = state.LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(memory, nullptr);
  EXPECT_EQ(*memory, Favorite("fav-1"));
  ExpectValid(state);

  // The SAME favorite instance may be displayed (and remembered) for space 2
  // too — per-profile favorites are shared across that profile's spaces.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("fav-1")), Status::kOk);
  EXPECT_EQ(*state.LastDisplayedForSpace(Viewport(1), Space(2)),
            Favorite("fav-1"));
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-2")), Status::kOk);
  EXPECT_EQ(*state.LastDisplayedForSpace(Viewport(1), Space(2)),
            SpaceTab("tab-2"));

  // A clear (Landing) erases the committed space's entry only.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), std::nullopt), Status::kOk);
  EXPECT_EQ(state.LastDisplayedForSpace(Viewport(1), Space(2)), nullptr);
  EXPECT_NE(state.LastDisplayedForSpace(Viewport(1), Space(1)), nullptr);

  // Removing a space purges its memory in every viewport.
  ASSERT_EQ(state.RemoveSpace(Space(1)), Status::kOk);
  EXPECT_EQ(state.LastDisplayedForSpace(Viewport(1), Space(1)), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ProfileRebindPurgesSpaceMemory) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(token, std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("fav-1")), Status::kOk);

  // Remembered tabs lived in the old profile's hosts; the rebind drops them.
  ASSERT_EQ(Rebind(state, Space(1), Profile(2)), Status::kOk);
  EXPECT_EQ(state.LastDisplayedForSpace(Viewport(1), Space(1)), nullptr);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, CommitAndSpaceTransactionsClearDisplayedTab) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-1")), Status::kOk);

  // Committing another space clears the (previous space's) displayed tab;
  // the coordinator records the freshly resolved one right after commit.
  SelectionToken second = BeginAndReady(state, Viewport(1), Space(2));
  ASSERT_EQ(state.CommitSelectionWithPresentation(second, std::nullopt), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());

  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-2")), Status::kOk);
  ASSERT_EQ(Rebind(state, Space(2), Profile(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, FailurePreservesPreviousCommit) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(first, std::nullopt), Status::kOk);
  SelectionToken second = BeginAndReady(state, Viewport(1), Space(2));
  ASSERT_EQ(state.FailSelection(second), Status::kOk);

  const ViewportRecord* viewport = state.FindViewport(Viewport(1));
  ASSERT_NE(viewport, nullptr);
  EXPECT_EQ(viewport->committed_space_id, Space(1));
  EXPECT_FALSE(viewport->pending.has_value());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, SupersededAndDestroyedViewportTokensStayStale) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  SelectionToken old = *state.BeginSelection(Viewport(1), Space(1)).token;
  SelectionToken current = *state.BeginSelection(Viewport(1), Space(2)).token;
  EXPECT_EQ(state.AdvanceSelection(old, SelectionStage::kEnsuringHost),
            Status::kStaleRequest);
  EXPECT_EQ(state.FailSelection(old), Status::kStaleRequest);
  EXPECT_EQ(state.AdvanceSelection(current, SelectionStage::kEnsuringHost),
            Status::kOk);

  ASSERT_EQ(state.UnregisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  EXPECT_EQ(state.AdvanceSelection(current, SelectionStage::kReadyToAttach),
            Status::kStaleRequest);
  ExpectValid(state);
}

TEST(WorkspaceStateTest,
     EphemeralSpaceIsOwnedByOneViewportAndDiesWithIt) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2), /*sealed_ephemeral=*/true),
            Status::kOk);

  EXPECT_EQ(state.CreateEphemeralSpaceForViewport(
                Space(2), Profile(2), Viewport(1), HostHandle(8)),
            Status::kProfileMismatch);

  ASSERT_EQ(state.CreateEphemeralSpaceForViewport(
                Space(2), Profile(2), Viewport(2), HostHandle(8),
                DisplayedPresentation(SpaceTab("otr-tab"))),
            Status::kOk);
  const SpaceRecord* ephemeral = state.FindSpace(Space(2));
  ASSERT_NE(ephemeral, nullptr);
  EXPECT_EQ(ephemeral->lifetime, SpaceLifetime::kEphemeral);
  EXPECT_EQ(ephemeral->ephemeral_owner, Viewport(2));
  EXPECT_EQ(state.CommittedSpace(Viewport(2))->id, Space(2));

  EXPECT_EQ(state.BeginSelection(Viewport(1), Space(2)).status,
            Status::kProfileMismatch);
  EXPECT_EQ(state.BeginSelection(Viewport(2), Space(1)).status,
            Status::kProfileMismatch);
  EXPECT_EQ(state.RenameSpace(Space(2), "leak"), Status::kInvalidArgument);
  EXPECT_EQ(state.SetSpaceIcon(Space(2), "leak"), Status::kInvalidArgument);
  EXPECT_EQ(state.SetSpaceTheme(Space(2), {"#ffffff"}, 0.0, 0, 0.0),
            Status::kInvalidArgument);
  EXPECT_EQ(state.RemoveSpace(Space(2)), Status::kInvalidArgument);
  // The host is the owner's own window and dies only with it (unbinding would
  // leave a hostless ephemeral space).
  EXPECT_EQ(state.UnbindHost(Space(2), HostHandle(8)),
            Status::kInvalidArgument);

  std::optional<HostHandle> retired;
  ASSERT_EQ(state.UnregisterViewport(Viewport(2), &retired), Status::kOk);
  EXPECT_EQ(retired, HostHandle(8));
  EXPECT_EQ(state.FindSpace(Space(2)), nullptr);
  EXPECT_NE(state.FindSpace(Space(1)), nullptr);
  ExpectValid(state);
}

// Found by the production-reducer fuzzer: the ephemeral reducer hand-rolled a
// claim scan and skipped the presentation shape check, committing a split whose
// two panes were one tab.
TEST(WorkspaceStateTest, EphemeralSpaceRejectsAMalformedPresentation) {
  WorkspaceState state;
  ASSERT_EQ(state.RegisterViewport(Viewport(1), /*sealed_ephemeral=*/true),
            Status::kOk);
  const WorkspaceSnapshot before = state.Snapshot();
  EXPECT_EQ(state.CreateEphemeralSpaceForViewport(
                Space(2), Profile(2), Viewport(1), HostHandle(8),
                DisplayedPresentation(DisplayedSplit{
                    TabId("split-1"),
                    {SpaceTab("otr-tab"), SpaceTab("otr-tab")},
                    0})),
            Status::kInvalidArgument);
  EXPECT_EQ(state.CreateEphemeralSpaceForViewport(
                Space(2), Profile(2), Viewport(1), HostHandle(8),
                DisplayedPresentation(SpaceTab(""))),
            Status::kInvalidArgument);
  EXPECT_EQ(state.Snapshot(), before);
  ExpectValid(state);
}

TEST(WorkspaceStateTest,
     DurableCatalogSnapshotOmitsEphemeralSpaceAndOwner) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2), /*sealed_ephemeral=*/true),
            Status::kOk);

  const DurableCatalogSnapshot before_open =
      ProjectDurableCatalogSnapshot(state.Snapshot(), Space(2));
  ASSERT_EQ(before_open.contents.spaces.size(), 2u);
  EXPECT_EQ(before_open.contents.spaces[0].id, Space(1));
  EXPECT_EQ(before_open.contents.startup_active_space_id, Space(2));

  ASSERT_EQ(state.CreateEphemeralSpaceForViewport(
                Space(3), Profile(2), Viewport(2), HostHandle(8)),
            Status::kOk);

  const WorkspaceSnapshot runtime = state.Snapshot();
  ASSERT_EQ(runtime.spaces.size(), 3u);
  ASSERT_EQ(runtime.viewports.size(), 2u);
  const DurableCatalogSnapshot durable =
      ProjectDurableCatalogSnapshot(runtime, Space(2));
  ASSERT_EQ(durable.contents.spaces.size(), 2u);
  EXPECT_EQ(durable.contents.spaces[0].id, Space(1));
  // There is no viewport or owner field in the durable type. The only
  // viewport-derived byte is a startup hint, and an ephemeral owner's
  // committed space cannot become it.
  EXPECT_EQ(durable.contents.startup_active_space_id, Space(2));
}

TEST(WorkspaceStateTest, HostDestructionDoesNotInventPresentationState) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(9)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(token, std::nullopt), Status::kOk);

  ASSERT_EQ(state.UnbindHost(Space(1), HostHandle(9)), Status::kOk);
  EXPECT_EQ(state.CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_FALSE(state.CommittedSpace(Viewport(1))->host.has_value());
  EXPECT_EQ(state.UnbindHost(Space(1), HostHandle(9)), Status::kStaleRequest);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ProfileRebindRequiresUnhostedUnclaimedSpace) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  EXPECT_EQ(Rebind(state, Space(1), Profile(2)), Status::kOk);

  // Rebinding is transactional: a bound host is unbound (the coordinator
  // retires the physical Browser) and presentation claims are released.
  ASSERT_EQ(state.BindHost(Space(1), Profile(2), HostHandle(1)), Status::kOk);
  EXPECT_EQ(Rebind(state, Space(1), Profile(3)), Status::kOk);
  EXPECT_FALSE(state.FindSpace(Space(1))->host.has_value());
  EXPECT_EQ(state.FindSpace(Space(1))->profile_key, Profile(3));

  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.BeginSelection(Viewport(1), Space(1)).status, Status::kOk);
  EXPECT_EQ(Rebind(state, Space(1), Profile(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->pending.has_value());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, RemoveSpaceAtomicallyRetiresAllReferences) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  SelectionToken committed = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelectionWithPresentation(committed, std::nullopt), Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("tab-1")), Status::kOk);
  ASSERT_EQ(state.BeginSelection(Viewport(2), Space(2)).status, Status::kOk);

  ASSERT_EQ(state.RemoveSpace(Space(1)), Status::kOk);
  EXPECT_EQ(state.FindSpace(Space(1)), nullptr);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->committed_space_id.has_value());
  EXPECT_FALSE(state.FindViewport(Viewport(1))->displayed.has_value());
  EXPECT_EQ(state.DisplayingViewport(Profile(1), TabId("tab-1")), nullptr);
  EXPECT_TRUE(state.FindViewport(Viewport(2))->pending.has_value());
  EXPECT_EQ(state.BindHost(Space(2), Profile(1), HostHandle(1)), Status::kOk);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, SnapshotAndValidationArePureAndDeterministic) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.SetFocusedViewport(Viewport(2)), Status::kOk);

  const uint64_t revision = state.revision();
  const WorkspaceSnapshot first = state.Snapshot();
  std::string error;
  EXPECT_TRUE(state.CheckInvariants(&error)) << error;
  const WorkspaceSnapshot second = state.Snapshot();
  EXPECT_EQ(first, second);
  EXPECT_EQ(state.revision(), revision);
  ASSERT_EQ(first.spaces.size(), 2u);
  // Catalog snapshots use insertion/rail order, not std::map key order.
  EXPECT_EQ(first.spaces[0].id, Space(2));
  EXPECT_EQ(first.spaces[1].id, Space(1));
  EXPECT_EQ(first.viewports[0].id, Viewport(1));
}

TEST(WorkspaceStateTest, PeekLifecyclePlacementAndPromotionAreAnchorScoped) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpaceForTesting(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpaceForTesting(Space(2), Profile(2)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(1), Space(1)), std::nullopt),
            Status::kOk);
  ASSERT_EQ(state.CommitSelectionWithPresentation(BeginAndReady(state, Viewport(2), Space(2)), std::nullopt),
            Status::kOk);
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("anchor")),
            Status::kOk);

  const PeekRecord opening{
      ProfileScopedAnchor{Profile(1), TabId("anchor")},
      PeekPhase::kOpening,
      41,
      SavedId("saved-anchor"),
      TabId("peek"),
      PeekHostHandle(9)};
  const PeekTarget current{Profile(1), TabId("anchor"), 41, TabId("peek")};
  ASSERT_EQ(state.InstallOpeningPeek(opening), Status::kOk);
  ASSERT_EQ(state.Snapshot().peeks, (std::vector<PeekRecord>{opening}));
  // The discard policy's Peek question: scoped to the profile, by page id.
  EXPECT_TRUE(state.IsPeekTab(Profile(1), TabId("peek")));
  EXPECT_FALSE(state.IsPeekTab(Profile(2), TabId("peek")));
  EXPECT_FALSE(state.IsPeekTab(Profile(1), TabId("anchor")));
  EXPECT_EQ(state.PlacementForPeek(opening.anchor),
            (PeekPlacement{Viewport(1)}));
  EXPECT_EQ(state.CommitPeekLive(
                PeekTarget{Profile(1), TabId("anchor"), 40, TabId("peek")}),
            Status::kStaleRequest);
  ASSERT_EQ(state.CommitPeekLive(current), Status::kOk);

  // Placement follows the ordinary favourite claim and is never stored in
  // the Peek record. The same profile-scoped record therefore survives
  // Parked placement without an identity or generation change. A Split is a
  // space-host presentation and therefore cannot place a favourite Peek.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), SpaceTab("other")),
            Status::kOk);
  EXPECT_FALSE(state.PlacementForPeek(opening.anchor));
  ASSERT_NE(state.FindPeek(current), nullptr);
  ASSERT_EQ(state.SetDisplayedPresentation(
                Viewport(1),
                Split("split", SpaceTab("other"), SpaceTab("other-2"), 1)),
            Status::kOk);
  EXPECT_FALSE(state.PlacementForPeek(opening.anchor));

  // Equal ids in another profile neither place nor target this Peek.
  ASSERT_EQ(state.SetDisplayedTab(Viewport(2), Favorite("anchor")),
            Status::kOk);
  EXPECT_FALSE(state.PlacementForPeek(opening.anchor));
  EXPECT_EQ(state.ErasePeek(
                PeekTarget{Profile(2), TabId("anchor"), 41, TabId("peek")}),
            Status::kNotFound);

  ASSERT_EQ(state.SetDisplayedTab(Viewport(1), Favorite("anchor")),
            Status::kOk);
  const uint64_t before_promotion = state.revision();
  ASSERT_EQ(state.CommitPromotedPeek(Viewport(1), current, HostHandle(99)),
            Status::kOk);
  EXPECT_EQ(state.FindSpace(Space(1))->host, HostHandle(99));
  EXPECT_EQ(state.revision(), before_promotion + 1);
  EXPECT_EQ(state.FindPeek(current), nullptr);
  const ViewportRecord* promoted = state.FindViewport(Viewport(1));
  ASSERT_NE(promoted, nullptr);
  ASSERT_TRUE(promoted->displayed);
  EXPECT_EQ(*promoted->displayed,
            DisplayedPresentation(SpaceTab("peek")));
  EXPECT_EQ(*state.LastDisplayedForSpace(Viewport(1), Space(1)),
            SpaceTab("peek"));
  ExpectValid(state);
}

TEST(WorkspaceStateTest, DeterministicRandomizedTransitionStress) {
  constexpr int kSeeds = 100;
  constexpr int kOperationsPerSeed = 2000;
  for (int seed = 0; seed < kSeeds; ++seed) {
    std::minstd_rand random(seed + 1);
    WorkspaceState state;
    for (int operation = 0; operation < kOperationsPerSeed; ++operation) {
      const int opcode = random() % 17;
      const int a = random() % 8;
      const int b = random() % 8;
      const SpaceId space = Space(a);
      const ViewportId viewport = Viewport(b);
      switch (opcode) {
        case 0:
          state.AddSpaceForTesting(space, Profile(b % 3));
          break;
        case 1:
          state.RemoveSpace(space);
          break;
        case 2:
          Rebind(state, space, Profile(b % 3));
          break;
        case 3: {
          const SpaceRecord* record = state.FindSpace(space);
          state.BindHost(space, record ? record->profile_key : Profile(b % 3),
                         HostHandle(1 + (a % 16)));
          break;
        }
        case 4:
          state.UnbindHost(space, HostHandle(1 + (b % 16)));
          break;
        case 5:
          state.RegisterViewport(viewport);
          break;
        case 6:
          state.UnregisterViewport(viewport);
          break;
        case 7:
          state.SetFocusedViewport(viewport);
          break;
        case 16:
          state.ClearFocusedViewport(viewport);
          break;
        case 8:
          state.BeginSelection(viewport, space);
          break;
        case 9:
        case 10:
        case 11: {
          const ViewportRecord* record = state.FindViewport(viewport);
          if (!record || !record->pending) {
            break;
          }
          SelectionToken token = record->pending->token;
          if (opcode == 9) {
            if (record->pending->stage == SelectionStage::kLoadingProfile) {
              state.AdvanceSelection(token, SelectionStage::kEnsuringHost);
            } else if (record->pending->stage ==
                       SelectionStage::kEnsuringHost) {
              state.AdvanceSelection(token, SelectionStage::kReadyToAttach);
            } else {
              state.CommitSelectionWithPresentation(token, std::nullopt);
            }
          } else if (opcode == 10) {
            state.FailSelection(token);
          } else {
            token.generation += 1 + (a % 7);
            state.AdvanceSelection(token, SelectionStage::kReadyToAttach);
            state.CommitSelectionWithPresentation(token, std::nullopt);
            state.FailSelection(token);
          }
          break;
        }
        case 12: {
          BeginSelectionResult old = state.BeginSelection(viewport, space);
          BeginSelectionResult current =
              state.BeginSelection(viewport, Space((a + 1) % 8));
          if (old.token) {
            state.AdvanceSelection(*old.token, SelectionStage::kEnsuringHost);
            state.CommitSelectionWithPresentation(*old.token, std::nullopt);
          }
          if (current.token && (b & 1)) {
            state.FailSelection(*current.token);
          }
          break;
        }
        case 13:
          state.Snapshot();
          break;
        case 14: {
          const DisplayedTab tab{TabId("tab-" + std::to_string(a)),
                                 /*is_favorite=*/(a & 4) != 0};
          if ((a & 3) == 0) {
            state.SetDisplayedTab(viewport, std::nullopt);
          } else if (state.SetDisplayedTab(viewport, tab) == Status::kOk) {
            const SpaceRecord* committed = state.CommittedSpace(viewport);
            ASSERT_TRUE(committed);
            const ViewportRecord* claimant =
                state.DisplayingViewport(committed->profile_key, tab.tab_id);
            ASSERT_TRUE(claimant);
            EXPECT_EQ(claimant->id, viewport);
            const ViewportRecord* record = state.FindViewport(viewport);
            ASSERT_TRUE(record && record->committed_space_id);
            const DisplayedTab* memory = state.LastDisplayedForSpace(
                viewport, *record->committed_space_id);
            ASSERT_TRUE(memory);
            EXPECT_EQ(*memory, tab);
          }
          break;
        }
        case 15: {
          // Split displays: pane ids may collide (duplicate rejection) and
          // active_pane may be out of range (bounds rejection); a granted split
          // claims BOTH panes and mirrors the ACTIVE pane into the per-space
          // memory.
          DisplayedSplit split;
          split.panes.resize(2);
          split.split_id = TabId("split-" + std::to_string(a));
          split.panes[0] = DisplayedTab{TabId("tab-" + std::to_string(a)),
                                        /*is_favorite=*/(b & 4) != 0};
          split.panes[1] =
              DisplayedTab{TabId("tab-" + std::to_string((a + b) % 8)),
                           /*is_favorite=*/(b & 2) != 0};
          split.active_pane = static_cast<int>(random() % 3);
          const Status status = state.SetDisplayedPresentation(viewport, split);
          if (status == Status::kOk) {
            const SpaceRecord* committed = state.CommittedSpace(viewport);
            ASSERT_TRUE(committed);
            for (const DisplayedTab& pane : split.panes) {
              const ViewportRecord* claimant =
                  state.DisplayingViewport(committed->profile_key,
                                           pane.tab_id);
              ASSERT_TRUE(claimant);
              EXPECT_EQ(claimant->id, viewport);
            }
            const ViewportRecord* record = state.FindViewport(viewport);
            ASSERT_TRUE(record && record->committed_space_id);
            const DisplayedTab* memory = state.LastDisplayedForSpace(
                viewport, *record->committed_space_id);
            ASSERT_TRUE(memory);
            EXPECT_EQ(*memory, split.panes[split.active_pane]);
          } else {
            EXPECT_TRUE(status == Status::kNotFound ||
                        status == Status::kInvalidArgument ||
                        status == Status::kInvalidStage ||
                        status == Status::kClaimedByOtherViewport);
          }
          break;
        }
      }
      SCOPED_TRACE(testing::Message()
                   << "seed=" << seed << " operation=" << operation);
      const uint64_t revision = state.revision();
      const WorkspaceSnapshot snapshot = state.Snapshot();
      ExpectValid(state);
      EXPECT_EQ(snapshot, state.Snapshot());
      EXPECT_EQ(revision, state.revision());
    }
  }
}

TEST(WorkspaceStateTest, RemoveSpaceRefusesTheLastDurableSpace) {
  WorkspaceState state;
  ASSERT_EQ(state.InitializeCatalog({Seed(1, 1, "Only")}), Status::kOk);
  const WorkspaceSnapshot before = state.Snapshot();
  EXPECT_EQ(state.RemoveSpace(Space(1)), Status::kInvalidArgument);
  EXPECT_EQ(state.Snapshot(), before);
  ExpectValid(state);
}

}  // namespace
}  // namespace tangent::workspace
