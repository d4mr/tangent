// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_protected_media.h"

#include <string>
#include <variant>
#include <vector>

#include "base/time/time.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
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
    NavigateAndCommit(GURL("https://video.test/watch"));
  }

  url::Origin SiteOrigin() const {
    return url::Origin::Create(GURL("https://video.test/"));
  }

  void Refuse(const char* key_system = kWidevine) {
    ReportKeySystemRefused(web_contents(), SiteOrigin(), key_system);
  }

  void PassGrace() {
    task_environment()->FastForwardBy(kProtectedMediaPlaybackGrace +
                                      base::Milliseconds(1));
  }

  std::vector<Surface> Cards() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }
};

TEST_F(TangentProtectedMediaTest, RefusalShowsAnHonestCardAfterTheGrace) {
  Refuse();
  task_environment()->FastForwardBy(kProtectedMediaPlaybackGrace -
                                    base::Milliseconds(1));
  EXPECT_TRUE(Cards().empty()) << "a probe gets time to play clear media";

  PassGrace();

  ASSERT_EQ(Cards().size(), 1u);
  const InfoBarFacts card = std::get<InfoBarFacts>(Cards().front().facts);
  EXPECT_EQ(card.title, "Protected content isn't supported yet");
  EXPECT_NE(card.message.find("video.test"), std::string::npos);
  EXPECT_NE(card.message.find("Netflix"), std::string::npos);
  EXPECT_TRUE(card.closeable);
  EXPECT_TRUE(card.ok_label.empty());
  EXPECT_TRUE(card.cancel_label.empty());
  EXPECT_TRUE(card.link_text.empty());
}

TEST_F(TangentProtectedMediaTest, ClearKeyAndInventedNamesShowNothing) {
  Refuse("org.w3.clearkey");
  Refuse("made.up.system");
  PassGrace();
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, OpaqueOriginShowsNothing) {
  ReportKeySystemRefused(web_contents(), url::Origin(), kWidevine);
  PassGrace();
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, PlaybackDuringTheGraceCancelsTheCard) {
  Refuse();
  SimulatePlaybackStartedForTesting(web_contents());
  PassGrace();
  EXPECT_TRUE(Cards().empty());

  // That page has shown it can play: a later probe on it stays quiet.
  Refuse();
  PassGrace();
  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, PlaybackAfterTheCardRemovesIt) {
  Refuse();
  PassGrace();
  ASSERT_EQ(Cards().size(), 1u);

  SimulatePlaybackStartedForTesting(web_contents());

  EXPECT_TRUE(Cards().empty());
}

TEST_F(TangentProtectedMediaTest, RepeatedRefusalsShowOneCard) {
  Refuse();
  Refuse("com.microsoft.playready");
  PassGrace();
  Refuse();
  PassGrace();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, DismissIsRememberedForThatOriginInTheTab) {
  Refuse();
  PassGrace();
  ASSERT_EQ(Cards().size(), 1u);
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      web_contents(), Cards().front().id, SurfaceAction::kAllow));
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(
      web_contents(), Cards().front().id, SurfaceAction::kDismiss));
  EXPECT_TRUE(Cards().empty());

  NavigateAndCommit(GURL("https://video.test/next"));
  Refuse();
  PassGrace();
  EXPECT_TRUE(Cards().empty());

  NavigateAndCommit(GURL("https://other.test/watch"));
  ReportKeySystemRefused(web_contents(),
                         url::Origin::Create(GURL("https://other.test/")),
                         kWidevine);
  PassGrace();
  EXPECT_EQ(Cards().size(), 1u);
}

TEST_F(TangentProtectedMediaTest, NavigationClearsTheCardAndThePendingTimer) {
  Refuse();
  PassGrace();
  ASSERT_EQ(Cards().size(), 1u);
  NavigateAndCommit(GURL("https://video.test/next"));
  EXPECT_TRUE(Cards().empty());

  Refuse();
  NavigateAndCommit(GURL("https://video.test/third"));
  PassGrace();
  EXPECT_TRUE(Cards().empty());
}

}  // namespace
}  // namespace tangent::surfaces
