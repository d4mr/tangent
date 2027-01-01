// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_download_warning.h"

#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/files/file_path.h"
#include "chrome/browser/download/download_commands.h"
#include "chrome/browser/download/download_item_model.h"
#include "chrome/browser/download/download_ui_model.h"
#include "chrome/browser/ui/download/download_bubble_security_view_info.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/download/public/common/download_danger_type.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/mock_download_item.h"
#include "content/public/browser/download_item_utils.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

using ::testing::NiceMock;
using ::testing::Return;
using ::testing::ReturnRefOfCopy;

class TangentDownloadWarningTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("http://a.test/"));
    ON_CALL(item_, GetGuid()).WillByDefault(ReturnRefOfCopy(std::string("g")));
    ON_CALL(item_, GetURL())
        .WillByDefault(ReturnRefOfCopy(GURL("http://a.test/setup.pkg")));
    ON_CALL(item_, GetFileNameToReportUser())
        .WillByDefault(Return(base::FilePath(FILE_PATH_LITERAL("setup.pkg"))));
    ON_CALL(item_, GetState())
        .WillByDefault(Return(download::DownloadItem::IN_PROGRESS));
    ON_CALL(item_, GetInsecureDownloadStatus())
        .WillByDefault(
            Return(download::DownloadItem::InsecureDownloadStatus::SAFE));
  }

  void TearDown() override {
    warnings_.Clear();
    ChromeRenderViewHostTestHarness::TearDown();
  }

  // Makes the item held as a dangerous file type, started from the harness
  // tab, and tells the warnings.
  void HoldAsDangerous() {
    content::DownloadItemUtils::AttachInfoForTesting(&item_, profile(),
                                                     web_contents());
    ON_CALL(item_, IsDangerous()).WillByDefault(Return(true));
    ON_CALL(item_, GetDangerType())
        .WillByDefault(Return(download::DOWNLOAD_DANGER_TYPE_DANGEROUS_FILE));
    warnings_.Sync(&item_);
  }

  // The user kept it: Chromium validates the item and it stops waiting.
  void Validate() {
    ON_CALL(item_, IsDangerous()).WillByDefault(Return(false));
    ON_CALL(item_, GetDangerType())
        .WillByDefault(Return(download::DOWNLOAD_DANGER_TYPE_USER_VALIDATED));
    warnings_.Sync(&item_);
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  DownloadWarningFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = std::get_if<DownloadWarningFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : DownloadWarningFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    return TangentTabSurfaces::Dispatch(web_contents(), Live().at(0).id,
                                        answer);
  }

  uint64_t ActionKey(const DownloadWarningFacts& facts, size_t index) {
    return facts.actions.at(index).key;
  }

  NiceMock<download::MockDownloadItem> item_;
  DownloadWarnings warnings_;
};

TEST_F(TangentDownloadWarningTest, AHeldDownloadPublishesChromiumsWarning) {
  HoldAsDangerous();
  const DownloadWarningFacts facts = Facts();
  EXPECT_EQ(facts.file_name, "setup.pkg");
  EXPECT_FALSE(facts.summary.empty());
  // A dangerous file type: discard (primary), then keep.
  ASSERT_EQ(facts.actions.size(), 2u);
  EXPECT_NE(facts.actions[0].key, facts.actions[1].key);
  EXPECT_FALSE(facts.actions[0].label.empty());
  EXPECT_FALSE(facts.actions[1].label.empty());

  // Updates while it waits never mint a second card.
  warnings_.Sync(&item_);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentDownloadWarningTest, ADownloadThatDoesNotWaitHasNoCard) {
  content::DownloadItemUtils::AttachInfoForTesting(&item_, profile(),
                                                   web_contents());
  warnings_.Sync(&item_);
  EXPECT_TRUE(Live().empty());

  // Dangerous but already finished or cancelled: nothing left to decide.
  ON_CALL(item_, IsDangerous()).WillByDefault(Return(true));
  ON_CALL(item_, GetState())
      .WillByDefault(Return(download::DownloadItem::CANCELLED));
  warnings_.Sync(&item_);
  EXPECT_TRUE(Live().empty());
}

// A row offers what the card does, and a file Chromium will not keep cannot be
// kept from it either.
TEST_F(TangentDownloadWarningTest, ARowTakesOnlyWhatTheWarningOffers) {
  EXPECT_FALSE(warnings_.Describe(&item_).can_discard);
  EXPECT_FALSE(warnings_.Answer(&item_, /*keep=*/false));
  HoldAsDangerous();
  const HeldDownload held = warnings_.Describe(&item_);
  EXPECT_TRUE(held.can_keep);
  EXPECT_TRUE(held.can_discard);
  EXPECT_EQ(held.reason, Facts().summary);
  EXPECT_CALL(item_, ValidateDangerousDownload());
  EXPECT_TRUE(warnings_.Answer(&item_, /*keep=*/true));

  warnings_.Forget(&item_);
  ON_CALL(item_, GetDangerType())
      .WillByDefault(Return(download::DOWNLOAD_DANGER_TYPE_DANGEROUS_CONTENT));
  warnings_.Sync(&item_);
  EXPECT_TRUE(warnings_.Describe(&item_).can_discard);
  EXPECT_FALSE(warnings_.Describe(&item_).can_keep);
  EXPECT_FALSE(warnings_.Answer(&item_, /*keep=*/true));
}

TEST_F(TangentDownloadWarningTest, DiscardRemovesTheDownload) {
  HoldAsDangerous();
  EXPECT_CALL(item_, Remove());
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {ActionKey(Facts(), 0)}}));
  // Chromium then removes the item, which ends the warning.
  warnings_.Forget(&item_);
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentDownloadWarningTest, KeepValidatesTheDownloadAndEndsTheCard) {
  HoldAsDangerous();
  EXPECT_CALL(item_, ValidateDangerousDownload());
  EXPECT_CALL(item_, Remove()).Times(0);
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {ActionKey(Facts(), 1)}}));
  Validate();
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentDownloadWarningTest, RejectsAnswersItDoesNotTake) {
  HoldAsDangerous();
  EXPECT_CALL(item_, Remove()).Times(0);
  EXPECT_CALL(item_, ValidateDangerousDownload()).Times(0);
  const DownloadWarningFacts facts = Facts();
  for (SurfaceAction action :
       {SurfaceAction::kAllow, SurfaceAction::kAllowOnce, SurfaceAction::kDeny,
        SurfaceAction::kDismiss, SurfaceAction::kRescan,
        SurfaceAction::kOpenSettings}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_FALSE(Answer(SurfaceAnswer(Credentials{u"a", u"b"})));
  // A key no button offers, an empty choice, and two at once.
  uint64_t unoffered = 1;
  while (unoffered == facts.actions[0].key ||
         unoffered == facts.actions[1].key) {
    ++unoffered;
  }
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {unoffered}}));
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {}}));
  EXPECT_FALSE(Answer(
      {SurfaceAction::kChoose, {facts.actions[0].key, facts.actions[1].key}}));
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentDownloadWarningTest, WithNoTabToShowOnNothingIsDecided) {
  // No originating tab and no Tangent window (the unit harness has no
  // display contexts): nowhere to draw the card, and nothing is decided for
  // the user. The item stays as Chromium holds it.
  content::DownloadItemUtils::AttachInfoForTesting(&item_, profile(), nullptr);
  ON_CALL(item_, IsDangerous()).WillByDefault(Return(true));
  ON_CALL(item_, GetDangerType())
      .WillByDefault(Return(download::DOWNLOAD_DANGER_TYPE_DANGEROUS_FILE));
  EXPECT_CALL(item_, Remove()).Times(0);
  EXPECT_CALL(item_, ValidateDangerousDownload()).Times(0);
  EXPECT_CALL(item_, Cancel(testing::_)).Times(0);
  warnings_.Sync(&item_);
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentDownloadWarningTest, AButtonThatNeedsAPasswordIsNotOffered) {
  content::DownloadItemUtils::AttachInfoForTesting(&item_, profile(),
                                                   web_contents());
  ON_CALL(item_, IsDangerous()).WillByDefault(Return(true));
  ON_CALL(item_, GetDangerType())
      .WillByDefault(Return(
          download::DOWNLOAD_DANGER_TYPE_PROMPT_FOR_LOCAL_PASSWORD_SCANNING));
  // The stock page's DEEP_SCAN button here asks for the archive's password
  // first, so the premise of this test is that Chromium offers one.
  DownloadItemModel model(
      &item_, std::make_unique<DownloadUIModel::BubbleStatusTextBuilder>());
  DownloadBubbleSecurityViewInfo info;
  info.InitializeForDownload(model);
  ASSERT_TRUE(info.has_primary_button());
  ASSERT_EQ(info.primary_button().command, DownloadCommands::DEEP_SCAN);

  warnings_.Sync(&item_);
  // Whatever else the card offers, it is never that button (key 3 in
  // tangent_download_warning.cc).
  for (const Surface& surface : Live()) {
    const auto* facts = std::get_if<DownloadWarningFacts>(&surface.facts);
    ASSERT_NE(facts, nullptr);
    for (const DownloadWarningFacts::Action& action : facts->actions) {
      EXPECT_NE(action.key, 3u) << action.label;
    }
  }
  if (!Live().empty()) {
    EXPECT_FALSE(Answer({SurfaceAction::kChoose, {3}}));
  }
}

}  // namespace
}  // namespace tangent::surfaces
