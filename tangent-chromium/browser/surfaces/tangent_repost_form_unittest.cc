// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_repost_form.h"

#include <string>
#include <variant>
#include <vector>

#include "base/run_loop.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/strings/grit/components_strings.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_delegate.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

// Chromium's real path: NavigationController::Reload notifies observers, holds
// the reload pending, and asks its delegate to warn.
class WarningDelegate : public content::WebContentsDelegate {
 public:
  bool ShowRepostFormWarningDialog(content::WebContents* source) override {
    ShowRepostFormWarningForTesting(source);
    return true;
  }
};

class TangentRepostFormTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    web_contents()->SetDelegate(&delegate_);
    NavigateAndCommit(GURL("https://a.test/submit"));
    controller().GetLastCommittedEntry()->SetHasPostData(true);
  }

  void TearDown() override {
    if (web_contents()) {
      web_contents()->SetDelegate(nullptr);
    }
    ChromeRenderViewHostTestHarness::TearDown();
  }

  content::NavigationController& controller() {
    return web_contents()->GetController();
  }

  void ReloadPostPage() {
    controller().Reload(content::ReloadType::NORMAL,
                        /*check_for_repost=*/true);
  }

  std::vector<Surface> Cards() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  bool Answer(SurfaceAction action) {
    return TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                        action);
  }

  WarningDelegate delegate_;
};

TEST_F(TangentRepostFormTest, ReloadingAPostPageAsksInChromiumsWords) {
  ReloadPostPage();

  ASSERT_EQ(Cards().size(), 1u);
  const auto card = std::get<InfoBarFacts>(Cards().front().facts);
  EXPECT_EQ(card.title, l10n_util::GetStringUTF8(IDS_HTTP_POST_WARNING_TITLE));
  EXPECT_EQ(card.message, l10n_util::GetStringUTF8(IDS_HTTP_POST_WARNING));
  EXPECT_EQ(card.ok_label,
            l10n_util::GetStringUTF8(IDS_HTTP_POST_WARNING_RESEND));
  EXPECT_EQ(card.cancel_label, l10n_util::GetStringUTF8(IDS_CANCEL));
  EXPECT_TRUE(card.closeable);
  EXPECT_EQ(controller().GetPendingEntry(), nullptr)
      << "asking must not send the form";
}

TEST_F(TangentRepostFormTest, ContinueSendsTheFormAgain) {
  ReloadPostPage();

  EXPECT_TRUE(Answer(SurfaceAction::kAllow));

  EXPECT_TRUE(Cards().empty());
  EXPECT_NE(controller().GetPendingEntry(), nullptr);
}

TEST_F(TangentRepostFormTest, CancelAndDismissLeaveThePageAlone) {
  for (SurfaceAction action : {SurfaceAction::kDeny, SurfaceAction::kDismiss}) {
    ReloadPostPage();
    EXPECT_TRUE(Answer(action));
    EXPECT_TRUE(Cards().empty());
    EXPECT_EQ(controller().GetPendingEntry(), nullptr);
    // The pending reload is gone: a late continue sends nothing.
    controller().ContinuePendingReload();
    EXPECT_EQ(controller().GetPendingEntry(), nullptr);
  }
}

TEST_F(TangentRepostFormTest, ActionsOutsideItsSubsetAreRejected) {
  ReloadPostPage();
  for (SurfaceAction action :
       {SurfaceAction::kAllowOnce, SurfaceAction::kRescan,
        SurfaceAction::kOpenSettings, SurfaceAction::kFollowLink,
        SurfaceAction::kFindNext, SurfaceAction::kOpen, SurfaceAction::kClose,
        SurfaceAction::kDone}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_EQ(Cards().size(), 1u);
  EXPECT_EQ(controller().GetPendingEntry(), nullptr);
}

TEST_F(TangentRepostFormTest, ASecondReloadReplacesTheQuestion) {
  ReloadPostPage();
  const SurfaceId first = Cards().front().id;

  ReloadPostPage();

  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_NE(Cards().front().id, first) << "a new question must re-arm the card";
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(web_contents(), first,
                                            SurfaceAction::kAllow));
  EXPECT_EQ(controller().GetPendingEntry(), nullptr);

  // The replacement still answers for the reload that is pending now.
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_NE(controller().GetPendingEntry(), nullptr);
}

TEST_F(TangentRepostFormTest, APageStartingToLoadEndsTheQuestion) {
  ReloadPostPage();
  ASSERT_EQ(Cards().size(), 1u);

  NavigateAndCommit(GURL("https://b.test/"));

  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentRepostFormTest, ClosingTheTabWithTheCardUpIsClean) {
  ReloadPostPage();
  ASSERT_EQ(Cards().size(), 1u);
  web_contents()->SetDelegate(nullptr);

  DeleteContents();

  base::RunLoop().RunUntilIdle();
}

TEST_F(TangentRepostFormTest, ContentsOutsideATabKeepTheStockDialog) {
  EXPECT_FALSE(ShowRepostFormWarning(web_contents()));
  EXPECT_TRUE(Cards().empty());
}

}  // namespace
}  // namespace tangent::surfaces
