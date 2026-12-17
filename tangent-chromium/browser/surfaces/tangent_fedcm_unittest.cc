// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_fedcm.h"

#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/tabs/public/mock_tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"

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
  auto disclosure = Present();
  EXPECT_EQ(displayed_, 1);
  EXPECT_TRUE(Choose(disclosure, 1));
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
  ASSERT_TRUE(view_->ShowErrorDialog(
      rp_, "idp.test", kContext, kMode, meta_,
      TokenError{"invalid_request", GURL("https://idp.test/error")}));
  EXPECT_TRUE(Choose(Present(), 1));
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
