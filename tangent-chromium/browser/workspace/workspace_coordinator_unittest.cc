// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <deque>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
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

class FakeProfileLoader final : public ProfileLoader {
 public:
  struct Request {
    ProfileKey profile_key;
    Callback callback;
  };

  void Load(const ProfileKey& profile_key, Callback callback) override {
    requests.push_back(Request{profile_key, std::move(callback)});
  }

  void CompleteNext(bool success) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(success);
  }

  std::deque<Request> requests;
};

class FakeHostBackend final : public SpaceHostBackend {
 public:
  struct Request {
    SpaceId space_id;
    ProfileKey profile_key;
    Callback callback;
  };

  void PrepareSpace(const SpaceId& space_id,
                    const ProfileKey& profile_key,
                    Callback callback) override {
    requests.push_back(Request{space_id, profile_key, std::move(callback)});
  }

  void RetireHost(HostHandle host) override { retired.push_back(host); }

  void CompleteNext(std::optional<PreparedHost> host, bool success = true) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(HostPreparationResult{success, std::move(host)});
  }

  PreparedHost MatchingHost(HostHandle handle) const {
    CHECK(!requests.empty());
    return PreparedHost{requests.front().space_id, requests.front().profile_key,
                        handle};
  }

  std::deque<Request> requests;
  std::vector<HostHandle> retired;
};

class FakePresentationBackend final : public PresentationBackend {
 public:
  struct ReplaceCall {
    ViewportId viewport_id;
    std::optional<HostHandle> old_host;
    std::optional<HostHandle> target_host;
  };

  bool Replace(const ViewportId& viewport_id,
               std::optional<HostHandle> old_host,
               std::optional<HostHandle> target_host) override {
    calls.push_back({viewport_id, old_host, target_host});
    if (fail_next) {
      fail_next = false;
      return false;
    }
    attached[viewport_id] = target_host;
    if (on_replace) {
      on_replace.Run();
    }
    return true;
  }

  void Focus(const ViewportId& viewport_id) override {
    focused.push_back(viewport_id);
  }

  std::vector<ReplaceCall> calls;
  std::map<ViewportId, std::optional<HostHandle>> attached;
  std::vector<ViewportId> focused;
  base::RepeatingClosure on_replace;
  bool fail_next = false;
};

class FakeProjectionSink final : public WorkspaceProjectionSink {
 public:
  void Publish(const WorkspaceSnapshot& snapshot) override {
    snapshots.push_back(snapshot);
    if (on_publish) {
      on_publish.Run();
    }
  }

  std::vector<WorkspaceSnapshot> snapshots;
  base::RepeatingClosure on_publish;
};

class WorkspaceCoordinatorTest : public testing::Test {
 protected:
  WorkspaceCoordinatorTest()
      : coordinator(profile_loader, hosts, presentation, projections) {}

  void Add(const SpaceId& space, const ProfileKey& profile) {
    std::optional<Status> result;
    coordinator.AddSpace(space, profile,
                         base::BindOnce([](std::optional<Status>* out,
                                           Status status) { *out = status; },
                                        &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void AddViewport(const ViewportId& viewport) {
    std::optional<Status> result;
    coordinator.RegisterViewport(
        viewport, base::BindOnce([](std::optional<Status>* out,
                                    Status status) { *out = status; },
                                 &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void CompleteSelectionWithHost(HostHandle handle) {
    profile_loader.CompleteNext(true);
    PreparedHost host = hosts.MatchingHost(handle);
    hosts.CompleteNext(host);
  }

  void ExpectValid() {
    std::string error;
    EXPECT_TRUE(coordinator.state().CheckInvariants(&error)) << error;
  }

  FakeProfileLoader profile_loader;
  FakeHostBackend hosts;
  FakePresentationBackend presentation;
  FakeProjectionSink projections;
  WorkspaceCoordinator coordinator;
};

TEST_F(WorkspaceCoordinatorTest, DelayedHappyPathCommitsOnceReady) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce(
          [](std::vector<SelectionOutcome>* values, SelectionOutcome outcome) {
            values->push_back(outcome);
          },
          &outcomes));

  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  CompleteSelectionWithHost(HostHandle(11));

  ASSERT_EQ(outcomes.size(), 1u);
  EXPECT_EQ(outcomes[0], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(11));
  EXPECT_EQ(presentation.focused, std::vector{Viewport(1)});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SupersededProfileCompletionIsHarmless) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  auto record = [&] {
    return base::BindOnce(
        [](std::vector<SelectionOutcome>* values, SelectionOutcome outcome) {
          values->push_back(outcome);
        },
        &outcomes);
  };
  coordinator.SelectSpace(Viewport(1), Space(1), record());
  coordinator.SelectSpace(Viewport(1), Space(2), record());

  ASSERT_EQ(outcomes, std::vector{SelectionOutcome::kSuperseded});
  profile_loader.CompleteNext(true);
  EXPECT_TRUE(hosts.requests.empty());
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  EXPECT_EQ(hosts.requests.front().space_id, Space(2));
  PreparedHost host = hosts.MatchingHost(HostHandle(22));
  hosts.CompleteNext(host);

  ASSERT_EQ(outcomes.size(), 2u);
  EXPECT_EQ(outcomes[1], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ValidStaleHostCompletionIsRetainedNotShown) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.front().space_id, Space(1));

  coordinator.SelectSpace(Viewport(1), Space(2));
  PreparedHost old_host = hosts.MatchingHost(HostHandle(10));
  hosts.CompleteNext(old_host);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(10));
  EXPECT_TRUE(presentation.calls.empty());

  profile_loader.CompleteNext(true);
  PreparedHost current_host = hosts.MatchingHost(HostHandle(20));
  hosts.CompleteNext(current_host);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(20));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FailedReplacementPreservesOldCommitAndView) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(1));

  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(2),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  presentation.fail_next = true;
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(2)));

  EXPECT_EQ(outcome, SelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, PendingAndCommittedClaimsRejectOtherViewport) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(1), Space(1));

  std::optional<SelectionOutcome> pending_result;
  coordinator.SelectSpace(
      Viewport(2), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &pending_result));
  EXPECT_EQ(pending_result, SelectionOutcome::kClaimedByOtherViewport);

  CompleteSelectionWithHost(HostHandle(1));
  std::optional<SelectionOutcome> committed_result;
  coordinator.SelectSpace(
      Viewport(2), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &committed_result));
  EXPECT_EQ(committed_result, SelectionOutcome::kClaimedByOtherViewport);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, MismatchedHostIsRetiredAndNeverAttached) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(PreparedHost{Space(2), Profile(1), HostHandle(91)});

  EXPECT_EQ(outcome, SelectionOutcome::kHostIdentityMismatch);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(91)});
  EXPECT_TRUE(presentation.calls.empty());
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, EmptySpaceCommitsLandingWithoutHost) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);

  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ASSERT_EQ(presentation.calls.size(), 1u);
  EXPECT_FALSE(presentation.calls[0].target_host.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ReentrantProjectionSelectionRunsAfterCommit) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  bool requested_second = false;
  projections.on_publish = base::BindRepeating(
      [](WorkspaceCoordinator* coordinator, bool* requested_second) {
        const SpaceRecord* committed =
            coordinator->state().CommittedSpace(Viewport(1));
        if (!*requested_second && committed && committed->id == Space(1)) {
          *requested_second = true;
          coordinator->SelectSpace(Viewport(1), Space(2));
        }
      },
      base::Unretained(&coordinator), base::Unretained(&requested_second));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_TRUE(requested_second);
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(1));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->pending->token.target_space_id,
            Space(2));

  CompleteSelectionWithHost(HostHandle(2));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveSpaceRetiresHostAndClearsPresentation) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(5));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(5));

  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1), base::BindOnce([](std::optional<Status>* out,
                                  Status s) { *out = s; },
                               &status));

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(5)});
  // The viewport's native presentation was released (Landing owns the
  // island), not left pointing at a retired host.
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_FALSE(
      coordinator.state().FindViewport(Viewport(1))->committed_space_id);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RebindProfileRetiresHostAndUncommits) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(6));

  std::optional<Status> status;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce([](std::optional<Status>* out, Status s) { *out = s; },
                     &status));

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(6)});
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(2));
  EXPECT_FALSE(coordinator.state().FindSpace(Space(1))->host);

  // Re-selecting materializes a fresh host under the new profile.
  coordinator.SelectSpace(Viewport(1), Space(1));
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(2));
  CompleteSelectionWithHost(HostHandle(7));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshReattachesCommittedHostWithoutFocus) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(7));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  const size_t replaces_before = presentation.calls.size();
  const size_t focuses_before = presentation.focused.size();
  const uint64_t revision_before = coordinator.state().revision();

  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome>* out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));

  ASSERT_EQ(outcome, RefreshOutcome::kRefreshed);
  ASSERT_EQ(presentation.calls.size(), replaces_before + 1);
  EXPECT_EQ(presentation.calls.back().old_host, HostHandle(7));
  EXPECT_EQ(presentation.calls.back().target_host, HostHandle(7));
  // Refresh must never steal focus or change logical state.
  EXPECT_EQ(presentation.focused.size(), focuses_before);
  EXPECT_EQ(coordinator.state().revision(), revision_before);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshSkipsWhilePendingAndFailsClosed) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce([](std::optional<RefreshOutcome>* out,
                             RefreshOutcome o) { *out = o; },
                          &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kNoCommittedSpace);

  coordinator.RefreshPresentation(Viewport(2), record());
  EXPECT_EQ(outcome, RefreshOutcome::kInvalidRequest);

  coordinator.SelectSpace(Viewport(1), Space(1));
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kSkippedPendingSelection);
  CompleteSelectionWithHost(HostHandle(3));

  presentation.fail_next = true;
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kPresentationFailed);
  // A failed refresh changes nothing: the committed space stays committed.
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ExpectValid();
}

}  // namespace
}  // namespace tangent::workspace
