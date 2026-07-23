// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Production-path proof for the checked workspace presentation transaction.
// Unlike tangent_split_presenter_browsertest.mm (the retained primitive-level
// transplant proof), this drives the real viewport registration, workspace
// service/coordinator, permanent hosts, presentation backend, and
// DisplayContext attachment-agreement lookup end to end.

#import <AppKit/AppKit.h>

#include <optional>
#include <set>
#include <string>
#include <variant>

#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

using workspace::DisplayedSplit;
using workspace::DisplayedTab;
using workspace::RefreshOutcome;
using workspace::SelectionOutcome;
using workspace::SpaceId;
using workspace::Status;
using workspace::TabId;
using workspace::TabSelectionOutcome;
using workspace::ViewportId;
using workspace::ViewportRecord;

class TangentWorkspacePresentationTest : public InProcessBrowserTest {
 protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    BrowserView* browser_view =
        BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view
                ? views::AsViewClass<TangentBrowserView>(browser_view)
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
    profile_key_ = browser()->profile()->GetBaseName().AsUTF8Unsafe();
    service_->EnsureCatalogInitialized(profile_key_);
    // No startup-settle wait: the deferred init's default-space selection is
    // unordered against this body AND may legitimately never commit (it
    // no-ops when it outruns catalog hydration). Every ordering is safe
    // under the coordinator's YIELDING startup entry — the default fills an
    // untouched viewport only and never stomps the body's explicit
    // selections.
  }

  Browser* AddBoundSpace(const std::string& space_id) {
    base::test::TestFuture<Status> added;
    service_->AddSpace(space_id, profile_key_, "Test space", "",
                       /*theme_colors=*/{}, /*theme_grain=*/0.0,
                       /*theme_appearance=*/0,
                       /*theme_translucency=*/0.0,
                       /*theme_sidebar_glass=*/0.0,
                       /*theme_palette_glass=*/0.0, added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);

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

  static std::string AddTab(Browser* host, bool foreground) {
    chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1, foreground);
    content::WebContents* contents =
        host->tab_strip_model()->GetWebContentsAt(
            host->tab_strip_model()->count() - 1);
    return TangentTabId::GetOrCreate(contents).AsLowercaseString();
  }

  void SelectSpace(const std::string& space_id) {
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(view_->viewport_id(), space_id,
                          selected.GetCallback());
    ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  }

  void SelectTab(const std::string& tab_id) {
    base::test::TestFuture<TabSelectionOutcome> selected;
    service_->SelectTab(view_->viewport_id(), tab_id, selected.GetCallback());
    ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  }

  void Refresh() {
    base::test::TestFuture<RefreshOutcome> refreshed;
    service_->RefreshPresentation(view_->viewport_id(),
                                  refreshed.GetCallback());
    ASSERT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  }

  const ViewportRecord* Record() const {
    return service_->state().FindViewport(ViewportId(view_->viewport_id()));
  }

  void ExpectAttachmentAgreement(Browser* expected_owner) {
    // Resolve clears owner_browser precisely when AttachmentAgrees rejects
    // the complete logical/native presentation.
    DisplayContext context =
        DisplayContextRegistry::GetInstance()->ForViewport(browser());
    ASSERT_EQ(context.owner_browser, expected_owner);
    EXPECT_TRUE(DisplayContextRegistry::GetInstance()->IsCommitted(context));
  }

  void ExpectSingle(const std::string& space_id,
                    const std::string& tab_id,
                    Browser* owner) {
    const ViewportRecord* record = Record();
    ASSERT_NE(record, nullptr);
    ASSERT_EQ(record->committed_space_id, SpaceId(space_id));
    ASSERT_TRUE(record->displayed);
    const DisplayedTab* single =
        std::get_if<DisplayedTab>(&*record->displayed);
    ASSERT_NE(single, nullptr);
    EXPECT_EQ(single->tab_id, TabId(tab_id));
    ASSERT_NE(service_->state().DisplayingViewport(TabId(tab_id)), nullptr);
    EXPECT_EQ(service_->state().DisplayingViewport(TabId(tab_id))->id,
              ViewportId(view_->viewport_id()));
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 1u);
    ExpectAttachmentAgreement(owner);
  }

  const DisplayedSplit* ExpectSplit(const std::string& space_id,
                                    const std::string& first_tab_id,
                                    const std::string& second_tab_id,
                                    const std::string& active_tab_id,
                                    Browser* owner) {
    const ViewportRecord* record = Record();
    EXPECT_NE(record, nullptr);
    if (!record || !record->displayed) {
      return nullptr;
    }
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    const DisplayedSplit* split =
        std::get_if<DisplayedSplit>(&*record->displayed);
    EXPECT_NE(split, nullptr);
    if (!split) {
      return nullptr;
    }
    const std::set<TabId> panes = {split->panes[0].tab_id,
                                   split->panes[1].tab_id};
    EXPECT_EQ(panes, (std::set<TabId>{TabId(first_tab_id),
                                      TabId(second_tab_id)}));
    EXPECT_TRUE(split->active_pane == 0 || split->active_pane == 1);
    if (split->active_pane != 0 && split->active_pane != 1) {
      return nullptr;
    }
    EXPECT_EQ(split->panes[split->active_pane].tab_id, TabId(active_tab_id));
    for (const TabId& pane : panes) {
      const ViewportRecord* claimant =
          service_->state().DisplayingViewport(pane);
      EXPECT_NE(claimant, nullptr);
      if (claimant) {
        EXPECT_EQ(claimant->id, ViewportId(view_->viewport_id()));
      }
    }
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 2u);
    ExpectAttachmentAgreement(owner);
    return split;
  }

  void ExpectLanding(const std::string& space_id, Browser* owner) {
    const ViewportRecord* record = Record();
    ASSERT_NE(record, nullptr);
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    EXPECT_FALSE(record->displayed);
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 0u);
    ExpectAttachmentAgreement(owner);
  }

  void ExpectSystemInvariants() {
    const TangentInvariantResult checked = TangentInvariants::Check();
    EXPECT_TRUE(checked.ok())
        << (checked.errors.empty() ? std::string()
                                   : checked.errors.front());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  std::string profile_key_;
};

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ProductionCoordinatorKeepsStateClaimsAndAttachmentInAgreement) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string empty_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* first_host = AddBoundSpace(first_space);
  Browser* empty_host = AddBoundSpace(empty_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(empty_host, nullptr);

  const std::string first_tab = AddTab(first_host, /*foreground=*/true);
  const std::string second_tab = AddTab(first_host, /*foreground=*/false);

  // Space commit plus an explicit coordinator tab selection: Single.
  SelectSpace(first_space);
  SelectTab(first_tab);
  ExpectSingle(first_space, first_tab, first_host);

  // Create the host-model split through the production UI command. The
  // hidden-host observer schedules the real coordinator refresh, which must
  // claim and attach both panes.
  view_->HandleSplitCreateForTesting(second_tab);
  base::RunLoop().RunUntilIdle();
  ASSERT_NE(ExpectSplit(first_space, first_tab, second_tab, first_tab,
                       first_host),
            nullptr);
  content::WebContents* first_contents =
      TangentTabId::FindInModel(
          first_host->tab_strip_model(),
          base::Uuid::ParseLowercase(first_tab));
  content::WebContents* second_contents =
      TangentTabId::FindInModel(
          first_host->tab_strip_model(),
          base::Uuid::ParseLowercase(second_tab));
  ASSERT_NE(first_contents, nullptr);
  ASSERT_NE(second_contents, nullptr);
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(first_contents)
                .viewport_browser,
            browser());
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(second_contents)
                .viewport_browser,
            browser());

  // Leave logical Split untouched but collapse the native effect to its active
  // Single. The missing second pane must make complete AttachmentAgrees fail
  // closed; refreshing restores the full Split.
  content::WebContents* active =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(active, nullptr);
  ASSERT_TRUE(view_->transplant_controller()->ReplaceAttached(active,
                                                               first_host));
  ASSERT_EQ(view_->transplant_controller()->pane_count(), 1u);
  DisplayContext disagreed =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  EXPECT_EQ(disagreed.owner_browser, nullptr);
  EXPECT_FALSE(DisplayContextRegistry::GetInstance()->IsCommitted(disagreed));
  Refresh();
  ASSERT_NE(ExpectSplit(first_space, first_tab, second_tab, first_tab,
                       first_host),
            nullptr);

  // Selecting the other pane keeps the whole split and changes only its
  // active pane in logical and native presentation.
  SelectTab(second_tab);
  ASSERT_NE(ExpectSplit(first_space, first_tab, second_tab, second_tab,
                       first_host),
            nullptr);

  // Dissolve through the production command/observer path: Single and only
  // the selected pane remains claimed.
  view_->HandleSplitCloseForTesting();
  base::RunLoop().RunUntilIdle();
  ExpectSingle(first_space, second_tab, first_host);
  EXPECT_EQ(service_->state().DisplayingViewport(TabId(first_tab)), nullptr);

  // Cross-space selection to an empty permanent host proves Landing agrees
  // only with zero native panes and releases every old-space claim.
  SelectSpace(empty_space);
  ExpectLanding(empty_space, empty_host);
  EXPECT_EQ(service_->state().DisplayingViewport(TabId(first_tab)), nullptr);
  EXPECT_EQ(service_->state().DisplayingViewport(TabId(second_tab)), nullptr);

  // Returning uses per-(viewport, space) memory and restores the prior
  // Single through the same production transaction.
  SelectSpace(first_space);
  ExpectSingle(first_space, second_tab, first_host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SplitCreateRejectsPaneClaimedBySecondViewport) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(first_tab);
  ExpectSingle(space_id, first_tab, host);

  Browser* second_browser = CreateBrowser(browser()->profile());
  ASSERT_NE(second_browser, nullptr);
  BrowserView* second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto* second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  ASSERT_FALSE(second_view->viewport_id().empty());

  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  const ViewportRecord* second_record = service_->state().FindViewport(
      ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  ASSERT_TRUE(second_record->displayed);
  const DisplayedTab* second_single =
      std::get_if<DisplayedTab>(&*second_record->displayed);
  ASSERT_NE(second_single, nullptr);
  ASSERT_EQ(second_single->tab_id, TabId(second_tab));

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(view_->viewport_id(), second_tab,
                        split_result.GetCallback());
  EXPECT_EQ(split_result.Get(),
            TabSelectionOutcome::kClaimedByOtherViewport);
  const int first_index = host->tab_strip_model()->GetIndexOfWebContents(
      service_->DisplayedContents(view_->viewport_id()));
  ASSERT_NE(first_index, TabStripModel::kNoTab);
  EXPECT_FALSE(host->tab_strip_model()->GetSplitForTab(first_index).has_value());
  ExpectSingle(space_id, first_tab, host);
  EXPECT_EQ(service_->state().DisplayingViewport(TabId(second_tab))->id,
            ViewportId(second_view->viewport_id()));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ClaimedOnlyHostTabLeavesSecondViewportOnLanding) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string only_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(only_tab);

  Browser* second_browser = CreateBrowser(browser()->profile());
  ASSERT_NE(second_browser, nullptr);
  BrowserView* second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto* second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  const ViewportRecord* second_record = service_->state().FindViewport(
      ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  EXPECT_FALSE(second_record->displayed);
  EXPECT_EQ(host->tab_strip_model()->count(), 1);
  EXPECT_EQ(second_view->transplant_controller()->pane_count(), 0u);
  EXPECT_EQ(second_view->ProjectCommittedSurfaceForTesting(),
            TangentBrowserView::CommittedSurface::kLanding);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalBookmarkFavoriteMoveRehomesSingleLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge* bridge =
      TangentSavedTabBridge::GetForProfile(browser()->profile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id =
      bridge->AddRow(space_uuid, "Test space", GURL("https://example.test/"),
                     u"Example", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);

  bookmarks::BookmarkModel* model =
      BookmarkModelFactory::GetForBrowserContext(browser()->profile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode* root = nullptr;
  for (const auto& child : model->other_node()->children()) {
    std::string tagged;
    if (child->GetMetaInfo("tangent.root", &tagged) && tagged == "1") {
      root = child.get();
      break;
    }
  }
  ASSERT_NE(root, nullptr);
  bookmarks::BookmarkNode::MetaInfoMap favorite_meta;
  favorite_meta["tangent.favorites"] = "1";
  const bookmarks::BookmarkNode* favorites =
      model->AddFolder(root, 0, u"Favorites", &favorite_meta);
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode* row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  // External writer: bypass Tangent's UI and move the synced BookmarkNode.
  model->Move(row, favorites, favorites->children().size());
  base::RunLoop().RunUntilIdle();

  Browser* favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->profile());
  ASSERT_NE(favorites_host, nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_NE(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 1);
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_TRUE(committed->is_favorite);
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab* displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_TRUE(displayed->is_favorite);
  ExpectSystemInvariants();
}

}  // namespace
}  // namespace tangent
