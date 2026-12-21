// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_content_chips.h"

#include <memory>
#include <set>
#include <string>
#include <variant>
#include <vector>

#include "base/run_loop.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/content_settings/page_specific_content_settings_delegate.h"
#include "chrome/grit/generated_resources.h"
#include "components/strings/grit/components_strings.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/blocked_content/popup_blocker_tab_helper.h"
#include "components/blocked_content/test/test_popup_navigation_delegate.h"
#include "components/content_settings/browser/page_specific_content_settings.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/tabs/public/mock_tab_interface.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/blink/public/mojom/window_features/window_features.mojom.h"
#include "ui/base/l10n/l10n_util.h"
#include "ui/base/unowned_user_data/unowned_user_data_host.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

using blocked_content::PopupBlockerTabHelper;
using blocked_content::TestPopupNavigationDelegate;

constexpr char kPage[] = "https://a.test/";

// Chrome's own content-settings delegate, so a blocked pop-up reaches the
// chips through the location-bar seam the Chromium patch edits, as in the product.
class TangentContentChipsTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL(kPage));
    content_settings::PageSpecificContentSettings::CreateForWebContents(
        web_contents(),
        std::make_unique<PageSpecificContentSettingsDelegate>(
            web_contents()));
    tabs::TabLookupFromWebContents::CreateForWebContents(web_contents(), &tab_);
    ON_CALL(tab_, GetUnownedUserDataHost())
        .WillByDefault(testing::ReturnRef(user_data_host_));
    popup_blocker_tab_helper_ =
        std::make_unique<PopupBlockerTabHelper>(tab_, web_contents());
  }

  void TearDown() override {
    popup_blocker_tab_helper_.reset();
    ChromeRenderViewHostTestHarness::TearDown();
  }

  void Block(const char* url, TestPopupNavigationDelegate::ResultHolder* out) {
    PopupBlockerTabHelper::FromWebContents(web_contents())
        ->AddBlockedPopup(
            std::make_unique<TestPopupNavigationDelegate>(GURL(url), out),
            blink::mojom::WindowFeatures(),
            blocked_content::PopupBlockType::kNoGesture);
    base::RunLoop().RunUntilIdle();
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  // A missing chip fails the test it is in, never the whole batch.
  ContentChipFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts =
        live.empty() ? nullptr : std::get_if<ContentChipFacts>(&live[0].facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : ContentChipFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    const std::vector<Surface> live = Live();
    if (live.empty()) {
      ADD_FAILURE() << "no chip to answer";
      return false;
    }
    return TangentTabSurfaces::Dispatch(web_contents(), live[0].id, answer);
  }

  ContentSetting PopupSetting() {
    return HostContentSettingsMapFactory::GetForProfile(profile())
        ->GetContentSetting(GURL(kPage), GURL(kPage),
                            ContentSettingsType::POPUPS);
  }

  ui::UnownedUserDataHost user_data_host_;
  testing::NiceMock<tabs::MockTabInterface> tab_;
  std::unique_ptr<PopupBlockerTabHelper> popup_blocker_tab_helper_;
  TestPopupNavigationDelegate::ResultHolder first_;
  TestPopupNavigationDelegate::ResultHolder second_;
};

TEST_F(TangentContentChipsTest, ABlockedPopUpIsAChipInChromiumsWords) {
  EXPECT_TRUE(Live().empty());
  Block("https://popup.test/1", &first_);
  ContentChipFacts facts = Facts();
  EXPECT_FALSE(facts.tooltip.empty());
  // Closed: the chip's words alone.
  EXPECT_FALSE(facts.open);
  EXPECT_TRUE(facts.title.empty());
  EXPECT_TRUE(facts.entries.empty());
  EXPECT_TRUE(facts.allow_label.empty());

  // Open: Chromium's bubble.
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  facts = Facts();
  EXPECT_TRUE(facts.open);
  EXPECT_EQ(facts.title, l10n_util::GetStringUTF8(IDS_BLOCKED_POPUPS_TITLE));
  ASSERT_EQ(facts.entries.size(), 1u);
  EXPECT_NE(facts.entries[0].key, 0u);
  EXPECT_FALSE(facts.entries[0].title.empty());
  EXPECT_FALSE(facts.allow_label.empty());
  EXPECT_FALSE(facts.block_label.empty());
  EXPECT_FALSE(facts.allow_selected);
  EXPECT_TRUE(facts.modifiable);
  EXPECT_FALSE(facts.manage_label.empty());
  EXPECT_EQ(facts.done_label, l10n_util::GetStringUTF8(IDS_DONE));

  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kClose)));
  EXPECT_FALSE(Facts().open);
  EXPECT_FALSE(first_.did_navigate);
}

TEST_F(TangentContentChipsTest, EveryBlockedPopUpIsListedOnce) {
  Block("https://popup.test/1", &first_);
  Block("https://popup.test/2", &second_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  ASSERT_EQ(Facts().entries.size(), 2u);
  EXPECT_NE(Facts().entries[0].key, Facts().entries[1].key);
  // One more while it is open: the bubble's own list, then the posted
  // refresh, list it once.
  TestPopupNavigationDelegate::ResultHolder third;
  Block("https://popup.test/3", &third);
  EXPECT_EQ(Facts().entries.size(), 3u);
}

TEST_F(TangentContentChipsTest, ChoosingAnEntryOpensThatPopUpAndTheLastEndsIt) {
  Block("https://popup.test/1", &first_);
  Block("https://popup.test/2", &second_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kChoose,
                                   {Facts().entries[1].key})));
  EXPECT_FALSE(first_.did_navigate);
  EXPECT_TRUE(second_.did_navigate);
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(Facts().entries.size(), 1u);

  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kChoose,
                                   {Facts().entries[0].key})));
  EXPECT_TRUE(first_.did_navigate);
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentContentChipsTest, TheRadioCommitsWhenTheBubbleCloses) {
  Block("https://popup.test/1", &first_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kAllow)));
  EXPECT_TRUE(Facts().allow_selected);
  EXPECT_NE(PopupSetting(), CONTENT_SETTING_ALLOW);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kClose)));
  EXPECT_EQ(PopupSetting(), CONTENT_SETTING_ALLOW);

  // As the stock icon (ContentSettingPopupImageModel): once pop-ups are
  // allowed the page has nothing blocked, so the chip goes.
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentContentChipsTest, DoneCommitsTheRadio) {
  Block("https://popup.test/1", &first_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kAllow)));
  EXPECT_NE(PopupSetting(), CONTENT_SETTING_ALLOW);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kDone)));
  EXPECT_EQ(PopupSetting(), CONTENT_SETTING_ALLOW);
}

TEST_F(TangentContentChipsTest, HidingTheTabClosesTheBubbleAndCommits) {
  Block("https://popup.test/1", &first_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kAllow)));
  web_contents()->WasHidden();
  // As the stock widget's Close: after the current task.
  EXPECT_TRUE(Facts().open);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(PopupSetting(), CONTENT_SETTING_ALLOW);
  // Committed, so nothing is blocked any more and the chip goes with it.
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentContentChipsTest, ManageClosesTheBubble) {
  Block("https://popup.test/1", &first_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpenSettings)));
  EXPECT_FALSE(Facts().open);
}

TEST_F(TangentContentChipsTest, WhatTheChipDoesNotOfferIsRejected) {
  Block("https://popup.test/1", &first_);
  // Closed: only kOpen.
  for (SurfaceAction action :
       {SurfaceAction::kAllow, SurfaceAction::kDeny, SurfaceAction::kClose,
        SurfaceAction::kDone, SurfaceAction::kOpenSettings,
        SurfaceAction::kDismiss}) {
    EXPECT_FALSE(Answer(SurfaceAnswer(action)));
  }
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kChoose, {1})));
  // Open: no second kOpen, no keys it did not publish.
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kChoose, {9999})));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kDismiss)));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kAllowOnce)));
  EXPECT_FALSE(first_.did_navigate);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentContentChipsTest, ANewPageEndsTheChipAndDropsTheSelection) {
  Block("https://popup.test/1", &first_);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kOpen)));
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kAllow)));
  NavigateAndCommit(GURL("https://b.test/"));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(Live().empty());
  EXPECT_NE(PopupSetting(), CONTENT_SETTING_ALLOW);
}

}  // namespace
}  // namespace tangent::surfaces
