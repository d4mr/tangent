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

void TangentWorkspacePresentationTest::AttachPeek(AttachedPeek *out,
                                                 std::string *prior_tab) {
  // The navigation fixture serves named pages. Other fixtures use the
  // standard embedded server's blank document at both sites.
  const bool named_pages = embedded_test_server()->Started();
  if (!named_pages)
    ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url =
      embedded_test_server()->GetURL("anchor.test", named_pages ? "/anchor" : "/empty.html");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(anchor));
  ASSERT_EQ(anchor->GetLastCommittedURL(), anchor_url);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid saved_id =
      bridge
          ->AddRow(base::Uuid::ParseLowercase(space_id), "Test space",
                   anchor_url, u"Peek anchor", std::nullopt,
                   base::Uuid::ParseLowercase(anchor_tab))
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  if (prior_tab) {
    *prior_tab = AddTab(space_host, true);
    SelectTab(*prior_tab);
  }
  SelectTab(anchor_tab);

  // Where GPUI would lay the Peek card; the native attach needs it.
  view_->peek_presentation().SetBounds(gfx::Rect(40, 40, 640, 480),
                                       /*corner_radius=*/12);
  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url = anchor->GetLastCommittedURL();
  intent.trigger.destination_url =
      embedded_test_server()->GetURL("peek.test", named_pages ? "/peek" : "/empty.html");
  intent.trigger.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);
  const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
  ASSERT_EQ(snapshot.peeks.size(), 1u);
  const workspace::PeekRecord opening = snapshot.peeks.front();
  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  const workspace::PeekRecord *live =
      service_->state().FindPeek(opening.target());
  ASSERT_NE(live, nullptr);
  ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
  Browser *peek_host =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(
          opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  content::WebContents *peek = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
  ASSERT_NE(peek, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(peek));
  ASSERT_EQ(peek->GetLastCommittedURL().host(), "peek.test");
  PeekOverlayPresenter *presenter =
      view_->transplant_controller()->peek_presenter();
  ASSERT_NE(presenter, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return presenter->is_attached() &&
           presenter->target().contents == peek;
  })) << "the Peek must be attached in this window";
  ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), anchor);
  out->anchor = anchor;
  out->peek = peek;
  out->target = workspace::PeekCommandTarget{
      workspace::ViewportId(view_->viewport_id()), opening.anchor.profile_key,
      opening.anchor.anchor_tab_id, opening.generation, opening.peek_tab_id};
}

void TangentWorkspacePresentationTest::DismissPeek(const AttachedPeek &peek) {
  base::test::TestFuture<workspace::PeekCommandOutcome> dismissed;
  service_->DismissPeek(peek.target, dismissed.GetCallback());
  ASSERT_EQ(dismissed.Get(), workspace::PeekCommandOutcome::kCommitted);
  ASSERT_TRUE(service_->CatalogSnapshot().peeks.empty());
  ASSERT_FALSE(view_->transplant_controller()->peek_presenter()->is_attached());
  ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), peek.anchor);
}

void TangentPeekNavigationBrowserTest::SetUpOnMainThread() {
  TangentWorkspacePresentationTest::SetUpOnMainThread();
  host_resolver()->AddRule("*", "127.0.0.1");
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest &request)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        if (request.relative_url == "/hung") {
          return std::make_unique<net::test_server::HungResponse>();
        }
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
