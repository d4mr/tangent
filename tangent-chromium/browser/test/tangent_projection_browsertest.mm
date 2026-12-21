// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/webkit/tangent_content_engine.h"

namespace tangent::presentation_test {

// Dropping a durable row into the Today list is ONE transition -- "become an
// ordinary tab" -- and it is the same transition whether the row was sitting in
// Saved or up in the Favourites grid. Only an end-to-end test shows it: the
// Rust drop table decides the event sequence, and whether that sequence LANDS
// the tab in Today is a fact about the host's two authorities afterwards.
//
// The section rule itself (Today = live AND unbound) lives in Rust now and is
// unit-tested there (`today_section_tests`). What this covers is the half Rust
// cannot see: that the emitted events actually reach that state.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DroppingADurableRowInTodayLeavesALiveTabAndNoRow) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);

  // Two rows in the same space: one plain saved row, one promoted to a
  // favourite. Both are dropped into Today by the same pair of events.
  const std::string saved_tab = AddTab(space_host, /*foreground=*/false,
                                       GURL("https://saved-to-today.example/"));
  const std::string favorite_tab = AddTab(
      space_host, /*foreground=*/false, GURL("https://fav-to-today.example/"));
  const base::Uuid saved_tab_uuid = base::Uuid::ParseLowercase(saved_tab);
  const base::Uuid favorite_tab_uuid = base::Uuid::ParseLowercase(favorite_tab);

  const base::Uuid saved_row =
      bridge
          ->AddRow(space_uuid, "Test space",
                   GURL("https://saved-to-today.example/"), u"Saved row",
                   std::nullopt, saved_tab_uuid)
          .value();
  const base::Uuid favorite_row =
      bridge
          ->AddRow(space_uuid, "Test space",
                   GURL("https://fav-to-today.example/"), u"Favourite row",
                   std::nullopt, favorite_tab_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, favorite_row.AsLowercaseString()),
                        favorite_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  // Precondition, so a later assertion cannot pass because the favourite was
  // never in the favourites host to begin with.
  ASSERT_NE(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);

  // The exact pair `frame/drag.rs` emits for DurableDropAction::
  // MaterializeThenUnsave, in order, for each source in turn.
  const auto drop_in_today = [&](const base::Uuid &row) {
    base::DictValue activated;
    activated.Set("type", "saved_tab_activated");
    activated.Set("target", SavedTargetJson(space_id, row.AsLowercaseString()));
    view_->OnGpuiEvent(EventJson(std::move(activated)));
    base::DictValue removed;
    removed.Set("type", "saved_tab_removed");
    removed.Set("target", SavedTargetJson(space_id, row.AsLowercaseString()));
    view_->OnGpuiEvent(EventJson(std::move(removed)));
    base::RunLoop().RunUntilIdle();
  };
  drop_in_today(saved_row);
  drop_in_today(favorite_row);

  // The durable rows are gone. A surviving row is what put the tab back under
  // Saved: Today membership is "live AND unbound", so un-favouriting alone
  // moves the row between folders and leaves the tab exactly where the user did
  // not want it.
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, saved_row).has_value());
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, favorite_row).has_value());

  // Both instances are live in the SPACE host. The favourite's demotion out of
  // the favourites host is part of the removal transaction; nothing else
  // performs it, which is why removal alone is the whole gesture.
  EXPECT_NE(
      TangentTabId::FindInModel(space_host->tab_strip_model(), saved_tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(space_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);
  ExpectSystemInvariants();
}

// The reload glyph's turn is driven by reload-CLASSIFIED load starts and
// nothing else. Every other loading signal keeps working when the
// classification stops arriving -- loading still goes true, the pill still
// breathes -- so the only symptom is a stop-X that sits there for the whole
// load and never twirls. That is exactly how it was reported twice.
//
// DidStartLoading cannot read a classification latched in DidStartNavigation,
// because content dispatches those the other way round:
// FrameTreeNode::TakeNavigationRequest calls DidStartLoading when the
// NavigationRequest is stored, before NavigationRequest::StartNavigation
// dispatches DidStartNavigation.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ReloadingTheDisplayedTabReportsAReloadClassifiedStart) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);

  // An ordinary navigation is NOT a reload: without this the assertion below
  // could pass off any load start as a twirl.
  const uint64_t before_navigation =
      view_->displayed_reload_starts_for_testing();
  ASSERT_TRUE(content::NavigateToURL(displayed, GURL("about:blank")));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(view_->displayed_reload_starts_for_testing(), before_navigation)
      << "a plain navigation must not be classified as a reload";

  // The production path: the GPUI reload button.
  const uint64_t before_reload = view_->displayed_reload_starts_for_testing();
  view_->OnGpuiEvent(TypedEvent("nav_reload"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->displayed_reload_starts_for_testing() > before_reload;
  })) << "reloading the displayed tab must report a reload-classified load "
         "start; without one the glyph never takes its turn";
  ExpectSystemInvariants();
}

// The bar's reload button sends the verb it shows. While it still shows the
// arrow (the first half-second of a load, while the twirl runs) a click must
// reload; only its stop X stops. The host must not re-decide from IsLoading(),
// or a reload click that lands just after a load begins would stop it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TheReloadButtonReloadsWhileLoadingAndOnlyStopStops) {
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest &)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        return std::make_unique<net::test_server::HungResponse>();
      }));
  ASSERT_TRUE(embedded_test_server()->Start());

  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);
  displayed->GetController().LoadURL(embedded_test_server()->GetURL("/hung"),
                                     content::Referrer(),
                                     ui::PAGE_TRANSITION_TYPED, std::string());
  ASSERT_TRUE(base::test::RunUntil([&] { return displayed->IsLoading(); }));

  const uint64_t before_reload = view_->displayed_reload_starts_for_testing();
  view_->OnGpuiEvent(TypedEvent("nav_reload"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->displayed_reload_starts_for_testing() > before_reload;
  })) << "a reload click on a loading page must reload, not stop";
  EXPECT_TRUE(displayed->IsLoading());

  view_->OnGpuiEvent(TypedEvent("nav_stop"));
  ASSERT_TRUE(base::test::RunUntil([&] { return !displayed->IsLoading(); }))
      << "the stop X must stop the load";
  ExpectSystemInvariants();
}

// Subframe navigations set WebContents::IsLoading() without setting
// ShouldShowLoadingUI(). Tangent's chrome loading indicator must follow
// ShouldShowLoadingUI() like Chromium's own tab strip so iframe-heavy pages
// do not spin the 120 Hz loading animation continuously.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SubframeNavigationDoesNotTriggerLoadingUi) {
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest& request)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        if (request.relative_url == "/hung") {
          return std::make_unique<net::test_server::HungResponse>();
        }
        auto response =
            std::make_unique<net::test_server::BasicHttpResponse>();
        response->set_content_type("text/html");
        response->set_content("<!doctype html><html><body>host</body></html>");
        return response;
      }));
  ASSERT_TRUE(embedded_test_server()->Start());

  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents* displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);
  ASSERT_TRUE(content::NavigateToURL(
      displayed, embedded_test_server()->GetURL("/host")));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !displayed->IsLoading() && !view_->displayed_loading_for_testing();
  }));

  // Trigger a hung subframe load: IsLoading() turns true while
  // ShouldShowLoadingUI() stays false.
  const GURL hung_url = embedded_test_server()->GetURL("/hung");
  ASSERT_TRUE(content::ExecJs(
      displayed,
      "const f = document.createElement('iframe'); f.src = '" +
          hung_url.spec() + "'; document.body.appendChild(f);"));
  ASSERT_TRUE(base::test::RunUntil([&] { return displayed->IsLoading(); }));
  EXPECT_FALSE(displayed->ShouldShowLoadingUI());
  EXPECT_FALSE(TangentContentEngine::IsLoading(displayed));
  EXPECT_FALSE(view_->displayed_loading_for_testing())
      << "subframe loads must not turn on the chrome loading indicator";

  // A primary main-frame navigation while the subframe is still loading must
  // still turn the chrome loading indicator on, and stopping it turns it off.
  displayed->GetController().LoadURL(hung_url, content::Referrer(),
                                     ui::PAGE_TRANSITION_TYPED, std::string());
  ASSERT_TRUE(base::test::RunUntil([&] {
    return displayed->ShouldShowLoadingUI() &&
           view_->displayed_loading_for_testing();
  }));
  EXPECT_TRUE(TangentContentEngine::IsLoading(displayed));

  view_->OnGpuiEvent(TypedEvent("nav_stop"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !displayed->IsLoading() && !view_->displayed_loading_for_testing();
  }));
  ExpectSystemInvariants();
}

// Projection cost must scale LINEARLY in windows, not quadratically. Every
// internal host already owns one headless TangentBrowserView whose BrowserView
// base observes that host's strip. Before 96f98a8, each visible viewport also
// installed a cross-host observer, adding W event sources before the W-window
// fan-out. Collapsing those observers hid the duplication; deleting them is
// the structural fix. The process coalescer remains the bound on event bursts,
// and one owning-host notification now fans out across windows exactly once.
//
// This measures the RATIO between one window and three rather than an absolute
// count, because a single tab add legitimately spans a variable number of tasks
// (strip mutation, navigation start, favicon landing) and the absolute figure
// moves run to run. The ratio does not: linear is ~3x, quadratic is ~9x.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ProjectionCostScalesLinearlyInWindows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  view_->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();

  const auto pushes_for_one_added_tab = [&]() {
    size_t pushes = 0;
    SetTabsPushCallbackForTesting(
        base::BindRepeating([](size_t *count, size_t) { ++*count; }, &pushes));
    AddTab(space_host, /*foreground=*/false);
    base::RunLoop().RunUntilIdle();
    SetTabsPushCallbackForTesting({});
    return pushes;
  };

  const size_t one_window = pushes_for_one_added_tab();
  ASSERT_GT(one_window, 0u) << "the baseline must actually project";

  // Three viewports on the same space. None subscribes to the host model; the
  // host's own headless view supplies the one notification and the coalesced
  // fan-out performs one projection per viewport.
  std::vector<TangentBrowserView *> views{view_};
  for (int i = 0; i < 2; ++i) {
    TangentBrowserView *extra = AddViewport();
    ASSERT_NE(extra, nullptr);
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(extra->viewport_id(), space_id,
                          selected.GetCallback());
    (void)selected.Get();
    views.push_back(extra);
  }
  for (TangentBrowserView *view : views) {
    view->tabs_projection().SyncTabs();
  }
  base::RunLoop().RunUntilIdle();

  const size_t three_windows = pushes_for_one_added_tab();
  // Only a CEILING is asserted. Coalescing makes the count sub-linear as often
  // as linear -- more windows means more triggers landing inside the same
  // task, so three windows can legitimately cost FEWER passes than one did
  // (measured: 5 then 3). A lower bound would be asserting an artifact of task
  // timing, not an invariant.
  //
  // Quadratic is what this has to catch: without coalescing, one window costs
  // about one pass per observer event and three cost nine times that. The
  // ceiling separates 9x from anything the coalesced path produces.
  LOG(INFO) << "projection scaling measurement: one_window=" << one_window
            << " three_windows=" << three_windows;
  EXPECT_LE(three_windows, one_window * 5)
      << three_windows << " projections at three windows vs " << one_window
      << " at one: the fan-out is scaling worse than linearly";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlobalSpaceCatalogPushHasOneProcessGateway) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  base::RunLoop().RunUntilIdle();

  size_t pushes = 0;
  SetSpacesPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t) { ++*count; }, &pushes));
  base::test::TestFuture<Status> renamed;
  service_->RenameSpace(space_id, "One global projection",
                        renamed.GetCallback());
  ASSERT_EQ(renamed.Get(), Status::kOk);
  base::RunLoop().RunUntilIdle();
  SetSpacesPushCallbackForTesting({});
  EXPECT_EQ(pushes, 1u)
      << "one catalog revision must enter BROWSER.spaces exactly once";
  ExpectSystemInvariants();
}

// BrowserView registers itself with its Browser's TabStripModel in its
// constructor. The Tangent macOS factory gives every non-Guest normal Browser
// a TangentBrowserView, including kSpace and kFavoritesHost Browsers; the
// internal host only returns after BrowserView::AddedToWidget has run. Thus
// each host's own view is the single projection-freshness observer. Visible
// viewports never subscribe across host/profile boundaries.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       HostViewObservationCoversEveryHostProfileScope) {
  const std::string visible_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *visible_host = AddBoundSpace(visible_space_id);
  ASSERT_NE(visible_host, nullptr);
  const std::string visible_tab_id = AddTab(visible_host, /*foreground=*/true);
  SelectSpace(visible_space_id);
  SelectTab(visible_tab_id);

  const std::string hidden_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *hidden_regular_host = AddBoundSpace(hidden_space_id);
  ASSERT_NE(hidden_regular_host, nullptr);
  ASSERT_NE(service_->CommittedSpaceId(view_->viewport_id()), hidden_space_id);
  for (int i = 0; i < 3; ++i) {
    AddTab(hidden_regular_host, /*foreground=*/false);
  }
  base::RunLoop().RunUntilIdle();

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  BrowserView *incognito_browser_view =
      BrowserView::GetBrowserViewForBrowser(incognito);
  ASSERT_NE(incognito_browser_view, nullptr);
  auto *incognito_view =
      views::AsViewClass<TangentBrowserView>(incognito_browser_view);
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();

  const std::string ephemeral_space_id =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(ephemeral_space_id.empty());
  Browser *ephemeral_host = service_->SpaceHostBrowser(ephemeral_space_id);
  ASSERT_EQ(ephemeral_host, incognito);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetOrCreateFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  AddTab(favorites_host, /*foreground=*/false);

  // A default-profile-only implementation is the strongest partial fix that
  // the original two-window test would miss. Bind both host kinds for a
  // second loaded durable profile and require the same owning-view route.
  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Host Observation Scope", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *secondary_profile = profile_created.Get();
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<Status> secondary_added;
  service_->AddSpaceForTesting(secondary_space_id, secondary_profile_key,
                     "Second profile space", "", /*theme_colors=*/{},
                     /*theme_grain=*/0.0, /*theme_appearance=*/0,
                     /*theme_translucency=*/0.0, secondary_added.GetCallback());
  ASSERT_EQ(secondary_added.Get(), Status::kOk);
  std::optional<TangentPresenterManager::RegisteredSpaceHost>
      secondary_registered =
          TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
              secondary_space_id, secondary_profile);
  ASSERT_TRUE(secondary_registered);
  Browser *secondary_space_host = secondary_registered->browser.get();
  ASSERT_NE(secondary_space_host, nullptr);
  base::test::TestFuture<Status> secondary_bound;
  service_->BindHost(secondary_space_id, secondary_profile_key,
                     secondary_registered->handle,
                     secondary_bound.GetCallback());
  ASSERT_EQ(secondary_bound.Get(), Status::kOk);
  AddTab(secondary_space_host, /*foreground=*/false);
  AddTab(secondary_space_host, /*foreground=*/false);
  Browser *secondary_favorites_host =
      TangentPresenterManager::GetInstance()->GetOrCreateFavoritesBrowser(
          secondary_profile);
  ASSERT_NE(secondary_favorites_host, nullptr);
  AddTab(secondary_favorites_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();

  // Every authority-visible space host has a TangentBrowserView. Permanent
  // hosts are headless; the ephemeral host is its visible Incognito viewport.
  for (const auto &[space_id, host] : service_->LiveSpaceHosts()) {
    ASSERT_NE(host, nullptr) << space_id;
    BrowserView *host_browser_view =
        BrowserView::GetBrowserViewForBrowser(host);
    ASSERT_NE(host_browser_view, nullptr) << space_id;
    auto *host_view = views::AsViewClass<TangentBrowserView>(host_browser_view);
    ASSERT_NE(host_view, nullptr) << space_id;
    EXPECT_EQ(host_view->is_headless_home_browser(), IsInternalBrowser(host))
        << space_id;
  }
  for (Browser *host : {favorites_host, secondary_favorites_host}) {
    BrowserView *favorites_browser_view =
        BrowserView::GetBrowserViewForBrowser(host);
    ASSERT_NE(favorites_browser_view, nullptr);
    auto *favorites_view =
        views::AsViewClass<TangentBrowserView>(favorites_browser_view);
    ASSERT_NE(favorites_view, nullptr);
    EXPECT_TRUE(favorites_view->is_headless_home_browser());
  }

  const auto projected_tab_count = [](TangentBrowserView *target) {
    size_t count = std::numeric_limits<size_t>::max();
    SetTabsPushCallbackForTesting(base::BindRepeating(
        [](size_t *out, size_t pushed) { *out = pushed; }, &count));
    target->tabs_projection().SyncTabs();
    SetTabsPushCallbackForTesting({});
    return count;
  };
  const size_t regular_tabs_before = projected_tab_count(view_);
  const size_t ephemeral_tabs_before = projected_tab_count(incognito_view);
  ASSERT_NE(regular_tabs_before, std::numeric_limits<size_t>::max());
  ASSERT_NE(ephemeral_tabs_before, std::numeric_limits<size_t>::max());
  ASSERT_GT(regular_tabs_before, ephemeral_tabs_before + 1);
  base::RunLoop().RunUntilIdle();

  const auto notify_and_expect_projection =
      [](TabStripModel *model, size_t expected_tabs, const char *failure) {
        ASSERT_NE(model, nullptr);
        ASSERT_GT(model->count(), 0);
        bool saw_projection = false;
        SetTabsPushCallbackForTesting(base::BindRepeating(
            [](size_t expected, bool *saw, size_t pushed) {
              *saw = *saw || pushed == expected;
            },
            expected_tabs, &saw_projection));
        model->NotifyTabChanged(model->GetTabAtIndex(model->count() - 1),
                                TabChangeType::kAll);
        base::RunLoop().RunUntilIdle();
        SetTabsPushCallbackForTesting({});
        EXPECT_TRUE(saw_projection) << failure;
      };

  // Incognito syncs last, then durable and favorites-host OnTabChangedAt
  // notifications must still enter the fan-out through their own headless
  // views. No process-global watched set exists for a viewport to replace.
  view_->tabs_projection().SyncTabs();
  incognito_view->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();
  notify_and_expect_projection(
      hidden_regular_host->tab_strip_model(), regular_tabs_before,
      "a hidden durable host's own view must project tab changes after an "
      "Incognito viewport synced last");
  notify_and_expect_projection(
      favorites_host->tab_strip_model(), regular_tabs_before,
      "a favorites host's own headless view must project tab changes");
  notify_and_expect_projection(
      secondary_space_host->tab_strip_model(), regular_tabs_before,
      "a second durable profile's space-host view must project tab changes");
  notify_and_expect_projection(
      secondary_favorites_host->tab_strip_model(), regular_tabs_before,
      "a second durable profile's favorites-host view must project tab "
      "changes");

  // Structural strip changes use the same owning view's deferred projection
  // gate. Keep the original end-to-end hidden-host mutation receipt.
  bool saw_regular_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_regular_push));
  AddTab(hidden_regular_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_regular_push)
      << "mutating a hidden regular host after Incognito synced last must "
         "push the regular GPUI tab projection";

  bool saw_second_profile_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 2, &saw_second_profile_push));
  AddTab(secondary_space_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_second_profile_push)
      << "structural adds in a second durable profile must project";

  bool saw_favorites_removal_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_favorites_removal_push));
  secondary_favorites_host->tab_strip_model()->CloseWebContentsAt(0,
                                                                  CLOSE_NONE);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_favorites_removal_push)
      << "structural removals in a second-profile favorites host must project";

  bool saw_replacement_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_replacement_push));
  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(secondary_profile));
  TabStripModel *secondary_model = secondary_space_host->GetTabStripModel();
  std::unique_ptr<content::WebContents> discarded =
      secondary_model->DiscardWebContents(secondary_model->GetWebContentsAt(0),
                                          std::move(replacement));
  ASSERT_NE(discarded, nullptr);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_replacement_push)
      << "kReplaced in a second durable profile must project";

  // Reverse the order. The ephemeral Browser's visible Incognito view owns
  // its strip observation just as each internal host's headless view owns its
  // own; a regular viewport's last projection cannot affect either route.
  incognito_view->tabs_projection().SyncTabs();
  view_->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();
  notify_and_expect_projection(
      ephemeral_host->tab_strip_model(), ephemeral_tabs_before,
      "the Incognito host view must project tab changes after a regular "
      "viewport synced last");
  bool saw_ephemeral_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      ephemeral_tabs_before + 1, &saw_ephemeral_push));
  AddTab(ephemeral_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_ephemeral_push)
      << "mutating the ephemeral host after a regular viewport synced last "
         "must push the Incognito GPUI tab projection";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SavedProjectionObservesEveryLoadedProfileInBothDirections) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  SelectSpace(primary_space_id);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Saved Projection Scope", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *secondary_profile = profile_created.Get();
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();

  base::test::TestFuture<Status> secondary_added;
  service_->AddSpaceForTesting(secondary_space_id, secondary_profile_key,
                     "Saved projection neighbour", "",
                     /*theme_colors=*/{}, /*theme_grain=*/0.0,
                     /*theme_appearance=*/0, /*theme_translucency=*/0.0,
                     secondary_added.GetCallback());
  ASSERT_EQ(secondary_added.Get(), Status::kOk);
  std::optional<TangentPresenterManager::RegisteredSpaceHost>
      secondary_registered =
          TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
              secondary_space_id, secondary_profile);
  ASSERT_TRUE(secondary_registered);
  base::test::TestFuture<Status> secondary_bound;
  service_->BindHost(secondary_space_id, secondary_profile_key,
                     secondary_registered->handle,
                     secondary_bound.GetCallback());
  ASSERT_EQ(secondary_bound.Get(), Status::kOk);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));

  // Catalog/profile publication must establish the process source set; the
  // test does not manually invoke the serializer to make observation happen.
  base::RunLoop().RunUntilIdle();

  const auto mutate_externally_and_expect_payload =
      [&](TangentSavedTabBridge *bridge, const std::string &space_id,
          const std::string &profile_key, const std::string &url,
          const std::u16string &title) {
        bool saw_exact_row = false;
        SetSavedTabsPushCallbackForTesting(base::BindRepeating(
            [](const std::string &expected_profile,
               const std::string &expected_url,
               const std::string &expected_title, bool *saw,
               uintptr_t, const std::vector<GpuiSavedTabInfo> &rows) {
              *saw |= std::ranges::any_of(rows, [&](const auto &row) {
                return row.profile_key == expected_profile &&
                       row.url == expected_url && row.title == expected_title;
              });
            },
            profile_key, url, base::UTF16ToUTF8(title), &saw_exact_row));
        std::optional<base::Uuid> added = bridge->AddRow(
            base::Uuid::ParseLowercase(space_id), "External saved mutation",
            GURL(url), title, std::nullopt, base::Uuid::GenerateRandomV4());
        base::RunLoop().RunUntilIdle();
        SetSavedTabsPushCallbackForTesting({});
        EXPECT_TRUE(added.has_value());
        EXPECT_TRUE(saw_exact_row)
            << "the GPUI saved payload must carry the externally added row";
      };

  // The window displays profile A. Mutating B is the original missing edge.
  mutate_externally_and_expect_payload(
      secondary_bridge, secondary_space_id, secondary_profile_key,
      "https://saved-projection-secondary.example/", u"Secondary external");

  // Reverse the direction so a partial implementation that subscribes only
  // to the initially foreign profile cannot satisfy the test.
  SelectSpace(secondary_space_id);
  base::RunLoop().RunUntilIdle();
  mutate_externally_and_expect_payload(
      primary_bridge, primary_space_id, profile_key_,
      "https://saved-projection-primary.example/", u"Primary external");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    LoadingExistingProfileInvalidatesSavedProjectionSources) {
  ProfileManager *manager = g_browser_process->profile_manager();
  ASSERT_NE(manager, nullptr);
  const base::FilePath profile_path =
      manager->GenerateNextProfileDirectoryPath();
  ASSERT_TRUE(base::CreateDirectory(profile_path));
  ProfileAttributesInitParams params;
  params.profile_path = profile_path;
  params.profile_name = u"Existing projection profile";
  params.user_name = u"existing-projection@example.test";
  manager->GetProfileAttributesStorage().AddProfile(std::move(params));

  const std::string profile_key = profile_path.BaseName().AsUTF8Unsafe();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<Status> added;
  service_->AddSpaceForTesting(space_id, profile_key, "Existing profile space", "",
                     /*theme_colors=*/{}, /*theme_grain=*/0.0,
                     /*theme_appearance=*/0, /*theme_translucency=*/0.0,
                     added.GetCallback());
  ASSERT_EQ(added.Get(), Status::kOk);

  // Drain every catalog/attributes invalidation while the profile is still
  // unloaded. Only ProfileManagerObserver::OnProfileAdded(Profile*) can make
  // the subsequent regular-profile load enter the saved source set.
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(manager->GetProfileByPath(profile_path), nullptr);
  base::test::TestFuture<Profile *> loaded;
  ASSERT_TRUE(manager->LoadProfileByPath(profile_path, /*incognito=*/false,
                                         loaded.GetCallback()));
  Profile *profile = loaded.Get();
  ASSERT_NE(profile, nullptr);
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  base::RunLoop().RunUntilIdle();

  bool saw_row = false;
  const std::string expected_url =
      "https://existing-profile-load-projection.example/";
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](const std::string &expected_profile, const std::string &expected_url,
         bool *saw, uintptr_t, const std::vector<GpuiSavedTabInfo> &rows) {
        *saw |= std::ranges::any_of(rows, [&](const auto &row) {
          return row.profile_key == expected_profile && row.url == expected_url;
        });
      },
      profile_key, expected_url, &saw_row));
  EXPECT_TRUE(bridge->AddRow(base::Uuid::ParseLowercase(space_id),
                             "Existing profile space", GURL(expected_url),
                             u"Loaded existing profile", std::nullopt,
                             base::Uuid::GenerateRandomV4()));
  base::RunLoop().RunUntilIdle();
  SetSavedTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_row)
      << "loading an existing profile must subscribe to its BookmarkModel";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    CatalogPersistenceIgnoresPresentationButProjectsOneDurableRevision) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const std::string first_tab = AddTab(space_host, /*foreground=*/true);
  const std::string second_tab = AddTab(space_host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);
  base::RunLoop().RunUntilIdle();

  SpaceRegistry *registry = SpaceRegistry::GetInstance();
  const size_t before_presentation =
      registry->project_snapshot_call_count_for_testing();

  // This commits a new DisplayedPresentation and WorkspaceState revision but
  // leaves the committed space and every byte in TangentSpaces.json alone.
  SelectTab(second_tab);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(registry->project_snapshot_call_count_for_testing(),
            before_presentation)
      << "a displayed-tab-only revision must not reach ProjectSnapshot";

  base::test::TestFuture<Status> renamed;
  service_->RenameSpace(space_id, "Durable rename", renamed.GetCallback());
  ASSERT_EQ(renamed.Get(), Status::kOk);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(registry->project_snapshot_call_count_for_testing(),
            before_presentation + 1)
      << "one durable catalog revision must reach ProjectSnapshot exactly "
         "once";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       InvariantRejectsOrphanedParkedPeekHost) {
  Profile *profile = browser()->GetProfile();
  ASSERT_NE(profile, nullptr);
  const workspace::ProfileScopedAnchor anchor{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> orphan =
      TangentPresenterManager::GetInstance()->CreatePeekBrowser(profile, anchor,
                                                  /*generation=*/73);
  ASSERT_TRUE(orphan);

  // Peek and space hosts share ONE registry, one handle allocator, and one
  // live-Browser resolver. The strong types are the compile-time half of that
  // guarantee; these are the runtime half: neither accessor may answer for
  // the other's role, and the two handle spaces never overlap.
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolvePeekHost(
                orphan->handle),
            orphan->browser);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                workspace::HostHandle(orphan->handle.value())),
            nullptr)
      << "a Peek incarnation must never resolve through the space accessor";
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      TangentPresenterManager::GetInstance()->PeekHostFor(orphan->browser);
  ASSERT_TRUE(binding);
  EXPECT_EQ(binding->handle, orphan->handle);
  EXPECT_EQ(binding->anchor, anchor);
  EXPECT_EQ(binding->generation, 73u);
  for (const workspace::SpaceRecord &space :
       service_->CatalogSnapshot().spaces) {
    if (space.host) {
      EXPECT_NE(space.host->value(), orphan->handle.value())
          << "space and Peek handles share one process-global allocator";
    }
  }
  EXPECT_EQ(TangentPresenterManager::GetInstance()->PeekHostFor(
                AddBoundSpace(base::Uuid::GenerateRandomV4()
                                  .AsLowercaseString())),
            std::nullopt)
      << "a space host must never resolve as a Peek binding";

  const TangentInvariantResult malformed = TangentInvariants::Check();
  EXPECT_FALSE(malformed.ok());
  EXPECT_TRUE(
      std::ranges::any_of(malformed.errors, [](const std::string &error) {
        return error.starts_with("orphaned parked Peek host handle ");
      }));

  TangentPresenterManager::GetInstance()->RetirePeekHost(orphan->handle);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

}  // namespace tangent::presentation_test
