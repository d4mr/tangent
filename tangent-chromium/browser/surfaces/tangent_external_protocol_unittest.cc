// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_external_protocol.h"

#include <optional>
#include <string>
#include <variant>
#include <vector>

#include "base/values.h"
#include "chrome/browser/external_protocol/external_protocol_handler.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/shell_integration.h"
#include "chrome/common/pref_names.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/weak_document_ptr.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/page_transition_types.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {
namespace {

const char kSlackUrl[] = "slack://open";

// Stands in for the OS launch: nothing here may open a real application.
class RecordingDelegate : public ExternalProtocolHandler::Delegate {
 public:
  scoped_refptr<shell_integration::DefaultSchemeClientWorker> CreateShellWorker(
      const GURL&) override {
    return nullptr;
  }
  ExternalProtocolHandler::BlockState GetBlockState(const std::string&,
                                                    Profile*) override {
    return ExternalProtocolHandler::UNKNOWN;
  }
  void BlockRequest() override {}
  void RunExternalProtocolDialog(const GURL&,
                                 content::WebContents*,
                                 ui::PageTransition,
                                 bool,
                                 const std::optional<url::Origin>&,
                                 const std::u16string&) override {}
  void LaunchUrlWithoutSecurityCheck(const GURL& url,
                                     content::WebContents*) override {
    launched.push_back(url);
  }
  void FinishedProcessingCheck() override {}

  std::vector<GURL> launched;
};

class TangentExternalProtocolTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    ExternalProtocolHandler::SetDelegateForTesting(&delegate_);
    NavigateAndCommit(GURL("https://a.test/page"));
  }

  void TearDown() override {
    ExternalProtocolHandler::SetDelegateForTesting(nullptr);
    ChromeRenderViewHostTestHarness::TearDown();
  }

  void Show(const std::optional<url::Origin>& origin) {
    ShowExternalProtocolPromptForTesting(GURL(kSlackUrl), web_contents(),
                                         origin, u"Slack");
  }

  url::Origin SiteOrigin() const {
    return url::Origin::Create(GURL("https://a.test/"));
  }

  std::vector<Surface> Cards() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  InfoBarFacts OnlyCard() {
    std::vector<Surface> cards = Cards();
    EXPECT_EQ(cards.size(), 1u);
    return cards.empty() ? InfoBarFacts()
                         : std::get<InfoBarFacts>(cards.front().facts);
  }

  bool Answer(SurfaceAction action) {
    return TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                        action);
  }

  bool Remembered() {
    const base::DictValue& allowed = profile()->GetPrefs()->GetDict(
        prefs::kProtocolHandlerPerOriginAllowedProtocols);
    const base::DictValue* schemes =
        allowed.FindDict(SiteOrigin().Serialize());
    return schemes && schemes->FindBool("slack").value_or(false);
  }

  RecordingDelegate delegate_;
};

TEST_F(TangentExternalProtocolTest, CardNamesTheOriginAppAndChoices) {
  Show(SiteOrigin());

  const InfoBarFacts card = OnlyCard();
  EXPECT_NE(card.title.find("a.test"), std::string::npos);
  EXPECT_NE(card.message.find("Slack"), std::string::npos);
  EXPECT_NE(card.ok_label.find("Slack"), std::string::npos);
  EXPECT_FALSE(card.cancel_label.empty());
  EXPECT_NE(card.link_text.find("a.test"), std::string::npos);
  EXPECT_TRUE(card.closeable);
  EXPECT_TRUE(delegate_.launched.empty()) << "showing must launch nothing";
}

TEST_F(TangentExternalProtocolTest, AllowLaunchesOnceAndRemembersNothing) {
  Show(SiteOrigin());

  EXPECT_TRUE(Answer(SurfaceAction::kAllow));

  EXPECT_EQ(delegate_.launched, std::vector<GURL>{GURL(kSlackUrl)});
  EXPECT_TRUE(Cards().empty());
  EXPECT_FALSE(Remembered());
}

TEST_F(TangentExternalProtocolTest, AlwaysAllowRecordsTheOriginAndLaunches) {
  Show(SiteOrigin());

  EXPECT_TRUE(Answer(SurfaceAction::kFollowLink));

  EXPECT_EQ(delegate_.launched, std::vector<GURL>{GURL(kSlackUrl)});
  EXPECT_TRUE(Cards().empty());
  EXPECT_TRUE(Remembered());
}

TEST_F(TangentExternalProtocolTest, DenyAndDismissLaunchNothing) {
  for (SurfaceAction action : {SurfaceAction::kDeny, SurfaceAction::kDismiss}) {
    Show(SiteOrigin());
    EXPECT_TRUE(Answer(action));
    EXPECT_TRUE(Cards().empty());
  }
  EXPECT_TRUE(delegate_.launched.empty());
  EXPECT_FALSE(Remembered());
}

TEST_F(TangentExternalProtocolTest, UntrustworthyOriginCannotBeRemembered) {
  Show(url::Origin::Create(GURL("http://insecure.test/")));
  EXPECT_TRUE(OnlyCard().link_text.empty());
  EXPECT_FALSE(Answer(SurfaceAction::kFollowLink));
  EXPECT_TRUE(delegate_.launched.empty());
  ASSERT_EQ(Cards().size(), 1u);
}

TEST_F(TangentExternalProtocolTest, MissingAndOpaqueOriginsStillAsk) {
  for (const std::optional<url::Origin>& origin :
       {std::optional<url::Origin>(), std::optional(url::Origin())}) {
    Show(origin);
    const InfoBarFacts card = OnlyCard();
    EXPECT_FALSE(card.title.empty());
    EXPECT_TRUE(card.link_text.empty());
    EXPECT_TRUE(Answer(SurfaceAction::kDeny));
  }
}

TEST_F(TangentExternalProtocolTest, PolicyCanRemoveAlwaysAllow) {
  profile()->GetPrefs()->SetBoolean(
      prefs::kExternalProtocolDialogShowAlwaysOpenCheckbox, false);
  Show(SiteOrigin());
  EXPECT_TRUE(OnlyCard().link_text.empty());
  EXPECT_FALSE(Answer(SurfaceAction::kFollowLink));
}

TEST_F(TangentExternalProtocolTest, ActionsOutsideItsSubsetAreRejected) {
  Show(SiteOrigin());
  for (SurfaceAction action :
       {SurfaceAction::kAllowOnce, SurfaceAction::kRescan,
        SurfaceAction::kOpenSettings, SurfaceAction::kFindNext,
        SurfaceAction::kOpen, SurfaceAction::kClose, SurfaceAction::kDone}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_TRUE(delegate_.launched.empty());
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentExternalProtocolTest, NewRequestReplacesTheCardAndItsTarget) {
  Show(SiteOrigin());
  const SurfaceId first = Cards().front().id;

  ShowExternalProtocolPromptForTesting(GURL("zoommtg://join"), web_contents(),
                                       SiteOrigin(), u"Zoom");

  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_NE(Cards().front().id, first) << "a new target must re-arm the card";
  // A click aimed at the old card reaches nothing.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(web_contents(), first,
                                            SurfaceAction::kAllow));
  EXPECT_TRUE(delegate_.launched.empty());

  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_EQ(delegate_.launched, std::vector<GURL>{GURL("zoommtg://join")});
}

TEST_F(TangentExternalProtocolTest, CrossSiteNavigationDeclines) {
  Show(SiteOrigin());
  NavigateAndCommit(GURL("https://b.test/"));
  EXPECT_TRUE(Cards().empty());
  EXPECT_TRUE(delegate_.launched.empty());
}

TEST_F(TangentExternalProtocolTest, SameSiteNavigationKeepsTheCard) {
  Show(SiteOrigin());
  NavigateAndCommit(GURL("https://www.a.test/other"));
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentExternalProtocolTest, ContentsOutsideATabKeepTheStockDialog) {
  EXPECT_FALSE(ShowExternalProtocolPrompt(
      GURL(kSlackUrl), web_contents(), SiteOrigin(), content::WeakDocumentPtr(),
      u"Slack"));
  EXPECT_TRUE(Cards().empty());
}

}  // namespace
}  // namespace tangent::surfaces
