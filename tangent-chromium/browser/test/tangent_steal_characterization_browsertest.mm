// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Phase 1.0 characterization harness (docs/authority-restoration-plan.md).
//
// Characterizes the hidden-host NSView "steal": activating a model-inactive
// tab in a hidden internal host makes the host's (never shown) BrowserView
// bind the contents into its own ContentsWebView, re-parenting the
// WebContentsViewCocoa NSView into the hidden host window
// (BrowserView::OnActiveTabChanged -> SetWebContents, the bind at
// browser_view.cc:1999). Today that bind is also the only mechanism that
// drives a never-displayed contents HIDDEN.
//
// Phase 1 (the ShouldBindActiveContentsToBrowserView seam) flips this file:
// after the seam, activation must NOT reparent the NSView (window stays nil)
// and the deliberate claims-aware hider must still drive the contents HIDDEN.
// The steal expectations below are the pre-seam baseline; each is tagged
// PRE-SEAM so the flip is a mechanical edit, not a rewrite.

#import <AppKit/AppKit.h>

#include "base/run_loop.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "chrome/test/base/ui_test_utils.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

class TangentStealCharacterizationTest : public InProcessBrowserTest {
 protected:
  // Creates a hidden kSpace host with two about:blank tabs; tab 0 is active
  // (the foreground insert bound it), tab 1 is model-inactive and its NSView
  // has never been bound anywhere.
  Browser* CreateHiddenHostWithTwoTabs() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser* host = TangentPresenterManager::GetInstance()
                        ->GetOrCreateSpaceBrowser(space_id,
                                                  browser()->profile());
    EXPECT_NE(host, nullptr);
    EXPECT_EQ(GetInternalBrowserRole(host->session_id().id()),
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
    return host->window()->GetNativeWindow().GetNativeNSWindow();
  }
};

IN_PROC_BROWSER_TEST_F(TangentStealCharacterizationTest,
                       HiddenHostActivationBindsIntoHostWindow) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  TabStripModel* model = host->tab_strip_model();
  content::WebContents* inactive = model->GetWebContentsAt(1);
  NSView* inactive_view = ContentsNSView(inactive);
  ASSERT_NE(inactive_view, nil);

  // Never activated, never displayed: the NSView has no window.
  EXPECT_EQ([inactive_view window], nil);

  model->ActivateTabAt(1);

  // PRE-SEAM: the hidden host's BrowserView binds the newly active contents,
  // re-parenting its NSView into the never-shown host window. Phase 1 flips
  // this expectation to `nil` (no bind, no reparent).
  EXPECT_EQ([inactive_view window], HostNSWindow(host));

  // CHARACTERIZATION FINDING: the long-held
  // assumption that the steal's -viewDidMoveToWindow "re-hides" the contents
  // is FALSE — synchronously after the bind the contents reports VISIBLE.
  const content::Visibility immediate = inactive->GetVisibility();
  base::RunLoop().RunUntilIdle();
  const content::Visibility settled = inactive->GetVisibility();
  ::testing::Test::RecordProperty(
      "immediate_visibility", static_cast<int>(immediate));
  ::testing::Test::RecordProperty(
      "settled_visibility", static_cast<int>(settled));
  // Immediate state: VISIBLE — the bind SHOWS the contents in the invisible
  // window; nothing synchronous hides it.
  EXPECT_EQ(immediate, content::Visibility::VISIBLE);
  // Settled state is the load-bearing fact for Phase 1.2 (the deliberate
  // hider): if this is VISIBLE, undisplayed stolen tabs render/tick/hold
  // discard-protection in production TODAY, and 1.2 fixes a live bug rather
  // than preserving accidental behavior. Phase 1 flips the whole block to a
  // single EXPECT(HIDDEN) via the claims-aware hider.
  EXPECT_EQ(settled, content::Visibility::VISIBLE)
      << "settled visibility changed — re-characterize before Phase 1.2";

  // The previously active tab was unbound by the same activation change.
  EXPECT_EQ([ContentsNSView(model->GetWebContentsAt(0)) window], nil);
}

IN_PROC_BROWSER_TEST_F(TangentStealCharacterizationTest,
                       ForegroundInsertBindsFirstTabIntoHostWindow) {
  Browser* host = CreateHiddenHostWithTwoTabs();
  content::WebContents* active = host->tab_strip_model()->GetWebContentsAt(0);
  NSView* active_view = ContentsNSView(active);
  ASSERT_NE(active_view, nil);

  // PRE-SEAM: the foreground insert activated tab 0 and the hidden
  // BrowserView bound it at creation. Phase 1 flips this to `nil` and
  // asserts HIDDEN instead (insert-time claims-aware hide).
  EXPECT_EQ([active_view window], HostNSWindow(host));
}

}  // namespace
}  // namespace tangent
