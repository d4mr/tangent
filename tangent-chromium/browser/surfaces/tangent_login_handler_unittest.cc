// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_login_handler.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/functional/bind.h"
#include "base/run_loop.h"
#include "chrome/browser/ui/login/login_handler.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "content/public/browser/web_contents.h"
#include "net/base/auth.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"
#include "url/scheme_host_port.h"

namespace tangent::surfaces {
namespace {

// What the request was told, kept outside the handler: answering may destroy
// it.
struct Outcome {
  int calls = 0;
  std::optional<net::AuthCredentials> credentials;
};

class TangentLoginHandlerTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("http://a.test/"));
  }

  // A handler for `challenger`, shown for `url`. The unit harness has no
  // password manager client, so no credential is ever offered here (the
  // browser test covers that path).
  std::unique_ptr<LoginHandler> Show(const GURL& url,
                                     const GURL& challenger,
                                     bool proxy = false) {
    net::AuthChallengeInfo info;
    info.is_proxy = proxy;
    info.challenger = url::SchemeHostPort(challenger);
    info.scheme = "basic";
    info.realm = "realm";
    std::unique_ptr<LoginHandler> handler = CreateLoginHandler(
        base::BindOnce([](const net::AuthChallengeInfo&, content::WebContents*,
                          content::LoginDelegate::LoginAuthRequiredCallback)
                           -> std::unique_ptr<LoginHandler> {
          ADD_FAILURE() << "a Tangent tab must never get the stock dialog";
          return nullptr;
        }),
        info, web_contents(),
        base::BindOnce(
            [](Outcome* outcome,
               const std::optional<net::AuthCredentials>& credentials) {
              ++outcome->calls;
              outcome->credentials = credentials;
            },
            &outcome_));
    handler->ShowLoginPrompt(url);
    return handler;
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  const HttpAuthFacts& Facts() {
    live_ = Live();
    CHECK_EQ(live_.size(), 1u);
    return std::get<HttpAuthFacts>(live_[0].facts);
  }

  bool Answer(const SurfaceAnswer& answer) {
    const std::vector<Surface> live = Live();
    CHECK_EQ(live.size(), 1u);
    return TangentTabSurfaces::Dispatch(web_contents(), live[0].id, answer);
  }

  Outcome outcome_;
  std::vector<Surface> live_;
};

TEST_F(TangentLoginHandlerTest, PublishesTheChallengeAsFacts) {
  auto handler = Show(GURL("http://a.test/private"), GURL("http://a.test/"));
  const HttpAuthFacts& facts = Facts();
  EXPECT_EQ(facts.origin, "http://a.test");
  EXPECT_FALSE(facts.proxy);
  EXPECT_TRUE(facts.not_private);
  EXPECT_EQ(facts.saved_key, 0u);
  EXPECT_TRUE(facts.saved_username.empty());
}

TEST_F(TangentLoginHandlerTest, ASecureChallengerIsNotFlagged) {
  auto handler = Show(GURL("https://a.test/private"), GURL("https://a.test/"));
  EXPECT_FALSE(Facts().not_private);
  // LoginHandler::GetDialogStrings shows the scheme (SchemeDisplay::SHOW,
  // FormatUrlForSecurityDisplay's default), https included.
  EXPECT_EQ(Facts().origin, "https://a.test");
}

TEST_F(TangentLoginHandlerTest, AProxyIsNamedWithItsScheme) {
  auto handler = Show(GURL("https://b.test/"),
                      GURL("http://proxy.test:3128/"), /*proxy=*/true);
  EXPECT_TRUE(Facts().proxy);
  EXPECT_EQ(Facts().origin, "http://proxy.test:3128");
  EXPECT_TRUE(Facts().not_private);
}

TEST_F(TangentLoginHandlerTest, SignInHandsTheTypedCredentialsToTheRequest) {
  auto handler = Show(GURL("http://a.test/"), GURL("http://a.test/"));
  EXPECT_TRUE(Answer(SurfaceAnswer(Credentials{u"ada", u"lovelace"})));
  EXPECT_EQ(outcome_.calls, 1);
  ASSERT_TRUE(outcome_.credentials);
  EXPECT_EQ(outcome_.credentials->username(), u"ada");
  EXPECT_EQ(outcome_.credentials->password(), u"lovelace");
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentLoginHandlerTest, DenyAndDismissCancelTheRequest) {
  {
    auto handler = Show(GURL("http://a.test/"), GURL("http://a.test/"));
    EXPECT_TRUE(Answer(SurfaceAction::kDeny));
    EXPECT_EQ(outcome_.calls, 1);
    EXPECT_FALSE(outcome_.credentials);
    EXPECT_TRUE(Live().empty());
  }
  outcome_ = Outcome();
  auto handler = Show(GURL("http://a.test/"), GURL("http://a.test/"));
  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_EQ(outcome_.calls, 1);
  EXPECT_FALSE(outcome_.credentials);
}

TEST_F(TangentLoginHandlerTest, RejectsAnswersItDoesNotTake) {
  auto handler = Show(GURL("http://a.test/"), GURL("http://a.test/"));
  EXPECT_FALSE(Answer(SurfaceAction::kAllow));
  EXPECT_FALSE(Answer(SurfaceAction::kAllowOnce));
  EXPECT_FALSE(Answer(SurfaceAction::kRescan));
  EXPECT_FALSE(Answer(SurfaceAction::kOpenSettings));
  // No credential is listed, so no key can be chosen.
  EXPECT_FALSE(Answer(SurfaceAnswer(SurfaceAction::kChoose, {1})));
  // kSignIn without credentials cannot reach an adapter through the wire
  // parser, and the adapter refuses it anyway.
  EXPECT_FALSE(Answer(SurfaceAction::kSignIn));
  EXPECT_EQ(outcome_.calls, 0);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentLoginHandlerTest, AnAbandonedRequestTakesItsCardWithIt) {
  auto handler = Show(GURL("http://a.test/"), GURL("http://a.test/"));
  ASSERT_EQ(Live().size(), 1u);
  handler.reset();
  EXPECT_TRUE(Live().empty());
  EXPECT_EQ(outcome_.calls, 0);  // LoginHandler drops an unanswered callback.
}

}  // namespace
}  // namespace tangent::surfaces
