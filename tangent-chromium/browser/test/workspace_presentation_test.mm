// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

namespace tangent::presentation_test {

void TangentWorkspacePresentationTest::SetUpOnMainThread() {
  InProcessBrowserTest::SetUpOnMainThread();
  BrowserView *browser_view =
      BrowserView::GetBrowserViewForBrowser(browser());
  view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                       : nullptr;
  ASSERT_NE(view_, nullptr);
  view_->InitializeWorkspaceViewportForTesting();
  // The bridge is created BY the production init above — browser-test
  // windows take the AddedToWidget early-out, so asserting before init
  // always fails. A dylib-load failure still fails loudly right here.
  ASSERT_TRUE(view_->has_gpui_bridge())
      << "The GPUI dylib/bridge must load before workspace assertions";
  ASSERT_FALSE(view_->viewport_id().empty());
  ASSERT_NE(view_->transplant_controller(), nullptr);

  service_ = TangentWorkspaceService::GetInstance();
  profile_key_ = browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
  service_->EnsureCatalogInitialized(profile_key_);
  // No startup-settle wait: the deferred init's default-space selection is
  // unordered against this body AND may legitimately never commit (it no-ops
  // when it outruns catalog hydration). Every ordering is safe under the
  // coordinator's YIELDING startup entry — the default fills an untouched
  // viewport only and never stomps the body's explicit selections.
}

void TangentPeekNavigationBrowserTest::SetUpOnMainThread() {
  TangentWorkspacePresentationTest::SetUpOnMainThread();
  host_resolver()->AddRule("*", "127.0.0.1");
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest &request)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        auto response =
            std::make_unique<net::test_server::BasicHttpResponse>();
        response->set_code(net::HTTP_OK);
        response->set_content_type("text/html");
        response->set_content(
            request.relative_url == "/anchor"
                ? "<html><title>Anchor</title><a id='peek-link'>Peek</a>"
                  "</html>"
                : "<html><title>Peek destination</title>"
                  "<p>only in the peek</p></html>");
        return response;
      }));
  ASSERT_TRUE(embedded_test_server()->Start());
}

}  // namespace tangent::presentation_test
