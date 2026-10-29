// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_password_save.h"

#include <cstdint>
#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/functional/bind.h"
#include "base/run_loop.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/scoped_feature_list.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/signin/chrome_signin_client_factory.h"
#include "chrome/browser/signin/test_signin_client_builder.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "chrome/browser/ui/passwords/passwords_model_delegate_mock.h"
#include "chrome/browser/ui/ui_features.h"
#include "chrome/grit/generated_resources.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "chrome/test/base/testing_profile.h"
#include "components/password_manager/core/browser/features/password_features.h"
#include "components/password_manager/core/browser/mock_password_feature_manager.h"
#include "components/password_manager/core/browser/password_form.h"
#include "components/password_manager/core/browser/password_manager_test_utils.h"
#include "components/password_manager/core/browser/password_store/test_password_store.h"
#include "components/password_manager/core/browser/password_string.h"
#include "components/password_manager/core/common/password_manager_ui.h"
#include "components/sync/test/test_sync_service.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {
namespace {

using ::testing::_;
using ::testing::InvokeWithoutArgs;
using ::testing::NiceMock;
using ::testing::Return;
using ::testing::ReturnPointee;
using ::testing::ReturnRef;
using State = password_manager::ui::State;

constexpr char kSite[] = "https://example.test/login";

// The adapter's keys (tangent_password_save.cc).
constexpr uint64_t kSave = 1;
constexpr uint64_t kNever = 2;
constexpr uint64_t kNotNow = 3;
constexpr uint64_t kNoThanks = 4;

std::unique_ptr<KeyedService> BuildTestSyncService(content::BrowserContext*) {
  return std::make_unique<syncer::TestSyncService>();
}

std::string Label(int message_id) {
  return base::UTF16ToUTF8(l10n_util::GetStringUTF16(message_id));
}

class TangentPasswordSaveTest : public ChromeRenderViewHostTestHarness {
 protected:
  TangentPasswordSaveTest() {
    // Chromium's default two-button prompt; each variant is opted into.
    features_.InitWithFeatures(
        {}, {features::kThreeButtonPasswordSaveDialog,
             features::kPasswordSaveUpdateDropdownMenuExperiment,
             password_manager::features::
                 kPasswordSaveInContextErrorResolution});
  }

  // What SaveUpdateBubbleController needs from the profile, as its own unit
  // test provides it.
  TestingProfile::TestingFactories GetTestingFactories() const override {
    return {TestingProfile::TestingFactory(
                ChromeSigninClientFactory::GetInstance(),
                base::BindRepeating(&signin::BuildTestSigninClient)),
            TestingProfile::TestingFactory(
                SyncServiceFactory::GetInstance(),
                base::BindRepeating(&BuildTestSyncService)),
            TestingProfile::TestingFactory(
                ProfilePasswordStoreFactory::GetInstance(),
                base::BindRepeating(
                    &password_manager::BuildPasswordStore<
                        content::BrowserContext,
                        password_manager::TestPasswordStore>))};
  }

  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL(kSite));
    pending_.url = GURL(kSite);
    pending_.signon_realm = "https://example.test/";
    pending_.username_value = u"ada";
    pending_.password_value = password_manager::PasswordString(u"s3cret");
    delegate_ = std::make_unique<NiceMock<PasswordsModelDelegateMock>>();
    ON_CALL(*delegate_, GetWebContents()).WillByDefault(Return(web_contents()));
    ON_CALL(*delegate_, GetOrigin())
        .WillByDefault(Return(url::Origin::Create(GURL(kSite))));
    ON_CALL(*delegate_, GetState()).WillByDefault(ReturnPointee(&state_));
    ON_CALL(*delegate_, GetPendingPassword())
        .WillByDefault(ReturnRef(pending_));
    ON_CALL(*delegate_, GetCurrentForms()).WillByDefault(ReturnRef(forms_));
    ON_CALL(*delegate_, GetPasswordFeatureManager())
        .WillByDefault(Return(&feature_manager_));
  }

  void TearDown() override {
    HidePasswordSave(web_contents());
    base::RunLoop().RunUntilIdle();
    delegate_.reset();
    ChromeRenderViewHostTestHarness::TearDown();
  }

  bool Show(State state) {
    state_ = state;
    return ShowPasswordSaveForTesting(web_contents(), delegate_->AsWeakPtr(),
                                      /*user_action=*/false);
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  PasswordSaveFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts =
        live.empty() ? nullptr : std::get_if<PasswordSaveFacts>(&live[0].facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : PasswordSaveFacts();
  }

  std::vector<uint64_t> Keys() {
    std::vector<uint64_t> keys;
    for (const PasswordSaveFacts::Action& action : Facts().actions) {
      keys.push_back(action.key);
    }
    return keys;
  }

  bool Answer(SurfaceAnswer answer) {
    const std::vector<Surface> live = Live();
    return !live.empty() &&
           TangentTabSurfaces::Dispatch(web_contents(), live[0].id, answer);
  }

  PasswordsModelDelegateMock& delegate() { return *delegate_; }

  base::test::ScopedFeatureList features_;
  State state_ = State::INACTIVE_STATE;
  password_manager::PasswordForm pending_;
  std::vector<std::unique_ptr<password_manager::PasswordForm>> forms_;
  NiceMock<password_manager::MockPasswordFeatureManager> feature_manager_;
  std::unique_ptr<PasswordsModelDelegateMock> delegate_;
};

TEST_F(TangentPasswordSaveTest, APendingSaveIsPublishedWithChromiumsButtons) {
  EXPECT_CALL(delegate(), OnBubbleShown());
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  const PasswordSaveFacts facts = Facts();
  EXPECT_FALSE(facts.title.empty());
  EXPECT_EQ(facts.origin, "example.test");
  EXPECT_EQ(facts.username, "ada");
  EXPECT_TRUE(facts.federation.empty());
  ASSERT_EQ(Keys(), (std::vector<uint64_t>{kSave, kNever}));
  EXPECT_EQ(facts.actions[0].label, Label(IDS_PASSWORD_MANAGER_SAVE_BUTTON));
  EXPECT_TRUE(facts.actions[0].prominent);
  EXPECT_EQ(facts.actions[1].label,
            Label(IDS_PASSWORD_MANAGER_BUBBLE_BLOCKLIST_BUTTON));
  EXPECT_FALSE(facts.actions[1].prominent);

  // The password never crosses.
  for (const std::string& text :
       {facts.title, facts.origin, facts.username, facts.actions[0].label,
        facts.actions[1].label}) {
    EXPECT_EQ(text.find("s3cret"), std::string::npos) << text;
  }
}

TEST_F(TangentPasswordSaveTest, APendingUpdateOffersUpdateAndCancel) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_UPDATE_STATE));
  const PasswordSaveFacts facts = Facts();
  ASSERT_EQ(Keys(), (std::vector<uint64_t>{kSave, kNoThanks}));
  EXPECT_EQ(facts.actions[0].label, Label(IDS_PASSWORD_MANAGER_UPDATE_BUTTON));
  EXPECT_EQ(facts.actions[1].label, Label(IDS_PASSWORD_MANAGER_CANCEL_BUTTON));
}

TEST_F(TangentPasswordSaveTest, TheThreeButtonVariantAddsNotNow) {
  base::test::ScopedFeatureList three;
  three.InitAndEnableFeature(features::kThreeButtonPasswordSaveDialog);
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  ASSERT_EQ(Keys(), (std::vector<uint64_t>{kSave, kNotNow, kNever}));
  EXPECT_EQ(Facts().actions[1].label,
            Label(IDS_PASSWORD_MANAGER_CANCEL_BUTTON));
}

TEST_F(TangentPasswordSaveTest, SaveSavesTheUsernameAndCloses) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), SavePassword(std::u16string(u"ada"), _));
  EXPECT_CALL(delegate(), OnBubbleHidden());
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {kSave}}));
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, NeverBlocksTheSiteAndCloses) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), NeverSavePassword());
  EXPECT_CALL(delegate(), SavePassword(_, _)).Times(0);
  EXPECT_CALL(delegate(), OnBubbleHidden());
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {kNever}}));
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, DismissClosesWithoutAnAnswer) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), SavePassword(_, _)).Times(0);
  EXPECT_CALL(delegate(), NeverSavePassword()).Times(0);
  EXPECT_CALL(delegate(), OnBubbleHidden());
  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, OtherPasswordBubblesStayStockAndCloseTheCard) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), OnBubbleHidden());
  EXPECT_FALSE(Show(State::MANAGE_STATE));
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, HideClosesTheCard) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), OnBubbleHidden());
  HidePasswordSave(web_contents());
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, HidingTheTabClosesTheCardAsTheStockBubble) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), SavePassword(_, _)).Times(0);
  EXPECT_CALL(delegate(), OnBubbleHidden());
  web_contents()->WasHidden();
  EXPECT_TRUE(Live().empty());
  base::RunLoop().RunUntilIdle();
  testing::Mock::VerifyAndClearExpectations(&delegate());
}

TEST_F(TangentPasswordSaveTest, AnAnswerThatOpensTheNextPromptKeepsIt) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  const SurfaceId first = Live()[0].id;
  // Chromium asks again from inside the answer: the next card replaces this
  // one and outlives the answer that opened it.
  EXPECT_CALL(delegate(), SavePassword(_, _))
      .WillOnce(InvokeWithoutArgs(
          [this] { EXPECT_TRUE(Show(State::PENDING_PASSWORD_UPDATE_STATE)); }));
  // The answer still has its delegate when it goes on past SavePassword.
  EXPECT_CALL(delegate(), MaybeShowIOSPasswordPromo());
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {kSave}}));
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(Live().size(), 1u);
  EXPECT_NE(Live()[0].id, first);
  EXPECT_EQ(Keys(), (std::vector<uint64_t>{kSave, kNoThanks}));
}

TEST_F(TangentPasswordSaveTest, AHideInsideAnAnswerWaitsForItAndDropsTheNext) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  // The next prompt is asked for, then the tab is hidden, both inside the
  // answer: the answer finishes with its delegate, the card closes after it,
  // and the hide, being later, wins over the prompt.
  EXPECT_CALL(delegate(), SavePassword(_, _)).WillOnce(InvokeWithoutArgs([this] {
    EXPECT_TRUE(Show(State::PENDING_PASSWORD_UPDATE_STATE));
    HidePasswordSave(web_contents());
  }));
  EXPECT_CALL(delegate(), MaybeShowIOSPasswordPromo());
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {kSave}}));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentPasswordSaveTest, RejectsAnswersThePromptDoesNotOffer) {
  ASSERT_TRUE(Show(State::PENDING_PASSWORD_STATE));
  EXPECT_CALL(delegate(), SavePassword(_, _)).Times(0);
  EXPECT_CALL(delegate(), NeverSavePassword()).Times(0);
  for (SurfaceAction action :
       {SurfaceAction::kAllow, SurfaceAction::kAllowOnce, SurfaceAction::kDeny,
        SurfaceAction::kRescan, SurfaceAction::kOpenSettings,
        SurfaceAction::kFollowLink, SurfaceAction::kFindNext,
        SurfaceAction::kFindPrevious, SurfaceAction::kOpen,
        SurfaceAction::kClose, SurfaceAction::kDone}) {
    EXPECT_FALSE(Answer(action));
  }
  // Not Now and No Thanks are not this variant's buttons (their controller
  // calls CHECK the state); unknown keys and two at once are refused too.
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {kNotNow}}));
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {kNoThanks}}));
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {99}}));
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {kSave, kNever}}));
  EXPECT_FALSE(Answer(SurfaceAnswer(Credentials{u"a", u"b"})));
  EXPECT_FALSE(Answer(SurfaceAnswer(FindQuery{u"x"})));
  EXPECT_EQ(Live().size(), 1u);
}

}  // namespace
}  // namespace tangent::surfaces
