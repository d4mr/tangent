// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_hung_renderer.h"

#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
#include "chrome/grit/generated_resources.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/render_view_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/mock_render_process_host.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

class TangentHungRendererTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("https://a.test/"));
  }

  content::RenderWidgetHost* widget() {
    return web_contents()->GetPrimaryMainFrame()->GetRenderWidgetHost();
  }

  void Show() {
    ShowHungRendererForTesting(
        web_contents(), widget(),
        base::BindLambdaForTesting([this] { ++restarts_; }));
  }

  std::vector<Surface> Cards() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  bool Answer(SurfaceAction action) {
    return TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                        action);
  }

  bool ProcessWasShutDown() {
    return web_contents()->GetPrimaryMainFrame()->GetProcess()
        ->ShutdownRequested();
  }

  int restarts_ = 0;
};

TEST_F(TangentHungRendererTest, CardAsksInChromiumsWords) {
  Show();

  EXPECT_TRUE(IsShowingHungRenderer(web_contents()));
  ASSERT_EQ(Cards().size(), 1u);
  const auto card = std::get<InfoBarFacts>(Cards().front().facts);
  EXPECT_EQ(card.title, base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
                            IDS_BROWSER_HANGMONITOR_RENDERER_TITLE, 1)));
  EXPECT_EQ(card.message, base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
                              IDS_BROWSER_HANGMONITOR_RENDERER, 1)));
  EXPECT_EQ(card.ok_label,
            l10n_util::GetStringUTF8(IDS_BROWSER_HANGMONITOR_RENDERER_WAIT));
  EXPECT_EQ(card.cancel_label,
            base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
                IDS_BROWSER_HANGMONITOR_RENDERER_END, 1)));
  EXPECT_FALSE(card.closeable) << "the stock dialog has no X";
  EXPECT_EQ(restarts_, 0);
}

TEST_F(TangentHungRendererTest, WaitRestartsTheHangMonitor) {
  Show();

  EXPECT_TRUE(Answer(SurfaceAction::kAllow));

  EXPECT_EQ(restarts_, 1);
  EXPECT_TRUE(Cards().empty());
  EXPECT_FALSE(IsShowingHungRenderer(web_contents()));
  EXPECT_FALSE(ProcessWasShutDown());
}

// The surface audit's answer for a card no window can show must never kill a
// page the user did not see a question about.
TEST_F(TangentHungRendererTest, DismissWaitsAndNeverKills) {
  Show();

  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));

  EXPECT_EQ(restarts_, 1);
  EXPECT_TRUE(Cards().empty());
  EXPECT_FALSE(ProcessWasShutDown());
}

TEST_F(TangentHungRendererTest, ExitEndsTheRenderer) {
  Show();

  EXPECT_TRUE(Answer(SurfaceAction::kDeny));

  EXPECT_TRUE(ProcessWasShutDown());
  EXPECT_EQ(restarts_, 0);
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentHungRendererTest, ARendererThatRespondsEndsTheCardWithNoAction) {
  Show();

  HideHungRenderer(web_contents(), widget());

  EXPECT_TRUE(Cards().empty());
  EXPECT_FALSE(IsShowingHungRenderer(web_contents()));
  EXPECT_EQ(restarts_, 0);
  EXPECT_FALSE(ProcessWasShutDown());
}

TEST_F(TangentHungRendererTest, AnotherWidgetRespondingKeepsTheCard) {
  std::unique_ptr<content::WebContents> other = CreateTestWebContents();
  content::RenderWidgetHost* const other_widget =
      other->GetPrimaryMainFrame()->GetRenderWidgetHost();
  ASSERT_NE(other_widget, widget());
  Show();

  HideHungRenderer(web_contents(), other_widget);

  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentHungRendererTest, ASecondReportDoesNotReplaceTheCard) {
  Show();
  const SurfaceId first = Cards().front().id;

  Show();

  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_EQ(Cards().front().id, first)
      << "a repeat report must not re-arm a card the user is about to click";
}

TEST_F(TangentHungRendererTest, TheQuestionCanComeBackAfterAnAnswer) {
  Show();
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));

  Show();

  EXPECT_EQ(Cards().size(), 1u);
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_EQ(restarts_, 2);
}

TEST_F(TangentHungRendererTest, ActionsOutsideItsSubsetAreRejected) {
  Show();
  for (SurfaceAction action :
       {SurfaceAction::kAllowOnce, SurfaceAction::kRescan,
        SurfaceAction::kOpenSettings, SurfaceAction::kFollowLink,
        SurfaceAction::kFindNext, SurfaceAction::kOpen, SurfaceAction::kClose,
        SurfaceAction::kDone}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_EQ(Cards().size(), 1u);
  EXPECT_EQ(restarts_, 0);
  EXPECT_FALSE(ProcessWasShutDown());
}

TEST_F(TangentHungRendererTest, ClosingTheTabWithTheCardUpIsClean) {
  Show();

  DeleteContents();

  EXPECT_EQ(restarts_, 0);
}

TEST_F(TangentHungRendererTest, ContentsOutsideATabKeepTheStockPath) {
  EXPECT_FALSE(ShowHungRenderer(web_contents(), widget(), base::DoNothing()));
  EXPECT_TRUE(Cards().empty());
}

}  // namespace
}  // namespace tangent::surfaces
