// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Steal-prevention proof.
//
// Without the seam, activation reparents the contents NSView into the
// never-shown host window (BrowserView::OnActiveTabChanged -> SetWebContents)
// and leaves the contents VISIBLE: a resource leak
// (rendering/rAF/discard-protection) for every activated-but-undisplayed
// hidden-host tab.
//
// Now (post-seam) this file PROVES prevention: with
// ShouldBindActiveContentsToBrowserView suppressing every bind path for
// internal hosts, activation and insert leave the NSView parentless and the
// deliberate claims-aware hider drives unclaimed contents HIDDEN.

#import <AppKit/AppKit.h>

#include <optional>

#include "base/run_loop.h"
#include "base/test/scoped_feature_list.h"
#include "base/uuid.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/devtools/devtools_window_testing.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/thumbnails/thumbnail_tab_helper.h"
#include "chrome/browser/ui/ui_features.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/toolbar/toolbar_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "chrome/test/base/ui_test_utils.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

class TangentStealCharacterizationTest : public TangentBrowserTestBase {
 protected:
  // Creates a hidden kSpace host with two about:blank tabs; tab 0 is active
  // (the foreground insert bound it), tab 1 is model-inactive and its NSView
  // has never been bound anywhere.
  Browser* CreateHiddenHostWithTwoTabs() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->GetProfile());
    Browser* host = registered ? registered->browser.get() : nullptr;
    EXPECT_NE(host, nullptr);
    if (!registered) {
      return nullptr;
    }
    EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  registered->handle),
              host);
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

  static NSView* ContentsNSView(content::WebContents* contents) {
    return contents->GetNativeView().GetNativeNSView();
  }

  static NSWindow* HostNSWindow(Browser* host) {
    return host->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  }
};

IN_PROC_BROWSER_TEST_F(TangentStealCharacterizationTest,
                       HiddenHostActivationDoesNotBindOrShow) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  TabStripModel* model = host->tab_strip_model();
  content::WebContents* inactive = model->GetWebContentsAt(1);
  NSView* inactive_view = ContentsNSView(inactive);
  ASSERT_NE(inactive_view, nil);

  // Never activated, never displayed: the NSView has no window.
  EXPECT_EQ([inactive_view window], nil);

  model->ActivateTabAt(1);

  // With the seam (ShouldBindActiveContentsToBrowserView) the hidden host's
  // BrowserView never binds — the NSView stays parentless.
  EXPECT_EQ([inactive_view window], nil);

  // The deliberate claims-aware hider owns visibility for the suppressed
  // bind: no viewport claims this tab, so it is HIDDEN — immediately and
  // after the run loop settles.
  EXPECT_EQ(inactive->GetVisibility(), content::Visibility::HIDDEN);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(inactive->GetVisibility(), content::Visibility::HIDDEN);

  // The previously active tab remains unbound (it never was).
  EXPECT_EQ([ContentsNSView(model->GetWebContentsAt(0)) window], nil);

  // Hidden hosts never present Chromium's native toolbar; UpdateToolbar and
  // UpdateUIForContents short-circuit without laying out ToolbarView.
  BrowserView* host_view = BrowserView::GetBrowserViewForBrowser(host);
  ASSERT_NE(host_view, nullptr);
  if (ToolbarView* toolbar = host_view->toolbar()) {
    EXPECT_TRUE(toolbar->bounds().IsEmpty());
  }
}

class TangentNoHoverThumbnailsTest : public TangentStealCharacterizationTest {
 public:
  TangentNoHoverThumbnailsTest() {
    feature_list_.InitAndEnableFeature(features::kTabHoverCardImages);
  }

 private:
  base::test::ScopedFeatureList feature_list_;
};

IN_PROC_BROWSER_TEST_F(TangentNoHoverThumbnailsTest,
                       SkipsThumbnailTabHelperEvenWhenFeatureEnabled) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  ASSERT_NE(host, nullptr);
  TabStripModel* model = host->tab_strip_model();
  for (int i = 0; i < model->count(); ++i) {
    EXPECT_EQ(ThumbnailTabHelper::From(model->GetTabAtIndex(i)), nullptr);
  }
}

IN_PROC_BROWSER_TEST_F(TangentStealCharacterizationTest,
                       ForegroundInsertDoesNotBindOrShow) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  content::WebContents* active = host->tab_strip_model()->GetWebContentsAt(0);
  NSView* active_view = ContentsNSView(active);
  ASSERT_NE(active_view, nil);

  // POST-SEAM: the foreground insert activated tab 0, but the hidden
  // BrowserView never binds it — parentless NSView, and the insert-time
  // claims-aware hide drives it HIDDEN.
  EXPECT_EQ([active_view window], nil);
  EXPECT_EQ(active->GetVisibility(), content::Visibility::HIDDEN);
}

IN_PROC_BROWSER_TEST_F(TangentStealCharacterizationTest,
                       UndisplayedHiddenHostDevToolsIsUndocked) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  ASSERT_NE(host, nullptr);

  // Request the saved/default docked state explicitly. Internal space and
  // favorites hosts have no bound ContentsWebView, so task #21 requires an
  // independent visible DevTools Browser. The content-aware Create decision
  // enables docking only after DisplayContext proves a viewport presentation.
  DevToolsWindow* devtools =
      DevToolsWindowTesting::OpenDevToolsWindowSync(host, /*is_docked=*/true);
  ASSERT_NE(devtools, nullptr);
  EXPECT_FALSE(devtools->IsDocked());
  EXPECT_NE(DevToolsWindowTesting::Get(devtools)->browser(), nullptr);

  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

}  // namespace
}  // namespace tangent
