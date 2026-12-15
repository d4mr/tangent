// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/profile_restore_gate.h"

#include <optional>
#include <vector>

#include "base/functional/bind.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

TEST(ProfileRestoreGateTest, QueuesDuringFlightAndDrainsAfterCompletion) {
  ProfileRestoreGate gate;
  const ProfileKey profile("aaaaaaaa-1111-4111-8111-111111111111");
  std::vector<int> completed;
  auto callback = [&](int request) {
    return base::BindOnce(
        [](std::vector<int>* completed, int request, bool success) {
          EXPECT_TRUE(success);
          completed->push_back(request);
        },
        &completed, request);
  };

  EXPECT_EQ(gate.Request(profile, callback(1)),
            ProfileRestoreGate::RequestDisposition::kStartRestore);
  EXPECT_EQ(gate.Request(profile, callback(2)),
            ProfileRestoreGate::RequestDisposition::kQueued);
  EXPECT_TRUE(completed.empty());

  std::vector<ProfileRestoreGate::Callback> waiters =
      gate.Complete(profile);
  ASSERT_EQ(waiters.size(), 2u);
  for (auto& waiter : waiters) {
    std::move(waiter).Run(true);
  }
  EXPECT_EQ(completed, (std::vector<int>{1, 2}));
  EXPECT_EQ(gate.state(profile),
            ProfileRestoreGate::State::kCompleted);
}

// A completion is final. Resetting after a read error would replay the same
// session and materialize its readable windows a second time.
TEST(ProfileRestoreGateTest, CompletionIsFinal) {
  ProfileRestoreGate gate;
  const ProfileKey profile("bbbbbbbb-2222-4222-8222-222222222222");
  EXPECT_EQ(gate.Request(profile, base::BindOnce([](bool) {})),
            ProfileRestoreGate::RequestDisposition::kStartRestore);
  ASSERT_EQ(gate.Complete(profile).size(), 1u);
  EXPECT_EQ(gate.state(profile), ProfileRestoreGate::State::kCompleted);
  EXPECT_TRUE(gate.Abandon(profile).empty());
  EXPECT_EQ(gate.state(profile), ProfileRestoreGate::State::kCompleted);
  EXPECT_EQ(gate.Request(profile, base::BindOnce([](bool) {})),
            ProfileRestoreGate::RequestDisposition::kCompleted);
}

// A restorer deleted before it processed its windows must not leave the gate in
// flight. Abandoning hands the waiters back and lets the next request restore
// afresh.
TEST(ProfileRestoreGateTest, AbandonRestartsOnlyAnInFlightAttempt) {
  ProfileRestoreGate gate;
  const ProfileKey profile("bbbbbbbb-2222-4222-8222-222222222222");
  std::optional<bool> result;
  EXPECT_TRUE(gate.Abandon(profile).empty());
  EXPECT_FALSE(gate.has_profile(profile));
  EXPECT_EQ(
      gate.Request(profile,
                   base::BindOnce([](std::optional<bool>* out,
                                     bool success) { *out = success; },
                                  &result)),
      ProfileRestoreGate::RequestDisposition::kStartRestore);
  std::vector<ProfileRestoreGate::Callback> waiters = gate.Abandon(profile);
  ASSERT_EQ(waiters.size(), 1u);
  std::move(waiters.front()).Run(false);
  EXPECT_EQ(result, false);
  EXPECT_EQ(gate.state(profile), ProfileRestoreGate::State::kNotStarted);
  EXPECT_EQ(gate.Request(profile, base::BindOnce([](bool) {})),
            ProfileRestoreGate::RequestDisposition::kStartRestore);
}

TEST(ProfileRestoreGateTest, CompletedRequestsDoNotQueueOrRematerialize) {
  ProfileRestoreGate gate;
  const ProfileKey profile("aaaaaaaa-1111-4111-8111-111111111111");
  int materializations = 0;
  bool host_bound = false;
  auto prepare = [&]() {
    return base::BindOnce(
        [](int* materializations, bool* host_bound, bool success) {
          ASSERT_TRUE(success);
          if (!*host_bound) {
            ++*materializations;
            *host_bound = true;
          }
        },
        &materializations, &host_bound);
  };
  EXPECT_EQ(gate.Request(profile, prepare()),
            ProfileRestoreGate::RequestDisposition::kStartRestore);
  EXPECT_EQ(gate.Request(profile, prepare()),
            ProfileRestoreGate::RequestDisposition::kQueued);
  auto waiters = gate.Complete(profile);
  ASSERT_EQ(waiters.size(), 2u);
  for (auto& waiter : waiters) {
    std::move(waiter).Run(true);
  }
  EXPECT_EQ(materializations, 1);

  EXPECT_EQ(gate.Request(profile, prepare()),
            ProfileRestoreGate::RequestDisposition::kCompleted);
  EXPECT_TRUE(gate.Complete(profile).empty());
  EXPECT_EQ(materializations, 1);
}

TEST(ProfileRestoreGateTest, StartupCompletionBeforePrepareLatchesCompleted) {
  ProfileRestoreGate gate;
  const ProfileKey profile("aaaaaaaa-1111-4111-8111-111111111111");
  EXPECT_TRUE(gate.Complete(profile).empty());
  EXPECT_EQ(gate.state(profile), ProfileRestoreGate::State::kCompleted);

  bool called = false;
  EXPECT_EQ(
      gate.Request(
          profile,
          base::BindOnce(
              [](bool* called, bool success) {
                EXPECT_TRUE(success);
                *called = true;
              },
              &called)),
      ProfileRestoreGate::RequestDisposition::kCompleted);
  EXPECT_TRUE(called);
}

}  // namespace
}  // namespace tangent::workspace
