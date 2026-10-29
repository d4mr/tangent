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
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/blocked_content/popup_blocker_tab_helper.h"
#include "components/blocked_content/test/test_popup_navigation_delegate.h"
#include "components/content_settings/browser/page_specific_content_settings.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/blink/public/mojom/window_features/window_features.mojom.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

using blocked_content::PopupBlockerTabHelper;
using blocked_content::TestPopupNavigationDelegate;

constexpr char kPage[] = "https://a.test/";

// Chrome's own content-settings delegate, so a blocked pop-up reaches the
// chips through the location-bar seam apply-wiring edits, as in the product.
class TangentContentChipsTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL(kPage));
    content_settings::PageSpecificContentSettings::CreateForWebContents(
        web_contents(),
        std::make_unique<PageSpecificContentSettingsDelegate>(
            web_contents()));
    PopupBlockerTabHelper::CreateForWebContents(web_contents());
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

  ContentChipFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = std::get_if<ContentChipFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : ContentChipFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    return TangentTabSurfaces::Dispatch(web_contents(), Live().at(0).id,
                                        answer);
  }

  ContentSetting PopupSetting() {
    return HostContentSettingsMapFactory::GetForProfile(profile())
        ->GetContentSetting(GURL(kPage), GURL(kPage),
                            ContentSettingsType::POPUPS);
  }

  TestPopupNavigationDelegate::ResultHolder first_;
  TestPopupNavigationDelegate::ResultHolder second_;
};

TEST_F(TangentContentChipsTest, ABlockedPopUpIsAChipInChromiumsWords) {
  EXPECT_TRUE(Live().empty());
  Block("https://popup.test/1", &first_);
  const ContentChipFacts facts = Facts();
  EXPECT_TRUE(facts.blocked);
  EXPECT_FALSE(facts.tooltip.empty());
  EXPECT_EQ(facts.title, l10n_util::GetStringUTF8(IDS_BLOCKED_POPUPS_TITLE));
  ASSERT_EQ(facts.entries.size(), 1u);
  EXPECT_NE(facts.entries[0].key, 0u);
  EXPECT_FALSE(facts.entries[0].title.empty());
  EXPECT_FALSE(facts.allow_label.empty());
  EXPECT_FALSE(facts.block_label.empty());
  EXPECT_FALSE(facts.allowed);
  EXPECT_TRUE(facts.modifiable);
  EXPECT_FALSE(facts.manage_label.empty());
}

TEST_F(TangentContentChipsTest, EveryBlockedPopUpIsListedOnce) {
  Block("https://popup.test/1", &first_);
  Block("https://popup.test/2", &second_);
  const ContentChipFacts facts = Facts();
  ASSERT_EQ(facts.entries.size(), 2u);
  EXPECT_NE(facts.entries[0].key, facts.entries[1].key);
}

TEST_F(TangentContentChipsTest, ChoosingAnEntryOpensThatPopUpAndTheLastEndsIt) {
  Block("https://popup.test/1", &first_);
  Block("https://popup.test/2", &second_);
  const ContentChipFacts facts = Facts();
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kChoose,
                                   {facts.entries[1].key})));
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

TEST_F(TangentContentChipsTest, AllowCommitsTheSitesSettingAtOnce) {
  Block("https://popup.test/1", &first_);
  ASSERT_NE(PopupSetting(), CONTENT_SETTING_ALLOW);
  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kAllow)));
  EXPECT_EQ(PopupSetting(), CONTENT_SETTING_ALLOW);
  EXPECT_TRUE(Facts().allowed);

  EXPECT_TRUE(Answer(SurfaceAnswer(SurfaceAction::kDeny)));
  EXPECT_EQ(PopupSetting(), CONTENT_SETTING_BLOCK);
  EXPECT_FALSE(Facts().allowed);
}

TEST_F(TangentContentChipsTest, WhatTheChipDoesNotOfferIsRejected) {
  Block("https://popup.test/1", &first_);
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kChoose, {9999})));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kChoose, {})));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kDismiss)));
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kAllowOnce)));
  EXPECT_FALSE(first_.did_navigate);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentContentChipsTest, ANewPageEndsTheChip) {
  Block("https://popup.test/1", &first_);
  ASSERT_EQ(Live().size(), 1u);
  NavigateAndCommit(GURL("https://b.test/"));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(Live().empty());
}

}  // namespace
}  // namespace tangent::surfaces
