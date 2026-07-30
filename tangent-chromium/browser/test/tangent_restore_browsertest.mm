// Copyright 2026 The Tangent Authors

// Restart proof for the production workspace/session stack. PRE_ writes
// through WorkspaceCoordinator, permanent Browser hosts, SessionService, and
// BookmarkModel; the paired test relaunches on the same profile directory and
// verifies restore/adoption receipts rather than a parallel test serializer.

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/prefs/session_startup_pref.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using workspace::FavoriteMutationOutcome;
using workspace::SelectionOutcome;
using workspace::SpaceRecord;
using workspace::Status;
using workspace::TabSelectionOutcome;
using workspace::WorkspaceSnapshot;

constexpr char kFirstSpaceId[] = "10000000-0000-4000-8000-000000000001";
constexpr char kSecondSpaceId[] = "20000000-0000-4000-8000-000000000002";
constexpr char kFirstSpaceName[] = "Restore Alpha";
constexpr char kSecondSpaceName[] = "Restore Beta";
constexpr char kFirstSpaceIcon[] = "phosphor:planet";
constexpr char kSecondSpaceIcon[] = "🧭";
constexpr char kFolderIcon[] = "phosphor:folder-open";

class TangentRestoreBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest& request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          auto response =
              std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_code(net::HTTP_OK);
          response->set_content_type("text/html");
          response->set_content("<html><title>Tangent restore</title></html>");
          return response;
        }));
    ASSERT_TRUE(embedded_test_server()->Start());
    BrowserView* browser_view =
        BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                         : nullptr;
    ASSERT_NE(view_, nullptr);
    if (view_->viewport_id().empty()) {
      view_->InitializeWorkspaceViewportForTesting();
    }
    // The bridge is created BY the init above (browser-test windows take the
    // AddedToWidget early-out); assert only after it ran.
    ASSERT_TRUE(view_->has_gpui_bridge())
        << "The GPUI dylib/bridge must load before restore assertions";
    ASSERT_FALSE(view_->viewport_id().empty());

    profile_key_ = browser()->profile()->GetBaseName().AsUTF8Unsafe();
    service_ = TangentWorkspaceService::GetInstance();
    service_->EnsureCatalogInitialized(profile_key_);
    saved_ = TangentSavedTabBridge::GetForProfile(browser()->profile());
    ASSERT_NE(saved_, nullptr);
    ASSERT_TRUE(saved_->ready());
  }

  void AddSpace(const std::string& space_id,
                const std::string& name,
                const std::string& icon) {
    base::test::TestFuture<Status> result;
    service_->AddSpace(space_id, profile_key_, name, icon,
                       /*theme_colors=*/{}, /*theme_grain=*/0.0,
                       /*theme_appearance=*/0,
                       /*theme_translucency=*/0.0,
                       /*theme_sidebar_glass=*/0.0,
                       /*theme_palette_glass=*/0.0, result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  Browser* CreateAndBindHost(const std::string& space_id) {
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->profile());
    EXPECT_TRUE(registered);
    if (!registered) {
      return nullptr;
    }
    base::test::TestFuture<Status> bound;
    service_->BindHost(space_id, profile_key_, registered->handle,
                       bound.GetCallback());
    EXPECT_EQ(bound.Get(), Status::kOk);
    return registered->browser.get();
  }

  std::string AddTab(Browser* host, const GURL& url, bool foreground) {
    chrome::AddTabAt(host, url, -1, foreground);
    content::WebContents* contents = host->tab_strip_model()->GetWebContentsAt(
        host->tab_strip_model()->count() - 1);
    // A transient WebContents with no committed NavigationEntry is not a
    // restorable tab. Await the owned test-server receipt so PRE proves
    // SessionService persistence, not merely in-memory strip occupancy.
    EXPECT_TRUE(content::WaitForLoadStop(contents));
    EXPECT_EQ(contents->GetLastCommittedURL(), url);
    return TangentTabId::GetOrCreate(contents).AsLowercaseString();
  }

  void SelectSpace(const std::string& space_id) {
    base::test::TestFuture<SelectionOutcome> result;
    service_->SelectSpace(view_->viewport_id(), space_id, result.GetCallback());
    ASSERT_EQ(result.Get(), SelectionOutcome::kCommitted);
  }

  void SelectTab(const std::string& tab_id) {
    base::test::TestFuture<TabSelectionOutcome> result;
    service_->SelectTab(view_->viewport_id(), tab_id, result.GetCallback());
    ASSERT_EQ(result.Get(), TabSelectionOutcome::kSelected);
  }

  const SpaceRecord* FindSpace(const WorkspaceSnapshot& snapshot,
                               const std::string& space_id) {
    auto it = std::ranges::find(snapshot.spaces, workspace::SpaceId(space_id),
                                &SpaceRecord::id);
    return it == snapshot.spaces.end() ? nullptr : &*it;
  }

  void ExpectCleanInvariants() {
    const TangentInvariantResult result = TangentInvariants::Check();
    EXPECT_TRUE(result.ok())
        << (result.errors.empty() ? std::string() : result.errors.front());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  raw_ptr<TangentSavedTabBridge> saved_ = nullptr;
  std::string profile_key_;
};

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_ProductionWorkspaceRoundTrips) {
  // Persist this session across the PRE_ relaunch: without the LAST startup
  // pref, the session file is not treated as restorable and the replayed
  // hosts come back tabless (standard Chromium PRE_ restore-test pattern).
  SessionStartupPref::SetStartupPref(
      browser()->profile(), SessionStartupPref(SessionStartupPref::LAST));
  AddSpace(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpace(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  Browser* first_host = CreateAndBindHost(kFirstSpaceId);
  Browser* second_host = CreateAndBindHost(kSecondSpaceId);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);

  const std::string first_tab =
      AddTab(first_host, embedded_test_server()->GetURL("/alpha/one"),
             /*foreground=*/true);
  AddTab(first_host, embedded_test_server()->GetURL("/alpha/two"),
         /*foreground=*/false);
  const std::string second_tab =
      AddTab(second_host, embedded_test_server()->GetURL("/beta/one"),
             /*foreground=*/true);
  AddTab(second_host, embedded_test_server()->GetURL("/beta/two"),
         /*foreground=*/false);

  SelectSpace(kFirstSpaceId);
  SelectTab(first_tab);

  const base::Uuid first_space_uuid = base::Uuid::ParseLowercase(kFirstSpaceId);
  const base::Uuid first_tab_uuid = base::Uuid::ParseLowercase(first_tab);
  const std::optional<base::Uuid> saved_id =
      saved_->AddRow(first_space_uuid, kFirstSpaceName,
                     embedded_test_server()->GetURL("/alpha/one"),
                     u"Favorite across restart", std::nullopt, first_tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<FavoriteMutationOutcome> favorited;
  service_->SetFavorite(kFirstSpaceId, saved_id->AsLowercaseString(), first_tab,
                        true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), FavoriteMutationOutcome::kCommitted);

  const base::Uuid second_space_uuid =
      base::Uuid::ParseLowercase(kSecondSpaceId);
  const std::optional<base::Uuid> folder = saved_->CreateFolder(
      second_space_uuid, kSecondSpaceName, u"Restore Folder");
  ASSERT_TRUE(folder);
  ASSERT_TRUE(saved_->SetFolderIcon(second_space_uuid, *folder, kFolderIcon));

  // Drive the second host through the same production presentation stack.
  SelectSpace(kSecondSpaceId);
  SelectTab(second_tab);
  base::RunLoop().RunUntilIdle();

  ASSERT_NE(TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                browser()->profile()),
            nullptr);
  ExpectCleanInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       ProductionWorkspaceRoundTrips) {
  const WorkspaceSnapshot hydrated = service_->CatalogSnapshot();
  const SpaceRecord* first = FindSpace(hydrated, kFirstSpaceId);
  const SpaceRecord* second = FindSpace(hydrated, kSecondSpaceId);
  ASSERT_NE(first, nullptr);
  ASSERT_NE(second, nullptr);
  EXPECT_EQ(first->name, kFirstSpaceName);
  EXPECT_EQ(first->icon, kFirstSpaceIcon);
  EXPECT_EQ(second->name, kSecondSpaceName);
  EXPECT_EQ(second->icon, kSecondSpaceIcon);

  // A normal selection is the production lazy-restore gateway. Its terminal
  // commit proves adoption and host preparation completed before attachment.
  SelectSpace(kFirstSpaceId);
  SelectSpace(kSecondSpaceId);
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(service_->IsProfileRestoreCompleteForTesting(profile_key_));

  Browser* first_host = service_->SpaceHostBrowser(kFirstSpaceId);
  Browser* second_host = service_->SpaceHostBrowser(kSecondSpaceId);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);
  // The favorites HOST is a runtime effect, materialized on demand — only
  // favorite MEMBERSHIP (BookmarkModel) must survive restart. Adoption
  // covers the case where Chromium's restore rematerialized the host; when
  // it did not, the production saved-row activation lazily creates it.
  // Assert the real contract: membership survived, and activation yields
  // exactly one live instance in exactly one favorites host.
  {
    const std::vector<TangentSavedTabBridge::Row> restored_favorites =
        saved_->FavoriteRows();
    ASSERT_EQ(restored_favorites.size(), 1u);
    view_->HandleSavedTabActivatedForTesting(
        restored_favorites.front().saved_id.AsLowercaseString());
    base::RunLoop().RunUntilIdle();
  }
  Browser* favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->profile());
  ASSERT_NE(favorites_host, nullptr);

  std::map<std::string, int> space_host_count;
  int favorites_host_count = 0;
  std::set<std::string> live_tab_ids;
  size_t live_tab_count = 0;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    Browser* candidate =
        window ? window->GetBrowserForMigrationOnly() : nullptr;
    if (!candidate || candidate->profile() != browser()->profile()) {
      continue;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(candidate->session_id().id());
    if (!info || (info->role != InternalBrowserRole::kSpace &&
                  info->role != InternalBrowserRole::kFavoritesHost)) {
      continue;
    }
    if (info->role == InternalBrowserRole::kSpace) {
      ++space_host_count[info->space_id];
    } else {
      ++favorites_host_count;
    }
    for (int index = 0; index < candidate->tab_strip_model()->count();
         ++index) {
      content::WebContents* contents =
          candidate->tab_strip_model()->GetWebContentsAt(index);
      const base::Uuid* tab_id = TangentTabId::Get(contents);
      ASSERT_NE(tab_id, nullptr);
      ASSERT_TRUE(tab_id->is_valid());
      ++live_tab_count;
      EXPECT_TRUE(live_tab_ids.insert(tab_id->AsLowercaseString()).second)
          << "duplicate TangentTabId " << tab_id->AsLowercaseString();
    }
  }
  EXPECT_EQ(space_host_count[kFirstSpaceId], 1);
  EXPECT_EQ(space_host_count[kSecondSpaceId], 1);
  for (const auto& [space_id, count] : space_host_count) {
    EXPECT_EQ(count, 1) << "duplicate restored host for " << space_id;
  }
  EXPECT_EQ(favorites_host_count, 1);
  // PRE created four live tabs. Favoriting moved one from the first space
  // host into the favorites host, so exact post-restart ownership is 1+2+1.
  // Counts are the non-vacuous persistence receipt; iterating surviving tabs
  // alone would pass after losing every original space tab.
  EXPECT_EQ(first_host->tab_strip_model()->count(), 1);
  EXPECT_EQ(second_host->tab_strip_model()->count(), 2);
  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 1);
  EXPECT_EQ(live_tab_count, 4u);

  const std::vector<TangentSavedTabBridge::Row> favorites =
      saved_->FavoriteRows();
  ASSERT_EQ(favorites.size(), 1u);
  ASSERT_TRUE(favorites.front().tab_id.is_valid());
  EXPECT_NE(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorites.front().tab_id),
            nullptr);

  const std::vector<TangentSavedTabBridge::Row> rows =
      saved_->RowsForSpace(base::Uuid::ParseLowercase(kSecondSpaceId));
  auto folder =
      std::ranges::find_if(rows, [](const TangentSavedTabBridge::Row& row) {
        return row.is_folder && row.title == u"Restore Folder";
      });
  ASSERT_NE(folder, rows.end());
  EXPECT_EQ(folder->icon, kFolderIcon);

  // Active-space choice is deliberately absent: it is not session-persisted.
  ExpectCleanInvariants();
}

}  // namespace
}  // namespace tangent
