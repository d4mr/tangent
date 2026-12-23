// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_restore_attempt.h"

#include <memory>
#include <string>

#include "base/functional/bind.h"
#include "base/uuid.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/test/base/testing_browser_process.h"
#include "chrome/test/base/testing_profile.h"
#include "chrome/test/base/testing_profile_manager.h"
#include "content/public/test/browser_task_environment.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

// The attempt is given a null profile: its gate answers are no-ops, so these
// tests see only the read watch. The services read from belong to real
// testing profiles, as in SessionServiceTest.
class TangentSessionRestoreAttemptTest : public testing::Test {
 protected:
  void SetUp() override {
    profile_manager_ = std::make_unique<TestingProfileManager>(
        TestingBrowserProcess::GetGlobal());
    ASSERT_TRUE(profile_manager_->SetUp());
    first_ = std::make_unique<SessionService>(
        profile_manager_->CreateTestingProfile(NewProfileId()));
    second_ = std::make_unique<SessionService>(
        profile_manager_->CreateTestingProfile(NewProfileId()));
  }

  void TearDown() override {
    first_.reset();
    second_.reset();
    task_environment_.RunUntilIdle();
  }

  // Tangent opens only profile folders that are named with an ID.
  static std::string NewProfileId() {
    return base::Uuid::GenerateRandomV4().AsLowercaseString();
  }

  base::OnceClosure CountEnd() {
    return base::BindOnce([](int* ends) { ++*ends; }, &ends_);
  }

  void Destroy(std::unique_ptr<SessionService>& service) {
    service.reset();
    task_environment_.RunUntilIdle();
  }

  content::BrowserTaskEnvironment task_environment_;
  std::unique_ptr<TestingProfileManager> profile_manager_;
  std::unique_ptr<SessionService> first_;
  std::unique_ptr<SessionService> second_;
  int ends_ = 0;
};

// A service destroyed under its read ends the restore once, and processing
// then restores nothing, however many watched services go away.
TEST_F(TangentSessionRestoreAttemptTest, ALostReadEndsTheRestoreOnce) {
  SessionRestoreAttempt attempt(/*profile=*/nullptr, CountEnd());
  attempt.WatchRead(first_.get());
  attempt.WatchRead(second_.get());

  Destroy(first_);
  EXPECT_EQ(ends_, 1);
  Destroy(second_);
  EXPECT_EQ(ends_, 1);

  const SessionRestoreAttempt::Processing processing =
      attempt.BeginProcessing(/*read_error=*/false);
  EXPECT_TRUE(processing.read_lost());
}

// Once processing begins every read is in: a later destruction is not a lost
// read and ends nothing.
TEST_F(TangentSessionRestoreAttemptTest, ProcessingStopsWatchingTheReads) {
  SessionRestoreAttempt attempt(/*profile=*/nullptr, CountEnd());
  attempt.WatchRead(first_.get());
  {
    const SessionRestoreAttempt::Processing processing =
        attempt.BeginProcessing(/*read_error=*/true);
    EXPECT_FALSE(processing.read_lost());
  }

  Destroy(first_);
  EXPECT_EQ(ends_, 0);
}

// A service the attempt never read from is not its concern.
TEST_F(TangentSessionRestoreAttemptTest, AnUnwatchedServiceEndsNothing) {
  SessionRestoreAttempt attempt(/*profile=*/nullptr, CountEnd());
  attempt.WatchRead(first_.get());

  Destroy(second_);
  EXPECT_EQ(ends_, 0);

  const SessionRestoreAttempt::Processing processing =
      attempt.BeginProcessing(/*read_error=*/false);
  EXPECT_FALSE(processing.read_lost());
}

}  // namespace
}  // namespace tangent
