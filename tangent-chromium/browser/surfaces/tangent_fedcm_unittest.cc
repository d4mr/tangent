// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_fedcm.h"

#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/tabs/public/mock_tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image_unittest_util.h"

namespace tangent::surfaces {
namespace {
using Controller = content::IdentityRequestDialogController;
constexpr auto kMode = blink::mojom::RpMode::kPassive;
constexpr auto kContext = blink::mojom::RpContext::kSignIn;

class TangentFedCmTest : public ChromeRenderViewHostTestHarness,
                         public AccountSelectionView::Delegate {
 protected:
  TangentFedCmTest()
      : ChromeRenderViewHostTestHarness(
            content::BrowserTaskEnvironment::TimeSource::MOCK_TIME) {}
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("https://rp.test/"));
    web_contents()->WasShown();
    ON_CALL(tab_, GetContents()).WillByDefault(testing::Return(web_contents()));
    view_ = CreateFedCmAccountSelectionView(this, &tab_);
    meta_.config_url = GURL("https://idp.test/config");
    meta_.idp_login_url = GURL("https://idp.test/login");
    provider_ = base::MakeRefCounted<content::IdentityProviderData>(
        "idp.test", meta_,
        content::ClientMetadata(GURL(), GURL(), GURL(), gfx::Image()), kContext,
        std::nullopt,
        std::vector<content::IdentityRequestDialogDisclosureField>(), false);
  }
  void TearDown() override {
    view_.reset();
    ChromeRenderViewHostTestHarness::TearDown();
  }
  IdentityRequestAccountPtr MakeAccount(std::string id) {
    auto account = base::MakeRefCounted<Account>(
        id, id + "@test", id, "", "", "", GURL(), "", "",
        std::vector<std::string>(), std::vector<std::string>(),
        std::vector<std::string>(), std::vector<std::string>());
    account->identity_provider = provider_;
    return account;
  }
  FedCmFacts Facts() {
    auto live = TangentTabSurfaces::SurfacesOf(web_contents());
    EXPECT_EQ(live.size(), 1u);
    return live.empty() ? FedCmFacts() : std::get<FedCmFacts>(live[0].facts);
  }
  SurfaceId Present() {
    auto live = TangentTabSurfaces::SurfacesOf(web_contents());
    EXPECT_EQ(live.size(), 1u);
    if (live.empty())
      return SurfaceId(0);
    auto id = live.front().id;
    TangentTabSurfaces::Projected(web_contents(), id);
    task_environment()->FastForwardBy(base::Seconds(1));
    return id;
  }
  bool Choose(SurfaceId id, uint64_t key) {
    return TangentTabSurfaces::Dispatch(web_contents(), id,
                                        {SurfaceAction::kChoose, {key}});
  }
  void OnAccountSelected(const GURL& config,
                         const std::string& id,
                         const Account::LoginState&) override {
    EXPECT_EQ(config, meta_.config_url);
    selected_ = id;
    view_.reset();
  }
  void OnDismiss(Controller::DismissReason) override { ++dismissed_; }
  void OnLoginToIdP(const GURL& config, const GURL& url) override {
    EXPECT_EQ(config, meta_.config_url);
    EXPECT_EQ(url, meta_.idp_login_url);
    ++logins_;
  }
  void OnMoreDetails() override { ++details_; }
  void OnAccountsDisplayed() override { ++displayed_; }
  void OnNativeAppResult(const std::string&) override {}
  void OnNativeAppError(const TokenError&) override {}
  void OnNativeAppLoginFinished() override {}
  gfx::NativeView GetNativeView() override { return {}; }
  content::WebContents* GetWebContents() override { return web_contents(); }
  Controller::PassiveDialogVolume GetPassiveDialogVolume() const override {
    return Controller::PassiveDialogVolume::kDefault;
  }
  tabs::MockTabInterface tab_;
  std::unique_ptr<AccountSelectionView> view_;
  content::RelyingPartyData rp_{u"rp.test", u""};
  content::IdentityProviderMetadata meta_;
  IdentityProviderDataPtr provider_;
  int displayed_ = 0, dismissed_ = 0, logins_ = 0, details_ = 0;
  std::string selected_;
};

TEST_F(TangentFedCmTest, HiddenPickerAndDisclosureRevokeOldAnswers) {
  auto a = MakeAccount("first");
  auto b = MakeAccount("second");
  b->fields = {content::IdentityRequestDialogDisclosureField::kEmail};
  web_contents()->WasHidden();
  ASSERT_TRUE(view_->Show(rp_, {provider_}, {a, b}, kMode, {}));
  auto hidden = Present();
  EXPECT_EQ(displayed_, 0);
  EXPECT_FALSE(Choose(hidden, 1));
  view_->SetCanShowUi(false);
  web_contents()->WasShown();
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(web_contents()).empty());
  view_->SetCanShowUi(true);
  auto picker = Present();
  EXPECT_EQ(displayed_, 1);
  EXPECT_FALSE(Choose(hidden, 1));
  EXPECT_FALSE(Choose(picker, 3));
  EXPECT_TRUE(Choose(picker, 2));
  EXPECT_TRUE(selected_.empty());
  EXPECT_FALSE(Choose(picker, 1));
  // The way back to the list, and to the account again.
  auto disclosure = Present();
  EXPECT_EQ(Facts().shares, std::vector<uint32_t>{1});
  ASSERT_EQ(Facts().others.size(), 1u);
  EXPECT_TRUE(Choose(disclosure, Facts().others[0].key));
  picker = Present();
  ASSERT_EQ(Facts().accounts.size(), 2u);
  EXPECT_TRUE(Choose(picker, Facts().accounts[1].key));
  disclosure = Present();
  EXPECT_EQ(displayed_, 1);
  EXPECT_TRUE(Choose(disclosure, Facts().continue_key));
  EXPECT_EQ(selected_, "second");
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(web_contents()).empty());
}

TEST_F(TangentFedCmTest, MismatchVerificationAndError) {
  ASSERT_TRUE(
      view_->ShowFailureDialog(rp_, "idp.test", kContext, kMode, meta_));
  EXPECT_TRUE(Choose(Present(), 1));
  EXPECT_EQ(logins_, 1);
  ASSERT_TRUE(view_->ShowVerifyingDialog(rp_, provider_, MakeAccount("Ada"),
                                         Account::SignInMode::kAuto, kMode));
  EXPECT_FALSE(Choose(Present(), 1));
  EXPECT_EQ(displayed_, 1);
  EXPECT_EQ(Facts().accounts.front().key, 0u);
  ASSERT_TRUE(view_->ShowErrorDialog(
      rp_, "idp.test", kContext, kMode, meta_,
      TokenError{"invalid_request", GURL("https://idp.test/error")}));
  EXPECT_TRUE(Choose(Present(), Facts().details_key));
  EXPECT_EQ(details_, 1);
  EXPECT_EQ(dismissed_, 1);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(web_contents()).empty());
}

TEST_F(TangentFedCmTest, FilteredAccountAndEarlyInputAreRejected) {
  auto filtered = MakeAccount("filtered");
  filtered->is_filtered_out = true;
  ASSERT_TRUE(view_->Show(rp_, {provider_}, {filtered, MakeAccount("allowed")},
                          kMode, {}));
  auto live = TangentTabSurfaces::SurfacesOf(web_contents());
  ASSERT_EQ(live.size(), 1u);
  auto id = live.front().id;
  TangentTabSurfaces::Projected(web_contents(), id);
  EXPECT_FALSE(Choose(id, 1));
  EXPECT_FALSE(Choose(Present(), 2));
  EXPECT_EQ(displayed_, 1);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(web_contents(), id,
                                           SurfaceAction::kDismiss));
  EXPECT_EQ(dismissed_, 1);
  EXPECT_TRUE(selected_.empty());
}

TEST_F(TangentFedCmTest, AccountsCarryPicturesAndTheLastUsedGoesFirst) {
  auto plain = MakeAccount("plain");
  auto last = MakeAccount("last");
  last->last_used_timestamp = base::Time::Now();
  last->decoded_picture = gfx::test::CreateImage(200, 120);
  ASSERT_TRUE(view_->Show(rp_, {provider_}, {plain, last}, kMode, {}));
  auto facts = Facts();
  ASSERT_EQ(facts.accounts.size(), 2u);
  EXPECT_EQ(facts.accounts[0].name, "last");
  EXPECT_TRUE(facts.accounts[0].last_used);
  EXPECT_FALSE(facts.accounts[1].last_used);
  EXPECT_TRUE(facts.accounts[1].picture_png.empty());
  const SkBitmap picture =
      gfx::PNGCodec::Decode(facts.accounts[0].picture_png);
  EXPECT_EQ(picture.width(), 96);
  EXPECT_EQ(picture.height(), 96);
}

TEST_F(TangentFedCmTest, OneAccountIsAgreedToInOneStep) {
  auto account = MakeAccount("ada");
  account->given_name = "Ada";
  ASSERT_TRUE(view_->Show(rp_, {provider_}, {account},
                          blink::mojom::RpMode::kActive, {}));
  auto sheet = Present();
  auto facts = Facts();
  EXPECT_EQ(facts.state, FedCmFacts::State::kConfirm);
  EXPECT_EQ(facts.first_name, "Ada");
  EXPECT_TRUE(facts.shares.empty());
  ASSERT_EQ(facts.others.size(), 1u);
  EXPECT_EQ(displayed_, 1);
  EXPECT_TRUE(Choose(sheet, facts.others[0].key));
  EXPECT_EQ(logins_, 1);
  EXPECT_TRUE(Choose(sheet, facts.continue_key));
  EXPECT_EQ(selected_, "ada");
}

TEST_F(TangentFedCmTest, AFrameOfAnotherSiteNamesBoth) {
  content::RelyingPartyData framed{u"page.test", u"frame.test"};
  ASSERT_TRUE(view_->Show(framed, {provider_}, {MakeAccount("ada")}, kMode, {}));
  EXPECT_EQ(Facts().site, "frame.test");
  EXPECT_EQ(Facts().embedder, "page.test");
}

TEST_F(TangentFedCmTest, NavigationEndsLoadingExactlyOnce) {
  ASSERT_TRUE(view_->ShowLoadingDialog(rp_, "idp.test", kContext,
                                       blink::mojom::RpMode::kActive));
  auto loading = Present();
  NavigateAndCommit(GURL("https://other.test/"));
  EXPECT_EQ(dismissed_, 1);
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(web_contents(), loading,
                                            SurfaceAction::kDismiss));
}
}  // namespace
}  // namespace tangent::surfaces
