// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_find_bar.h"

#include <memory>
#include <optional>
#include <string>
#include <variant>
#include <vector>

#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "chrome/browser/ui/find_bar/find_bar.h"
#include "chrome/browser/ui/find_bar/find_bar_controller.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/browser_with_test_window_test.h"
#include "chrome/test/base/test_browser_window.h"
#include "components/find_in_page/find_notification_details.h"
#include "components/find_in_page/find_tab_helper.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/web_contents_tester.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/gfx/geometry/rect.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

// TestBrowserWindow has no find bar; this one has Tangent's, as
// TangentBrowserView does.
class FindBarWindow : public TestBrowserWindow {
 public:
  std::unique_ptr<FindBar> CreateFindBar() override {
    return std::make_unique<TangentFindBar>();
  }
};

class TangentFindBarTest : public BrowserWithTestWindowTest {
 protected:
  void SetUp() override {
    BrowserWithTestWindowTest::SetUp();
    BrowserWindowCreateParams params(BrowserWindowInterface::TYPE_NORMAL,
                                     *profile(), /*from_user_gesture=*/false);
    params.window = new FindBarWindow();
    browser_ = DeprecatedCreateOwnedBrowserWindowForTesting(std::move(params));
    AddTab(browser(), GURL("http://b.test/"));
    AddTab(browser(), GURL("http://a.test/"));  // Index 0, active.
  }

  void TearDown() override {
    if (browser_) {
      browser_->GetTabStripModel()->CloseAllTabs();
      browser_.reset();
    }
    BrowserWithTestWindowTest::TearDown();
  }

  // Tangent opens only profile folders that are named with an ID.
  std::optional<std::string> GetDefaultProfileName() override {
    return "6f1c1a52-7d0b-4c7e-9a55-2f0f6c1f8a11";
  }

  BrowserWindowInterface* browser() { return browser_.get(); }

  void AddTab(BrowserWindowInterface* b, const GURL& url) {
    auto wc =
        content::WebContentsTester::CreateTestWebContents(profile(), nullptr);
    content::WebContents* raw = wc.get();
    find_in_page::FindTabHelper::CreateForWebContents(raw);
    b->GetTabStripModel()->InsertWebContentsAt(
        0, std::move(wc), AddTabTypes::ADD_ACTIVE);
    NavigateAndCommit(raw, url);
  }

  std::unique_ptr<BrowserWindowInterface> browser_;

  FindBarController* controller() {
    return FindBarController::From(browser());
  }
  content::WebContents* Tab(int index) {
    return browser()->GetTabStripModel()->GetWebContentsAt(index);
  }
  find_in_page::FindTabHelper* Helper(int index) {
    return find_in_page::FindTabHelper::FromWebContents(Tab(index));
  }

  FindFacts Facts(int index = 0) {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(Tab(index));
    EXPECT_EQ(live.size(), 1u);
    const auto* facts =
        live.empty() ? nullptr : std::get_if<FindFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : FindFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(Tab(0));
    return !live.empty() &&
           TangentTabSurfaces::Dispatch(Tab(0), live.at(0).id, answer);
  }
};

TEST_F(TangentFindBarTest, ShowPublishesAFocusedFindOnTheSearchedTab) {
  controller()->Show();
  const FindFacts facts = Facts();
  EXPECT_GT(facts.focus_serial, 0u);
  EXPECT_EQ(facts.match_count, -1);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(Tab(1)).empty());
  EXPECT_TRUE(Helper(0)->find_ui_active());

  // Cmd+F again while open: focus is asked again, still one card.
  const uint64_t focus = facts.focus_serial;
  controller()->Show();
  EXPECT_GT(Facts().focus_serial, focus);
}

TEST_F(TangentFindBarTest, TypingSearchesAndIsNeverEchoedBack) {
  controller()->Show();
  const uint64_t serial = Facts().text_serial;
  EXPECT_TRUE(Answer(SurfaceAnswer(FindQuery{u"tangent"})));
  EXPECT_EQ(Helper(0)->find_text(), u"tangent");
  EXPECT_EQ(controller()->find_bar()->GetFindText(), u"tangent");
  const FindFacts facts = Facts();
  EXPECT_EQ(facts.text, "tangent");
  // The field is the user's: their own text does not ask GPUI to replace it.
  EXPECT_EQ(facts.text_serial, serial);

  // A result for that text keeps it the user's too.
  controller()->find_bar()->UpdateUIForFindResult(
      find_in_page::FindNotificationDetails(1, 12, gfx::Rect(), 3, true),
      u"tangent");
  EXPECT_EQ(Facts().text_serial, serial);
}

TEST_F(TangentFindBarTest, ChromiumsResultIsPublished) {
  controller()->Show();
  FindBar* bar = controller()->find_bar();
  bar->UpdateUIForFindResult(
      find_in_page::FindNotificationDetails(1, 12, gfx::Rect(), 3, false),
      u"tangent");
  FindFacts facts = Facts();
  EXPECT_EQ(facts.match_count, 12);
  EXPECT_EQ(facts.active_ordinal, 3);
  EXPECT_FALSE(facts.final_update);

  bar->UpdateUIForFindResult(
      find_in_page::FindNotificationDetails(2, 0, gfx::Rect(), 0, true),
      u"tangent");
  facts = Facts();
  EXPECT_EQ(facts.match_count, 0);
  EXPECT_TRUE(facts.final_update);

  // No text, or no valid range: nothing to show (FindBarView's rule).
  bar->ClearResults(find_in_page::FindNotificationDetails());
  EXPECT_EQ(Facts().match_count, -1);
}

TEST_F(TangentFindBarTest, ChromiumReplacingTheTextAsksGpuiToAdoptIt) {
  controller()->Show();
  FindBar* bar = controller()->find_bar();
  const uint64_t serial = Facts().text_serial;
  bar->SetFindTextAndSelectedRange(u"selected", gfx::Range(0, 8));
  FindFacts facts = Facts();
  EXPECT_EQ(facts.text, "selected");
  EXPECT_GT(facts.text_serial, serial);

  // A result for other text replaces it too.
  bar->UpdateUIForFindResult(
      find_in_page::FindNotificationDetails(1, 1, gfx::Rect(), 1, true),
      u"pasteboard");
  EXPECT_EQ(Facts().text, "pasteboard");
  EXPECT_GT(Facts().text_serial, facts.text_serial);
}

TEST_F(TangentFindBarTest, NextAndPreviousSearchTheCurrentText) {
  controller()->Show();
  if (controller()->find_bar()->GetFindText().empty()) {
    // Nothing to search for yet: the buttons are not offered.
    EXPECT_FALSE(Answer(SurfaceAction::kFindNext));
    EXPECT_FALSE(Answer(SurfaceAction::kFindPrevious));
  }
  ASSERT_TRUE(Answer(SurfaceAnswer(FindQuery{u"tangent"})));
  EXPECT_TRUE(Answer(SurfaceAction::kFindNext));
  EXPECT_TRUE(Answer(SurfaceAction::kFindPrevious));
  EXPECT_EQ(Helper(0)->find_text(), u"tangent");
}

TEST_F(TangentFindBarTest, DismissEndsTheSessionAndTheCard) {
  controller()->Show();
  ASSERT_TRUE(Answer(SurfaceAnswer(FindQuery{u"tangent"})));
  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(Tab(0)).empty());
  EXPECT_FALSE(Helper(0)->find_ui_active());
  EXPECT_FALSE(controller()->find_bar()->IsFindBarVisible());
}

TEST_F(TangentFindBarTest, TheCardFollowsTheControllersTab) {
  controller()->Show();
  ASSERT_EQ(TangentTabSurfaces::SurfacesOf(Tab(0)).size(), 1u);

  // To a tab with no find session: the bar hides, so no card anywhere.
  browser()->GetTabStripModel()->ActivateTabAt(1);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(Tab(0)).empty());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(Tab(1)).empty());

  // Back: that tab's session is still active, so its card returns, without
  // taking the keyboard nobody asked it to take.
  browser()->GetTabStripModel()->ActivateTabAt(0);
  EXPECT_EQ(Facts().focus_serial, 0u);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(Tab(1)).empty());
}

TEST_F(TangentFindBarTest, RejectsAnswersAFindDoesNotTake) {
  controller()->Show();
  for (SurfaceAction action :
       {SurfaceAction::kAllow, SurfaceAction::kAllowOnce, SurfaceAction::kDeny,
        SurfaceAction::kRescan, SurfaceAction::kOpenSettings,
        SurfaceAction::kFollowLink}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {1}}));
  EXPECT_FALSE(Answer(SurfaceAnswer(Credentials{u"a", u"b"})));
  // kFind without its text never reaches an adapter from the wire; rejected
  // here too.
  EXPECT_FALSE(Answer(SurfaceAction::kFind));
  EXPECT_EQ(TangentTabSurfaces::SurfacesOf(Tab(0)).size(), 1u);
}

}  // namespace
}  // namespace tangent::surfaces
