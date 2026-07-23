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
  const ProfileKey profile("Default");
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
      gate.Complete(profile, true);
  ASSERT_EQ(waiters.size(), 2u);
  for (auto& waiter : waiters) {
    std::move(waiter).Run(true);
  }
  EXPECT_EQ(completed, (std::vector<int>{1, 2}));
  EXPECT_EQ(gate.state(profile),
            ProfileRestoreGate::State::kCompleted);
}

TEST(ProfileRestoreGateTest, FailureIsRetryable) {
  ProfileRestoreGate gate;
  const ProfileKey profile("Profile 1");
  std::optional<bool> first_result;
  EXPECT_EQ(
      gate.Request(
          profile,
          base::BindOnce(
              [](std::optional<bool>* result, bool success) {
                *result = success;
              },
              &first_result)),
      ProfileRestoreGate::RequestDisposition::kStartRestore);
  auto failed = gate.Complete(profile, false);
  ASSERT_EQ(failed.size(), 1u);
  std::move(failed.front()).Run(false);
  EXPECT_EQ(first_result, false);
  EXPECT_EQ(gate.state(profile),
            ProfileRestoreGate::State::kNotStarted);

  EXPECT_EQ(gate.Request(profile, base::BindOnce([](bool) {})),
            ProfileRestoreGate::RequestDisposition::kStartRestore);

  ProfileRestoreGate pre_request_failure;
  EXPECT_TRUE(pre_request_failure.Complete(profile, false).empty());
  EXPECT_TRUE(pre_request_failure.has_profile(profile));
  EXPECT_EQ(pre_request_failure.Request(profile, base::BindOnce([](bool) {})),
            ProfileRestoreGate::RequestDisposition::kStartRestore);
}

TEST(ProfileRestoreGateTest, CompletedRequestsDoNotQueueOrRematerialize) {
  ProfileRestoreGate gate;
  const ProfileKey profile("Default");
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
  auto waiters = gate.Complete(profile, true);
  ASSERT_EQ(waiters.size(), 2u);
  for (auto& waiter : waiters) {
    std::move(waiter).Run(true);
  }
  EXPECT_EQ(materializations, 1);

  EXPECT_EQ(gate.Request(profile, prepare()),
            ProfileRestoreGate::RequestDisposition::kCompleted);
  EXPECT_TRUE(gate.Complete(profile, true).empty());
  EXPECT_EQ(materializations, 1);
}

TEST(ProfileRestoreGateTest, StartupCompletionBeforePrepareLatchesCompleted) {
  ProfileRestoreGate gate;
  const ProfileKey profile("Default");
  EXPECT_TRUE(gate.Complete(profile, true).empty());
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
