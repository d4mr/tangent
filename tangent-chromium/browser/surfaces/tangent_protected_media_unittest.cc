// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_protected_media.h"

#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/time/time.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "chrome/test/base/testing_profile.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/web_contents_tester.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {
namespace {

const char kWidevine[] = "com.widevine.alpha";

TEST(TangentProtectedMediaKeySystemTest, OnlyCommercialDrmCounts) {
  for (const char* name :
       {"com.widevine.alpha", "com.widevine.alpha.experiment",
        "com.microsoft.playready", "com.microsoft.playready.recommendation",
        "com.apple.fps", "com.apple.fps.1_0"}) {
    EXPECT_TRUE(IsProtectedKeySystem(name)) << name;
  }
  for (const char* name :
       {"", "org.w3.clearkey", "com.widevine", "com.widevine.alphabet",
        "com.apple.fpsx", "xcom.widevine.alpha", "COM.WIDEVINE.ALPHA"}) {
    EXPECT_FALSE(IsProtectedKeySystem(name)) << name;
  }
  EXPECT_FALSE(IsProtectedKeySystem(
      std::string("com.widevine.alpha.") + std::string(64, 'a')));
}

class TangentProtectedMediaTest : public ChromeRenderViewHostTestHarness {
 protected:
  TangentProtectedMediaTest()
      : ChromeRenderViewHostTestHarness(
            content::BrowserTaskEnvironment::TimeSource::MOCK_TIME) {}

  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    webkit::TangentWebKitSurface::SetAlertsSuppressedForTesting(true);
    NavigateAndCommit(GURL("https://video.test/watch"));
  }

  void TearDown() override {
    webkit::TangentWebKitSurface::SetAlertsSuppressedForTesting(false);
    ChromeRenderViewHostTestHarness::TearDown();
  }

  url::Origin SiteOrigin() const {
    return url::Origin::Create(GURL("https://video.test/"));
  }

  void Refuse(const char* key_system = kWidevine) {
    ReportKeySystemRefused(web_contents(), SiteOrigin(), key_system);
  }

  void PassDelay() {
    task_environment()->FastForwardBy(kProtectedMediaNoticeDelay +
                                      base::Milliseconds(1));
  }

  std::vector<Surface> Cards() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }
};

TEST_F(TangentProtectedMediaTest, RefusalShowsAnHonestCardAfterTheDelay) {
  Refuse();
  task_environment()->FastForwardBy(kProtectedMediaNoticeDelay -
                                    base::Milliseconds(1));
  EXPECT_TRUE(Cards().empty());

  PassDelay();

  ASSERT_EQ(Cards().size(), 1u);
  const InfoBarFacts card = std::get<InfoBarFacts>(Cards().front().facts);
  EXPECT_EQ(card.title, "This video needs Apple FairPlay");
  EXPECT_EQ(card.message,
            "Tangent can play it here using Apple's WebKit. You'll sign in "
            "once for this profile, and Chrome extensions won't run in this "
            "tab.");
  EXPECT_TRUE(card.closeable);
  EXPECT_EQ(card.ok_label, "Play with WebKit");
  EXPECT_TRUE(card.cancel_label.empty());
  EXPECT_EQ(card.link_text, "Always use WebKit for video.test");
}

// A page WebKit may not hold (not https) gets the facts and no button.
TEST_F(TangentProtectedMediaTest, AnInsecurePageIsToldAndOfferedNothing) {
  NavigateAndCommit(GURL("http://video.test/watch"));
  ReportKeySystemRefused(web_contents(),
                         url::Origin::Create(GURL("http://video.test/")),
                         kWidevine);
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  const InfoBarFacts card = std::get<InfoBarFacts>(Cards().front().facts);
  EXPECT_EQ(card.title, "This video needs Apple FairPlay");
  EXPECT_TRUE(card.ok_label.empty());
  EXPECT_TRUE(card.link_text.empty());
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      web_contents(), Cards().front().id, SurfaceAction::kAllow));
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      web_contents(), Cards().front().id, SurfaceAction::kFollowLink));
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, IncognitoIsNotOfferedTheRememberLink) {
  Profile* incognito =
      profile()->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  std::unique_ptr<content::WebContents> contents =
      content::WebContentsTester::CreateTestWebContents(incognito, nullptr);
  content::WebContentsTester::For(contents.get())
      ->NavigateAndCommit(GURL("https://video.test/watch"));
  ReportKeySystemRefused(contents.get(), SiteOrigin(), kWidevine);
  PassDelay();
  const std::vector<Surface> cards =
      TangentTabSurfaces::SurfacesOf(contents.get());
  ASSERT_EQ(cards.size(), 1u);
  const InfoBarFacts card = std::get<InfoBarFacts>(cards.front().facts);
  EXPECT_EQ(card.ok_label, "Play with WebKit");
  EXPECT_TRUE(card.link_text.empty());
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents.get(), cards.front().id,
                                            SurfaceAction::kFollowLink));
  EXPECT_FALSE(TangentContentEngine::IsOriginRemembered(contents.get()));
}

// This harness's tab has no display claim, so WebKit cannot start: the press
// still settles the card, and the failure is the alert (suppressed here).
TEST_F(TangentProtectedMediaTest, PlayWithWebKitSettlesTheCard) {
  Refuse();
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                           SurfaceAction::kAllow));
  EXPECT_TRUE(Cards().empty());
  EXPECT_FALSE(TangentContentEngine::IsOriginRemembered(web_contents()));
  Refuse();
  PassDelay();
  EXPECT_TRUE(Cards().empty()) << "this page was answered";
}

TEST_F(TangentProtectedMediaTest, TheLinkRemembersTheOrigin) {
  Refuse();
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                           SurfaceAction::kFollowLink));
  EXPECT_TRUE(Cards().empty());
  EXPECT_TRUE(TangentContentEngine::IsOriginRemembered(web_contents()));
}

// A remembered site asks nothing, unless WebKit can't take the page: then the
// card is how the user learns why it isn't playing.
TEST_F(TangentProtectedMediaTest, ARememberedOriginThatCannotSwitchGetsTheCard) {
  ASSERT_TRUE(TangentContentEngine::SetOriginRemembered(web_contents(), true));
  Refuse();
  PassDelay();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, ClearKeyAndInventedNamesShowNothing) {
  Refuse("org.w3.clearkey");
  Refuse("made.up.system");
  PassDelay();
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, OpaqueOriginShowsNothing) {
  ReportKeySystemRefused(web_contents(), url::Origin(), kWidevine);
  PassDelay();
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, EmbeddedRefusalUsesTheSiteBeingSwitched) {
  const auto embedded = url::Origin::Create(GURL("https://embed.test/"));
  ReportKeySystemRefused(web_contents(), embedded, kWidevine);
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_EQ(std::get<InfoBarFacts>(Cards().front().facts).link_text,
            "Always use WebKit for video.test");
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(web_contents(), Cards().front().id,
                                           SurfaceAction::kDismiss));
  NavigateAndCommit(GURL("https://video.test/next"));
  Refuse();
  PassDelay();
  EXPECT_TRUE(Cards().empty());
  NavigateAndCommit(GURL("https://other.test/"));
  ReportKeySystemRefused(web_contents(), embedded, kWidevine);
  PassDelay();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, RepeatedRefusalsShowOneCard) {
  Refuse();
  Refuse("com.microsoft.playready");
  PassDelay();
  Refuse();
  PassDelay();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, DismissIsRememberedForThatOriginInTheTab) {
  Refuse();
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(
      web_contents(), Cards().front().id, SurfaceAction::kDismiss));
  EXPECT_TRUE(Cards().empty());

  NavigateAndCommit(GURL("https://video.test/next"));
  Refuse();
  PassDelay();
  EXPECT_TRUE(Cards().empty());

  NavigateAndCommit(GURL("https://other.test/watch"));
  ReportKeySystemRefused(web_contents(),
                         url::Origin::Create(GURL("https://other.test/")),
                         kWidevine);
  PassDelay();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, NavigationClearsTheCardAndThePendingTimer) {
  Refuse();
  PassDelay();
  ASSERT_EQ(Cards().size(), 1u);
  NavigateAndCommit(GURL("https://video.test/next"));
  EXPECT_TRUE(Cards().empty());

  Refuse();
  NavigateAndCommit(GURL("https://video.test/third"));
  PassDelay();
  EXPECT_TRUE(Cards().empty());
}

}  // namespace
}  // namespace tangent::surfaces
