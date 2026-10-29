// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_sad_tab.h"

#include <algorithm>
#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/ui/sad_tab.h"
#include "chrome/common/url_constants.h"
#include "chrome/grit/generated_resources.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/strings/grit/components_strings.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/result_codes.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

// SadTab words a crash as repeated when the previous sad tab was made less
// than ten seconds earlier, by the clock; mock time makes both cases exact.
class TangentSadTabTest : public ChromeRenderViewHostTestHarness {
 protected:
  TangentSadTabTest()
      : ChromeRenderViewHostTestHarness(
            content::BrowserTaskEnvironment::TimeSource::MOCK_TIME) {}

  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("https://a.test/"));
  }

  // A first crash: long after any sad tab another test made.
  std::unique_ptr<SadTab> FirstCrash() {
    task_environment()->FastForwardBy(base::Hours(1));
    return CreateSadTab(web_contents(), SAD_TAB_KIND_CRASHED);
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  SadTabFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = std::get_if<SadTabFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : SadTabFacts();
  }

  bool Answer(SurfaceAction action) {
    return TangentTabSurfaces::Dispatch(web_contents(), Live().at(0).id,
                                        SurfaceAnswer(action));
  }

  GURL PendingURL() {
    content::NavigationEntry* entry =
        web_contents()->GetController().GetPendingEntry();
    return entry ? entry->GetURL() : GURL();
  }
};

TEST_F(TangentSadTabTest, EverySadTabChromiumMakesIsATangentCard) {
  task_environment()->FastForwardBy(base::Hours(1));
  std::unique_ptr<SadTab> sad_tab =
      SadTab::Create(web_contents(), SAD_TAB_KIND_KILLED);
  EXPECT_EQ(Live().size(), 1u);
  sad_tab.reset();
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentSadTabTest, AFirstCrashPublishesChromiumsWords) {
  std::unique_ptr<SadTab> sad_tab = FirstCrash();
  const SadTabFacts facts = Facts();
  EXPECT_EQ(facts.title, l10n_util::GetStringUTF8(IDS_SAD_TAB_TITLE));
  EXPECT_EQ(facts.message, l10n_util::GetStringUTF8(IDS_SAD_TAB_MESSAGE));
  EXPECT_TRUE(facts.sub_messages.empty());
  EXPECT_EQ(facts.error_code,
            l10n_util::GetStringFUTF8(
                IDS_SAD_TAB_ERROR_CODE,
                base::UTF8ToUTF16(content::CrashExitCodeToString(
                    web_contents()->GetCrashedErrorCode()))));
  EXPECT_EQ(facts.button_label,
            l10n_util::GetStringUTF8(IDS_SAD_TAB_RELOAD_LABEL));
  EXPECT_EQ(facts.link_text, l10n_util::GetStringUTF8(IDS_LEARN_MORE));
}

TEST_F(TangentSadTabTest, ARepeatedCrashPublishesChromiumsAdvice) {
  std::unique_ptr<SadTab> first = FirstCrash();
  first.reset();
  task_environment()->FastForwardBy(base::Seconds(2));
  std::unique_ptr<SadTab> again =
      CreateSadTab(web_contents(), SAD_TAB_KIND_CRASHED);
  const SadTabFacts facts = Facts();
  EXPECT_EQ(facts.title, l10n_util::GetStringUTF8(IDS_SAD_TAB_RELOAD_TITLE));
  EXPECT_EQ(facts.message, l10n_util::GetStringUTF8(IDS_SAD_TAB_RELOAD_TRY));
  EXPECT_FALSE(facts.sub_messages.empty());
  EXPECT_NE(std::ranges::find(facts.sub_messages,
                              l10n_util::GetStringUTF8(
                                  IDS_SAD_TAB_RELOAD_RESTART_BROWSER)),
            facts.sub_messages.end());
}

TEST_F(TangentSadTabTest, TheButtonReloadsTheTab) {
  std::unique_ptr<SadTab> sad_tab = FirstCrash();
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_EQ(PendingURL(), GURL("https://a.test/"));
}

TEST_F(TangentSadTabTest, TheLinkOpensChromiumsHelpPageInTheTab) {
  std::unique_ptr<SadTab> sad_tab = FirstCrash();
  EXPECT_TRUE(Answer(SurfaceAction::kFollowLink));
  EXPECT_EQ(PendingURL(), GURL(chrome::kCrashReasonURL));
}

TEST_F(TangentSadTabTest, ASadTabCannotBeDismissedOrAnsweredOtherwise) {
  std::unique_ptr<SadTab> sad_tab = FirstCrash();
  for (SurfaceAction action :
       {SurfaceAction::kDismiss, SurfaceAction::kDeny,
        SurfaceAction::kAllowOnce, SurfaceAction::kOpenSettings}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_EQ(Live().size(), 1u);
  EXPECT_FALSE(web_contents()->GetController().GetPendingEntry());
}

}  // namespace
}  // namespace tangent::surfaces
