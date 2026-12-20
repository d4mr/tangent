// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/update/tangent_update_policy.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::updater {
namespace {

LaunchFacts Eligible() {
  LaunchFacts facts;
  facts.bundle_id = "place.tangent.browser.nightly";
  facts.framework_present = true;
  facts.framework_version = kSparkleVersion;
  facts.feed_url = "https://updates.tangent.place/macos/nightly/arm64/appcast.xml";
  facts.public_ed_key = "pfIShU4dEXqPd5ObYNfDBiQWcXozk7estwzTnF9BamQ=";
  facts.verify_before_extraction = true;
  facts.require_signed_feed = true;
  facts.require_feed_bundle_id = true;
  return facts;
}

TEST(TangentUpdatePolicyTest, DownloadProgressAndDismissal) {
  EXPECT_EQ(-1, DownloadPercent(9, 0));
  EXPECT_EQ(0, DownloadPercent(0, 93));
  EXPECT_EQ(33, DownloadPercent(1, 3));
  EXPECT_EQ(50, DownloadPercent(UINT64_MAX / 2, UINT64_MAX));
  EXPECT_EQ(100, DownloadPercent(103, 100));
  for (const auto* phase : {"downloading", "preparing"}) {
    EXPECT_TRUE(MatchesNoticeAction(phase, "12", "12", "dismiss"));
    EXPECT_FALSE(MatchesNoticeAction(phase, "12", "12", "restart"));
    EXPECT_FALSE(MatchesNoticeAction(phase, "12", "12", "check"));
    EXPECT_FALSE(MatchesNoticeAction(phase, "12", "11", "dismiss"));
  }
  EXPECT_TRUE(MatchesNoticeAction("idle", "", "", "check"));
  EXPECT_TRUE(MatchesNoticeAction("up-to-date", "", "", "check"));
  EXPECT_TRUE(MatchesNoticeAction("error", "", "", "check"));
  EXPECT_FALSE(MatchesNoticeAction("checking", "", "", "check"));
  EXPECT_FALSE(MatchesNoticeAction("ready-on-quit", "12", "", "check"));
  EXPECT_FALSE(OffersCheck(Phase::kPreparing, true));
}

TEST(TangentUpdatePolicyTest, NoticePressCannotChangeMeaningBetweenWindows) {
  EXPECT_TRUE(MatchesNoticeAction("available", "12", "12", "download"));
  EXPECT_FALSE(MatchesNoticeAction("ready-on-quit", "12", "12", "download"));
  EXPECT_FALSE(MatchesNoticeAction("ready-on-quit", "13", "12", "restart"));
  EXPECT_TRUE(MatchesNoticeAction("ready-on-quit", "12", "12", "restart"));
  EXPECT_FALSE(MatchesNoticeAction("available", "12", "12", "restart"));
  EXPECT_FALSE(MatchesNoticeAction("installed", "12", "12", "restart"));
  EXPECT_FALSE(MatchesNoticeAction("installed", "12", "12", "dismiss"));
  EXPECT_TRUE(MatchesNoticeAction("installed", "12", "12", "acknowledge"));
  EXPECT_TRUE(MatchesNoticeAction("available", "12", "12", "enable-downloads"));
  EXPECT_FALSE(MatchesNoticeAction("installed", "12", "12", "enable-downloads"));
  EXPECT_FALSE(MatchesNoticeAction("", "", "", "restart"));
}

TEST(TangentUpdatePolicyTest, CompletionNeedsTheExactStagedBuild) {
  EXPECT_FALSE(InstalledStagedBuild("", ""));
  EXPECT_FALSE(InstalledStagedBuild("12", ""));
  EXPECT_FALSE(InstalledStagedBuild("12", "13"));
  EXPECT_TRUE(InstalledStagedBuild("13", "13"));
}

TEST(TangentUpdatePolicyTest, OnlyARandomLowerCaseUuidIsAnInstallId) {
  EXPECT_TRUE(IsInstallId("3f2b8c1e-9a47-4d05-b6e2-0c1d2e3f4a5b"));
  EXPECT_TRUE(IsInstallId("00000000-0000-4000-8000-000000000000"));
  EXPECT_FALSE(IsInstallId(""));
  // Upper case, as NSUUID prints it: the bridge lowers it before storing.
  EXPECT_FALSE(IsInstallId("3F2B8C1E-9A47-4D05-B6E2-0C1D2E3F4A5B"));
  // A version 1 UUID carries a time and a network card address.
  EXPECT_FALSE(IsInstallId("3f2b8c1e-9a47-1d05-b6e2-0c1d2e3f4a5b"));
  EXPECT_FALSE(IsInstallId("3f2b8c1e-9a47-4d05-c6e2-0c1d2e3f4a5b"));
  EXPECT_FALSE(IsInstallId("3f2b8c1e-9a47-4d05-b6e2-0c1d2e3f4a5"));
  EXPECT_FALSE(IsInstallId("3f2b8c1e-9a47-4d05-b6e2-0c1d2e3f4a5b0"));
  EXPECT_FALSE(IsInstallId("3f2b8c1e 9a47 4d05 b6e2 0c1d2e3f4a5b"));
  EXPECT_FALSE(IsInstallId("3f2b8c1e-9a47-4d05-b6e2-0c1d2e3f4a5g"));
  EXPECT_FALSE(IsInstallId("someone@example.com-4d05-b6e2-0c1d2e"));
}

TEST(TangentUpdatePolicyTest, FullyConfiguredBrowserIsEligible) {
  EXPECT_EQ(Refusal::kNone, EvaluateLaunch(Eligible()));
}

// A helper inherits the same bundle, plist and framework as the browser. The
// process type alone must keep it away from Sparkle.
TEST(TangentUpdatePolicyTest, HelperWithConfiguredBundleIsRefused) {
  LaunchFacts facts = Eligible();
  facts.has_process_type = true;
  EXPECT_EQ(Refusal::kNotBrowserProcess, EvaluateLaunch(facts));
}

// run-tangent.sh and browser tests launch the same signed bundle with dev
// switches; the bundle facts are fine but the launch is not.
TEST(TangentUpdatePolicyTest, DevLaunchOfConfiguredBundleIsRefused) {
  LaunchFacts facts = Eligible();
  facts.test_or_dev_launch = true;
  EXPECT_EQ(Refusal::kTestOrDevLaunch, EvaluateLaunch(facts));
}

TEST(TangentUpdatePolicyTest, DevBundleIdentityIsRefused) {
  LaunchFacts facts = Eligible();
  facts.bundle_id = "place.tangent.browser.dev";
  EXPECT_EQ(Refusal::kDevBundle, EvaluateLaunch(facts));
  facts.bundle_id.clear();
  EXPECT_EQ(Refusal::kDevBundle, EvaluateLaunch(facts));
}

// The default (unopted) package carries neither framework nor keys.
TEST(TangentUpdatePolicyTest, UnoptedPackageIsInert) {
  LaunchFacts facts = Eligible();
  facts.framework_present = false;
  EXPECT_EQ(Refusal::kNoFramework, EvaluateLaunch(facts));
}

// Framework present but plist unstamped, and the converse.
TEST(TangentUpdatePolicyTest, FrameworkAndPlistMustAgree) {
  LaunchFacts facts = Eligible();
  facts.feed_url.clear();
  EXPECT_EQ(Refusal::kNoFeed, EvaluateLaunch(facts));
  facts = Eligible();
  facts.public_ed_key.clear();
  EXPECT_EQ(Refusal::kNoPublicKey, EvaluateLaunch(facts));
}

TEST(TangentUpdatePolicyTest, UnreviewedSparkleVersionIsRefused) {
  LaunchFacts facts = Eligible();
  facts.framework_version = "2.10.0";
  EXPECT_EQ(Refusal::kWrongFrameworkVersion, EvaluateLaunch(facts));
}

TEST(TangentUpdatePolicyTest, InsecureFeedIsRefused) {
  LaunchFacts facts = Eligible();
  facts.feed_url = "http://updates.tangent.place/appcast.xml";
  EXPECT_EQ(Refusal::kInsecureFeed, EvaluateLaunch(facts));
  facts.feed_url = "https://updates.tangent.place/macos/stable/arm64/appcast.xml";
  EXPECT_EQ(Refusal::kInsecureFeed, EvaluateLaunch(facts));
  facts.bundle_id = "place.tangent.browser";
  EXPECT_EQ(Refusal::kNone, EvaluateLaunch(facts));
  facts.feed_url = "https://";
  EXPECT_EQ(Refusal::kInsecureFeed, EvaluateLaunch(facts));
}

TEST(TangentUpdatePolicyTest, EveryVerificationKeyIsRequired) {
  for (int missing = 0; missing < 3; ++missing) {
    LaunchFacts facts = Eligible();
    if (missing == 0) facts.verify_before_extraction = false;
    if (missing == 1) facts.require_signed_feed = false;
    if (missing == 2) facts.require_feed_bundle_id = false;
    EXPECT_EQ(Refusal::kWeakVerificationPolicy, EvaluateLaunch(facts))
        << missing;
  }
}

TEST(TangentUpdatePolicyTest, ScheduledFindNeverDownloadsOrSkips) {
  for (auto stage : {FoundStage::kNotDownloaded, FoundStage::kDownloaded}) {
    EXPECT_EQ(FoundAction::kDismiss, ActionForFoundUpdate(stage, false));
    EXPECT_EQ(FoundAction::kDownload, ActionForFoundUpdate(stage, true));
  }
}

TEST(TangentUpdatePolicyTest, StagedOfferWaitsForExplicitChoice) {
  for (bool manual : {true, false}) {
    EXPECT_EQ(FoundAction::kOfferRestart,
              ActionForFoundUpdate(FoundStage::kInstalling, manual));
  }
  for (auto phase : {Phase::kReadyOnQuit, Phase::kRestarting,
                     Phase::kWaitingForQuit, Phase::kQuitRequested}) {
    EXPECT_TRUE(HasStagedSession(phase));
    EXPECT_FALSE(OffersCheck(phase, true));
    EXPECT_EQ(phase == Phase::kWaitingForQuit,
              MatchesNoticeAction(PhaseName(phase), "12", "12", "retry-quit"));
    EXPECT_EQ(phase == Phase::kReadyOnQuit,
              MatchesNoticeAction(PhaseName(phase), "12", "12", "restart"));
    EXPECT_FALSE(MatchesNoticeAction(PhaseName(phase), "12", "11", "retry-quit"));
  }
}

TEST(TangentUpdatePolicyTest, MenuOffersFollowOnePhase) {
  EXPECT_TRUE(OffersRestart(Phase::kReadyOnQuit));
  EXPECT_FALSE(OffersRestart(Phase::kRestarting));
  EXPECT_FALSE(OffersRestart(Phase::kAvailable));
  EXPECT_TRUE(OffersCheck(Phase::kIdle, true));
  EXPECT_TRUE(OffersCheck(Phase::kAvailable, true));
  EXPECT_TRUE(OffersCheck(Phase::kError, true));
  EXPECT_FALSE(OffersCheck(Phase::kIdle, false));
  EXPECT_FALSE(OffersCheck(Phase::kDownloading, true));
  EXPECT_FALSE(OffersCheck(Phase::kReadyOnQuit, true));
}

}  // namespace
}  // namespace tangent::updater
