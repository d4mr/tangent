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
#include "content/public/browser/web_contents_delegate.h"
#include "content/public/common/result_codes.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/l10n/l10n_util.h"
#include "ui/base/window_open_disposition.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

// The browser's side of WebContents::OpenURL, which a harness WebContents
// has none of: what was opened, and where.
class OpenedURLs : public content::WebContentsDelegate {
 public:
  content::WebContents* OpenURLFromTab(
      content::WebContents* source,
      const content::OpenURLParams& params,
      base::OnceCallback<void(content::NavigationHandle&)>) override {
    url = params.url;
    disposition = params.disposition;
    return source;
  }

  GURL url;
  WindowOpenDisposition disposition = ui::mojom::WindowOpenDisposition::kUnknown;
};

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

  // A first crash: long after any sad tab this process has made. SadTab
  // keeps the last one's time in a static (IsRepeatedlyCrashing), and each
  // test's mock clock starts afresh near the real one, so an earlier test's
  // crash can sit ahead of this test's clock, where it counts as recent.
  std::unique_ptr<SadTab> FirstCrash() {
    PassEverySadTab();
    return Crash(SAD_TAB_KIND_CRASHED);
  }

  void PassEverySadTab() {
    task_environment()->FastForwardBy(
        std::max(base::Hours(1),
                 LastSadTab() - base::TimeTicks::Now() + base::Hours(1)));
  }

  // Every sad tab a test makes goes through here, so the next first crash
  // can pass it.
  std::unique_ptr<SadTab> Crash(SadTabKind kind) {
    LastSadTab() = std::max(LastSadTab(), base::TimeTicks::Now());
    return CreateSadTab(web_contents(), kind);
  }

  static base::TimeTicks& LastSadTab() {
    static base::TimeTicks last;
    return last;
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  SadTabFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts =
        live.empty() ? nullptr : std::get_if<SadTabFacts>(&live[0].facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : SadTabFacts();
  }

  // A missing card fails the test it is in, never the whole batch.
  bool Answer(SurfaceAction action) {
    const std::vector<Surface> live = Live();
    if (live.empty()) {
      ADD_FAILURE() << "no sad tab to answer";
      return false;
    }
    return TangentTabSurfaces::Dispatch(web_contents(), live[0].id,
                                        SurfaceAnswer(action));
  }

  GURL PendingURL() {
    content::NavigationEntry* entry =
        web_contents()->GetController().GetPendingEntry();
    return entry ? entry->GetURL() : GURL();
  }
};

TEST_F(TangentSadTabTest, EverySadTabChromiumMakesIsATangentCard) {
  PassEverySadTab();
  LastSadTab() = std::max(LastSadTab(), base::TimeTicks::Now());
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
  std::unique_ptr<SadTab> again = Crash(SAD_TAB_KIND_CRASHED);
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
  OpenedURLs opened;
  web_contents()->SetDelegate(&opened);
  std::unique_ptr<SadTab> sad_tab = FirstCrash();
  EXPECT_TRUE(Answer(SurfaceAction::kFollowLink));
  EXPECT_EQ(opened.url, GURL(chrome::kCrashReasonURL));
  EXPECT_EQ(opened.disposition, ui::mojom::WindowOpenDisposition::kCurrentTab);
  sad_tab.reset();
  web_contents()->SetDelegate(nullptr);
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
