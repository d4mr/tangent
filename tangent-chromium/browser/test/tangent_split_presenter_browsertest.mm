// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The two-pane split presenter, end to end.
//
// Against a REAL hidden kSpace host and the production TangentBrowserView's
// TransplantController: a host-model split (AddToNewSplit) presented through
// ReplaceAttachedSplit parents BOTH panes' NSViews in the viewport window
// and asserts both VISIBLE — stable across RunUntilIdle (the hidden host's
// own split path stays neutered: ShouldBindActiveContentsToBrowserView
// guards every split-state function, so its MultiContentsView never enters
// split state and never re-claims a pane). Dissolve (RemoveSplit +
// single-pane replace) returns to Single with the other pane parentless +
// HIDDEN — the stock background-tab steady state.

#import <AppKit/AppKit.h>

#include <array>
#include <optional>

#include "base/run_loop.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "chrome/test/base/ui_test_utils.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

class TangentSplitPresenterTest : public TangentBrowserTestBase {
 protected:
  // Creates a hidden kSpace host with two about:blank tabs; tab 0 is active.
  // Mirrors tangent_steal_characterization_browsertest.mm.
  Browser* CreateHiddenHostWithTwoTabs() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->GetProfile());
    Browser* host = registered ? registered->browser.get() : nullptr;
    EXPECT_NE(host, nullptr);
    EXPECT_EQ(GetInternalBrowserRole(host->GetSessionID().id()),
              InternalBrowserRole::kSpace);
    chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1,
                     /*foreground=*/true);
    chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1,
                     /*foreground=*/false);
    EXPECT_EQ(host->tab_strip_model()->count(), 2);
    EXPECT_EQ(host->tab_strip_model()->active_index(), 0);
    return host;
  }

  // The production TangentBrowserView of the visible test browser. Its OWN
  // transplant controller is deliberately absent here: AddedToWidget's
  // test-only early-out (the CHECK_IS_TEST gate protecting the mutually
  // exclusive Browser registration worlds) returns before the controller is
  // created. The tests therefore construct a TransplantController directly
  // on this production view — the identical machinery the workspace
  // presentation backend drives in production.
  TangentBrowserView* ViewportView() {
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser());
    return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
  }

  NSWindow* ViewportNSWindow() {
    return browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  }

  static NSView* ContentsNSView(content::WebContents* contents) {
    return contents->GetNativeView().GetNativeNSView();
  }

  // Stand-in for TangentBrowserViewLayout's island placement, which is
  // absent here (the AddedToWidget test-only early-out returns before
  // InstallCustomLayoutManager). A NativeViewHost with EMPTY bounds hides
  // its native view on the next layout pass (NativeViewHost::Layout ->
  // HideWidget -> the contents reports HIDDEN), so the panes need real
  // bounds exactly like production always gives them. Call after every
  // attach/replace before pumping the run loop.
  static void LayoutPanes(TransplantController* transplant) {
    if (views::View* pane0 = transplant->pane_host_view(0)) {
      pane0->SetBoundsRect(gfx::Rect(0, 0, 400, 300));
    }
    if (views::View* pane1 = transplant->pane_host_view(1)) {
      pane1->SetBoundsRect(gfx::Rect(400, 0, 400, 300));
    }
  }
};

IN_PROC_BROWSER_TEST_F(TangentSplitPresenterTest,
                       SplitAttachesBothPanesAndDissolvesToSingle) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  TabStripModel* model = host->tab_strip_model();

  // The split FACT lives in the host TabStripModel.
  model->AddToNewSplit({1},
                       split_tabs::SplitTabVisualData(
                           split_tabs::SplitTabLayout::kSideBySide, 0.5),
                       split_tabs::SplitTabCreatedSource::kTabContextMenu);
  const std::optional<split_tabs::SplitTabId> split_id =
      model->GetSplitForTab(model->active_index());
  ASSERT_TRUE(split_id.has_value());
  split_tabs::SplitTabData* split_data = model->GetSplitData(*split_id);
  ASSERT_NE(split_data, nullptr);
  const std::vector<tabs::TabInterface*> split_members =
      split_data->ListTabs();
  ASSERT_EQ(split_members.size(), 2u);
  content::WebContents* first = split_members[0]->GetContents();
  content::WebContents* second = split_members[1]->GetContents();
  ASSERT_NE(first, nullptr);
  ASSERT_NE(second, nullptr);
  ASSERT_NE(first, second);

  TangentBrowserView* viewport = ViewportView();
  ASSERT_NE(viewport, nullptr);
  TransplantController transplant_owner(viewport);
  TransplantController* transplant = &transplant_owner;

  // Two-pane attach (checked effect: both panes or nothing).
  ASSERT_TRUE(transplant->ReplaceAttachedSplit(
      {TransplantPane{first, host}, TransplantPane{second, host}},
      /*active_pane=*/0, split_data->visual_data()->split_ratio()));
  LayoutPanes(transplant);

  NSWindow* island = ViewportNSWindow();
  ASSERT_NE(island, nil);
  EXPECT_TRUE(transplant->is_split());
  EXPECT_EQ(transplant->transplanted_contents(), first);
  EXPECT_EQ([ContentsNSView(first) window], island);
  EXPECT_EQ([ContentsNSView(second) window], island);
  EXPECT_EQ(first->GetVisibility(), content::Visibility::VISIBLE);
  EXPECT_EQ(second->GetVisibility(), content::Visibility::VISIBLE);

  // Stability: the hidden host's neutered split path never re-claims a pane.
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ([ContentsNSView(first) window], island);
  EXPECT_EQ([ContentsNSView(second) window], island);
  EXPECT_EQ(first->GetVisibility(), content::Visibility::VISIBLE);
  EXPECT_EQ(second->GetVisibility(), content::Visibility::VISIBLE);

  // Active-pane flip: same split, no re-parent, active pane moves.
  ASSERT_TRUE(transplant->ReplaceAttachedSplit(
      {TransplantPane{first, host}, TransplantPane{second, host}},
      /*active_pane=*/1, split_data->visual_data()->split_ratio()));
  LayoutPanes(transplant);
  EXPECT_EQ(transplant->transplanted_contents(), second);
  EXPECT_EQ([ContentsNSView(first) window], island);
  EXPECT_EQ([ContentsNSView(second) window], island);

  // Dissolve: the host fact is removed (both tabs survive), then the
  // presenter replaces down to Single{first}. The other pane returns to the
  // stock background-tab steady state: parentless NSView + HIDDEN.
  model->RemoveSplit(*split_id);
  EXPECT_FALSE(model->GetSplitForTab(0).has_value());
  ASSERT_TRUE(transplant->ReplaceAttached(first, host));
  LayoutPanes(transplant);
  EXPECT_FALSE(transplant->is_split());
  EXPECT_EQ(transplant->transplanted_contents(), first);
  EXPECT_EQ([ContentsNSView(first) window], island);
  EXPECT_EQ(first->GetVisibility(), content::Visibility::VISIBLE);
  EXPECT_EQ([ContentsNSView(second) window], nil);
  EXPECT_EQ(second->GetVisibility(), content::Visibility::HIDDEN);

  base::RunLoop().RunUntilIdle();
  EXPECT_EQ([ContentsNSView(second) window], nil);
  EXPECT_EQ(second->GetVisibility(), content::Visibility::HIDDEN);

  // Full detach: both panes' teardown path (the internal home never
  // re-binds; everything ends parentless + HIDDEN).
  transplant->Detach();
  EXPECT_FALSE(transplant->has_transplant());
  EXPECT_EQ([ContentsNSView(first) window], nil);
  EXPECT_EQ(first->GetVisibility(), content::Visibility::HIDDEN);
}

IN_PROC_BROWSER_TEST_F(TangentSplitPresenterTest,
                       FailedSplitRequestLeavesPreviousPresentationWhole) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  TabStripModel* model = host->tab_strip_model();
  content::WebContents* single = model->GetWebContentsAt(0);
  content::WebContents* other = model->GetWebContentsAt(1);

  TangentBrowserView* viewport = ViewportView();
  ASSERT_NE(viewport, nullptr);
  TransplantController transplant_owner(viewport);
  TransplantController* transplant = &transplant_owner;

  ASSERT_TRUE(transplant->ReplaceAttached(single, host));
  LayoutPanes(transplant);
  NSWindow* island = ViewportNSWindow();
  ASSERT_EQ([ContentsNSView(single) window], island);

  // Invalid split requests (duplicate pane, null pane, bad active index)
  // fail WITHOUT touching the attached presentation — both-or-nothing.
  EXPECT_FALSE(transplant->ReplaceAttachedSplit(
      {TransplantPane{single, host}, TransplantPane{single, host}},
      /*active_pane=*/0, 0.5));
  EXPECT_FALSE(transplant->ReplaceAttachedSplit(
      {TransplantPane{single, host}, TransplantPane{nullptr, host}},
      /*active_pane=*/0, 0.5));
  EXPECT_FALSE(transplant->ReplaceAttachedSplit(
      {TransplantPane{single, host}, TransplantPane{other, host}},
      /*active_pane=*/2, 0.5));

  EXPECT_FALSE(transplant->is_split());
  EXPECT_EQ(transplant->transplanted_contents(), single);
  EXPECT_EQ([ContentsNSView(single) window], island);
  EXPECT_EQ(single->GetVisibility(), content::Visibility::VISIBLE);
  EXPECT_EQ([ContentsNSView(other) window], nil);

  transplant->Detach();
}

}  // namespace
}  // namespace tangent
