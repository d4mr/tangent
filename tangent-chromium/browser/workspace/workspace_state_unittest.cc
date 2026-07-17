// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_state.h"

#include <cstdint>
#include <random>
#include <string>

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
  return ProfileKey("profile-" + std::to_string(value));
}

void ExpectValid(const WorkspaceState& state) {
  std::string error;
  EXPECT_TRUE(state.CheckInvariants(&error)) << error;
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

TEST(WorkspaceStateTest, HostBindingIsOneToOneAndProfileChecked) {
  WorkspaceState state;
  EXPECT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  EXPECT_EQ(state.AddSpace(Space(2), Profile(2)), Status::kOk);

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

TEST(WorkspaceStateTest, PresentationClaimIsDerivedAndExclusive) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);

  SelectionToken pending = BeginAndReady(state, Viewport(1), Space(1));
  EXPECT_EQ(state.ClaimingViewport(Space(1))->id, Viewport(1));
  EXPECT_EQ(state.BeginSelection(Viewport(2), Space(1)).status,
            Status::kClaimedByOtherViewport);

  ASSERT_EQ(state.CommitSelection(pending), Status::kOk);
  EXPECT_EQ(state.CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(state.BeginSelection(Viewport(2), Space(1)).status,
            Status::kClaimedByOtherViewport);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, FailurePreservesPreviousCommit) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpace(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);

  SelectionToken first = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelection(first), Status::kOk);
  SelectionToken second = BeginAndReady(state, Viewport(1), Space(2));
  ASSERT_EQ(state.FailSelection(second), Status::kOk);

  const ViewportRecord* viewport = state.FindViewport(Viewport(1));
  ASSERT_NE(viewport, nullptr);
  EXPECT_EQ(viewport->committed_space_id, Space(1));
  EXPECT_FALSE(viewport->pending.has_value());
  EXPECT_EQ(state.ClaimingViewport(Space(1))->id, Viewport(1));
  EXPECT_EQ(state.ClaimingViewport(Space(2)), nullptr);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, SupersededAndDestroyedViewportTokensStayStale) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpace(Space(2), Profile(1)), Status::kOk);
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

TEST(WorkspaceStateTest, HostDestructionDoesNotInventPresentationState) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(9)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  SelectionToken token = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelection(token), Status::kOk);

  ASSERT_EQ(state.UnbindHost(Space(1), HostHandle(9)), Status::kOk);
  EXPECT_EQ(state.CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_FALSE(state.CommittedSpace(Viewport(1))->host.has_value());
  EXPECT_EQ(state.UnbindHost(Space(1), HostHandle(9)), Status::kStaleRequest);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, ProfileRebindRequiresUnhostedUnclaimedSpace) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  EXPECT_EQ(state.RebindSpaceProfile(Space(1), Profile(2)), Status::kOk);

  // Rebinding is transactional: a bound host is unbound (the coordinator
  // retires the physical Browser) and presentation claims are released.
  ASSERT_EQ(state.BindHost(Space(1), Profile(2), HostHandle(1)), Status::kOk);
  EXPECT_EQ(state.RebindSpaceProfile(Space(1), Profile(3)), Status::kOk);
  EXPECT_FALSE(state.FindSpace(Space(1))->host.has_value());
  EXPECT_EQ(state.FindSpace(Space(1))->profile_key, Profile(3));

  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.BeginSelection(Viewport(1), Space(1)).status, Status::kOk);
  EXPECT_EQ(state.RebindSpaceProfile(Space(1), Profile(2)), Status::kOk);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->pending.has_value());
  ExpectValid(state);
}

TEST(WorkspaceStateTest, RemoveSpaceAtomicallyRetiresAllReferences) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpace(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.BindHost(Space(1), Profile(1), HostHandle(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(1)), Status::kOk);
  ASSERT_EQ(state.RegisterViewport(Viewport(2)), Status::kOk);
  SelectionToken committed = BeginAndReady(state, Viewport(1), Space(1));
  ASSERT_EQ(state.CommitSelection(committed), Status::kOk);
  ASSERT_EQ(state.BeginSelection(Viewport(2), Space(2)).status, Status::kOk);

  ASSERT_EQ(state.RemoveSpace(Space(1)), Status::kOk);
  EXPECT_EQ(state.FindSpace(Space(1)), nullptr);
  EXPECT_FALSE(state.FindViewport(Viewport(1))->committed_space_id.has_value());
  EXPECT_TRUE(state.FindViewport(Viewport(2))->pending.has_value());
  EXPECT_EQ(state.BindHost(Space(2), Profile(1), HostHandle(1)), Status::kOk);
  ExpectValid(state);
}

TEST(WorkspaceStateTest, SnapshotAndValidationArePureAndDeterministic) {
  WorkspaceState state;
  ASSERT_EQ(state.AddSpace(Space(2), Profile(1)), Status::kOk);
  ASSERT_EQ(state.AddSpace(Space(1), Profile(1)), Status::kOk);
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
  EXPECT_EQ(first.spaces[0].id, Space(1));
  EXPECT_EQ(first.viewports[0].id, Viewport(1));
}

TEST(WorkspaceStateTest, DeterministicRandomizedTransitionStress) {
  constexpr int kSeeds = 100;
  constexpr int kOperationsPerSeed = 2000;
  for (int seed = 0; seed < kSeeds; ++seed) {
    std::minstd_rand random(seed + 1);
    WorkspaceState state;
    for (int operation = 0; operation < kOperationsPerSeed; ++operation) {
      const int opcode = random() % 14;
      const int a = random() % 8;
      const int b = random() % 8;
      const SpaceId space = Space(a);
      const ViewportId viewport = Viewport(b);
      switch (opcode) {
        case 0:
          state.AddSpace(space, Profile(b % 3));
          break;
        case 1:
          state.RemoveSpace(space);
          break;
        case 2:
          state.RebindSpaceProfile(space, Profile(b % 3));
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
              state.CommitSelection(token);
            }
          } else if (opcode == 10) {
            state.FailSelection(token);
          } else {
            token.generation += 1 + (a % 7);
            state.AdvanceSelection(token, SelectionStage::kReadyToAttach);
            state.CommitSelection(token);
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
            state.CommitSelection(*old.token);
          }
          if (current.token && (b & 1)) {
            state.FailSelection(*current.token);
          }
          break;
        }
        case 13:
          state.Snapshot();
          break;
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

}  // namespace
}  // namespace tangent::workspace
