// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Production-path proofs for Tangent's docked DevTools checked effect. These
// drive the real workspace coordinator, DisplayContext, per-pane transplant,
// DevToolsWindow lifecycle, dock coordinator, and presenter endpoints.

#import <AppKit/AppKit.h>

#include <optional>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/devtools/devtools_window_testing.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "components/input/native_web_keyboard_event.h"
#include "ui/events/event.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_coordinator.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/views/controls/webview/webview.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

using workspace::SelectionOutcome;
using workspace::Status;
using workspace::TabSelectionOutcome;

class TangentDevToolsDockTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    view_ = ViewFor(BrowserForInterface(browser()));
    ASSERT_NE(view_, nullptr);
    if (view_->viewport_id().empty()) {
      view_->InitializeWorkspaceViewportForTesting();
    }
    // The bridge is created BY the init above (browser-test windows take the
    // AddedToWidget early-out); assert only after it ran.
    ASSERT_TRUE(view_->has_gpui_bridge());
    ASSERT_FALSE(view_->viewport_id().empty());
    ASSERT_NE(view_->devtools_dock_presenter(), nullptr);
    service_ = TangentWorkspaceService::GetInstance();
    profile_key_ = browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
    service_->EnsureCatalogInitialized(profile_key_);
  }

  static TangentBrowserView* ViewFor(Browser* browser) {
    BrowserView* browser_view =
        browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
    return browser_view
               ? views::AsViewClass<TangentBrowserView>(browser_view)
               : nullptr;
  }

  Browser* AddBoundSpace(const std::string& space_id) {
    CHECK(service_) << "SetUpOnMainThread failed before the body ran";
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(space_id, profile_key_, "DevTools space", "",
                       /*theme_colors=*/{}, /*theme_grain=*/0.0,
                       /*theme_appearance=*/0,
                       /*theme_translucency=*/0.0, added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->GetProfile());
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

  static content::WebContents* AddTab(Browser* host, bool foreground) {
    chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1, foreground);
    content::WebContents* contents =
        host->tab_strip_model()->GetWebContentsAt(
            host->tab_strip_model()->count() - 1);
    TangentTabId::GetOrCreate(contents);
    return contents;
  }

  void SelectSpace(TangentBrowserView* view, const std::string& space_id) {
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(view->viewport_id(), space_id,
                          selected.GetCallback());
    ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  }

  void SelectTab(TangentBrowserView* view, content::WebContents* contents) {
    const base::Uuid* id = TangentTabId::Get(contents);
    ASSERT_NE(id, nullptr);
    base::test::TestFuture<TabSelectionOutcome> selected;
    service_->SelectTab(
        view->viewport_id(),
        workspace::TabTarget{
            workspace::ProfileKey(
                Profile::FromBrowserContext(contents->GetBrowserContext())
                    ->GetBaseName()
                    .AsUTF8Unsafe()),
            workspace::TabId(id->AsLowercaseString())},
        selected.GetCallback());
    ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  }

  DevToolsWindow* OpenDocked(content::WebContents* inspected) {
    DevToolsWindow* window =
        DevToolsWindowTesting::OpenDevToolsWindowSync(inspected,
                                                       /*is_docked=*/true);
    EXPECT_NE(window, nullptr);
    if (!window) {
      return nullptr;
    }
    EXPECT_TRUE(window->IsDocked());
    base::RunLoop().RunUntilIdle();
    return window;
  }

  void ExpectInvariants() {
    const TangentInvariantResult core = TangentInvariants::Check();
    EXPECT_TRUE(core.ok())
        << (core.errors.empty() ? std::string() : core.errors.front());
    const TangentInvariantResult dock =
        TangentDevToolsDockInvariants::Check();
    EXPECT_TRUE(dock.ok())
        << (dock.errors.empty() ? std::string() : dock.errors.front());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  std::string profile_key_;
};

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       DockedOpenPartitionsDisplayedPaneAndVerifiesReceipt) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* inspected = AddTab(host, true);
  SelectSpace(view_, space);
  SelectTab(view_, inspected);

  DevToolsWindow* devtools = OpenDocked(inspected);
  ASSERT_NE(devtools, nullptr);
  TangentDevToolsDockPresenter* presenter =
      view_->devtools_dock_presenter();
  EXPECT_EQ(presenter->BoundFrontendContents(0),
            DevToolsWindowTesting::Get(devtools)->main_web_contents());
  EXPECT_TRUE(presenter->VerifyPane(0).verified());
  views::WebView* frontend = presenter->web_view_for_testing(0);
  ASSERT_NE(frontend, nullptr);

  // The partition is asserted as something the dock CONVERGES to, not as
  // something true on the next layout pass.
  //
  // Docking is a two-step handshake we are only one half of: attaching the
  // frontend invalidates layout, and DevTools publishes its
  // DevToolsContentsResizingStrategy — the thing that says how the pane
  // splits — only after its own first sizing. So there is a window, at least
  // one layout pass wide, where both views legitimately still hold the full
  // pane rect. The live browser is never caught in it because it keeps laying
  // out; a test that sampled once, immediately, was.
  //
  // The original form did exactly that (a single LayoutRootViewIfNecessary
  // then an EXPECT_NE) and had therefore NEVER passed — it was authored while
  // the whole browser-test tier was timing out on the WebUI toolbar wait, so
  // its first real execution was 2026-07-29, months later, and it read as a
  // product regression. It was not: docked DevTools was verified working by
  // hand, page resizing correctly. Polling asserts the same invariant the
  // original meant to — a docked open must partition the pane — without
  // asserting it about one arbitrary frame.
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return !frontend->bounds().IsEmpty() &&
           view_->transplant_controller()->pane_host_view(0)->bounds() !=
               frontend->bounds();
  })) << "docked DevTools never partitioned the pane: page host and frontend "
         "both settled on "
      << frontend->bounds().ToString();

  // Having converged, assert the relationship docked DevTools ACTUALLY has --
  // which is not two side-by-side rectangles.
  //
  // Chromium's model is that the DevTools frontend view occupies the WHOLE
  // container and `DevToolsContentsResizingStrategy` insets the inspected
  // contents within it; z-order then lifts the page above the frontend
  // (`ApplyRequiredZOrder`, verified separately by VerifyPane). So the page is
  // strictly CONTAINED by the frontend rather than disjoint from it.
  //
  // Measured on a real docked open: page 1820x955 inside frontend 1820x1255 at
  // the same origin. An earlier revision of this test asserted the two must
  // NOT intersect, which encodes a side-by-side partition this product has
  // never had; it failed on correct behaviour. Assert containment
  // and a genuine inset instead — that is what "the dock took space from the
  // page" means here, and it still fails if the frontend covers the page
  // entirely or takes no space at all.
  const gfx::Rect page_bounds =
      view_->transplant_controller()->pane_host_view(0)->bounds();
  const gfx::Rect frontend_bounds = frontend->bounds();
  EXPECT_FALSE(page_bounds.IsEmpty());
  EXPECT_FALSE(frontend_bounds.IsEmpty());
  EXPECT_TRUE(frontend_bounds.Contains(page_bounds))
      << "the inspected page must sit inside the frontend's container: page "
      << page_bounds.ToString() << " vs frontend "
      << frontend_bounds.ToString();
  EXPECT_LT(page_bounds.height() * page_bounds.width(),
            frontend_bounds.height() * frontend_bounds.width())
      << "the dock took no space from the page: page "
      << page_bounds.ToString() << " vs frontend "
      << frontend_bounds.ToString();
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       SpaceDisplacementHidesThenReattachesDock) {
  const std::string first =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* first_host = AddBoundSpace(first);
  Browser* second_host = AddBoundSpace(second);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);
  content::WebContents* inspected = AddTab(first_host, true);
  AddTab(second_host, true);
  SelectSpace(view_, first);
  SelectTab(view_, inspected);
  DevToolsWindow* devtools = OpenDocked(inspected);
  ASSERT_NE(devtools, nullptr);
  content::WebContents* frontend =
      DevToolsWindowTesting::Get(devtools)->main_web_contents();

  SelectSpace(view_, second);
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(devtools->IsDocked());
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            nullptr);
  ExpectInvariants();

  SelectSpace(view_, first);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            frontend);
  EXPECT_TRUE(view_->devtools_dock_presenter()->VerifyPane(0).verified());
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       ClaimTransferRehomesAfterOldEndpointUnbinds) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* inspected = AddTab(host, true);
  AddTab(host, false);
  SelectSpace(view_, space);
  SelectTab(view_, inspected);

  Browser* second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  TangentBrowserView* second_view = ViewFor(second_browser);
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  SelectSpace(second_view, space);

  DevToolsWindow* devtools = OpenDocked(inspected);
  ASSERT_NE(devtools, nullptr);
  content::WebContents* frontend =
      DevToolsWindowTesting::Get(devtools)->main_web_contents();
  ASSERT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            frontend);
  NSView* old_parent =
      view_->GetWidget()->GetNativeView().GetNativeNSView();
  ASSERT_EQ([frontend->GetNativeView().GetNativeNSView() superview],
            old_parent);

  SelectTab(second_view, inspected);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            nullptr);
  EXPECT_EQ(second_view->devtools_dock_presenter()->BoundFrontendContents(0),
            frontend);
  NSView* new_parent =
      second_view->GetWidget()->GetNativeView().GetNativeNSView();
  EXPECT_NE(new_parent, old_parent);
  EXPECT_EQ([frontend->GetNativeView().GetNativeNSView() superview],
            new_parent);
  EXPECT_TRUE(
      second_view->devtools_dock_presenter()->VerifyPane(0).verified());
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       ViewportCloseTearsDownDockWithoutFallbackWindow) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* primary = AddTab(host, true);
  content::WebContents* inspected = AddTab(host, false);
  SelectSpace(view_, space);
  SelectTab(view_, primary);

  Browser* closing_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(closing_browser, nullptr);
  TangentBrowserView* closing_view = ViewFor(closing_browser);
  ASSERT_NE(closing_view, nullptr);
  if (closing_view->viewport_id().empty()) {
    closing_view->InitializeWorkspaceViewportForTesting();
  }
  SelectSpace(closing_view, space);
  SelectTab(closing_view, inspected);
  DevToolsWindow* devtools = OpenDocked(inspected);
  ASSERT_NE(devtools, nullptr);
  content::WebContents* frontend =
      DevToolsWindowTesting::Get(devtools)->main_web_contents();
  ASSERT_EQ(closing_view->devtools_dock_presenter()
                ->BoundFrontendContents(0),
            frontend);

  closing_browser->GetWindow()->Close();
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(devtools->IsDocked());
  EXPECT_EQ(DevToolsWindowTesting::Get(devtools)->browser(), nullptr);
  EXPECT_EQ([frontend->GetNativeView().GetNativeNSView() window], nil);
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       BothSplitPanesHostIndependentDocks) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* first = AddTab(host, true);
  content::WebContents* second = AddTab(host, false);
  SelectSpace(view_, space);
  SelectTab(view_, first);
  view_->HandleSplitCreateForTesting(
      workspace::TabTarget{
          workspace::ProfileKey(
              second->GetBrowserContext()->GetPath().BaseName().AsUTF8Unsafe()),
          workspace::TabId(
              TangentTabId::Get(second)->AsLowercaseString())});
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(view_->transplant_controller()->is_split());

  DevToolsWindow* first_devtools = OpenDocked(first);
  DevToolsWindow* second_devtools = OpenDocked(second);
  ASSERT_NE(first_devtools, nullptr);
  ASSERT_NE(second_devtools, nullptr);
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            DevToolsWindow::GetInTabWebContents(
                view_->transplant_controller()->pane_contents(0), nullptr));
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(1),
            DevToolsWindow::GetInTabWebContents(
                view_->transplant_controller()->pane_contents(1), nullptr));
  EXPECT_TRUE(view_->devtools_dock_presenter()->VerifyPane(0).verified());
  EXPECT_TRUE(view_->devtools_dock_presenter()->VerifyPane(1).verified());
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(second_devtools);
  DevToolsWindowTesting::CloseDevToolsWindowSync(first_devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       UndockThenRedockUsesTheSameGateway) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* inspected = AddTab(host, true);
  SelectSpace(view_, space);
  SelectTab(view_, inspected);
  DevToolsWindow* devtools = OpenDocked(inspected);
  ASSERT_NE(devtools, nullptr);
  content::WebContents* frontend =
      DevToolsWindowTesting::Get(devtools)->main_web_contents();

  DevToolsWindowTesting::Get(devtools)->SetIsDocked(false);
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(devtools->IsDocked());
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            DevToolsWindowTesting::Get(devtools)->toolbox_web_contents());
  EXPECT_NE(DevToolsWindowTesting::Get(devtools)->browser(), nullptr);
  ExpectInvariants();

  DevToolsWindowTesting::Get(devtools)->SetIsDocked(true);
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(devtools->IsDocked());
  EXPECT_EQ(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            frontend);
  EXPECT_TRUE(view_->devtools_dock_presenter()->VerifyPane(0).verified());
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(devtools);
}

IN_PROC_BROWSER_TEST_F(TangentDevToolsDockTest,
                       F12AndMenuCommandReachDockedProductionPath) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  content::WebContents* inspected = AddTab(host, true);
  SelectSpace(view_, space);
  SelectTab(view_, inspected);

  DevToolsWindowCreationObserver f12_observer;
  // Drive the production unhandled-key funnel directly: real synthetic OS
  // key events (ui_controls) are interactive_ui_tests-only, and F12's whole
  // point is the HandleKeyboardEvent routing (the renderer round-trip is
  // stock Chromium behavior, not under test here).
  {
    input::NativeWebKeyboardEvent f12_event(
        ui::KeyEvent(ui::EventType::kKeyPressed, ui::VKEY_F12, ui::EF_NONE));
    EXPECT_TRUE(view_->HandleKeyboardEventForTesting(f12_event));
  }
  f12_observer.WaitForLoad();
  DevToolsWindow* f12_window = f12_observer.devtools_window();
  ASSERT_NE(f12_window, nullptr);
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(f12_window->IsDocked());
  EXPECT_NE(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            nullptr);
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(f12_window);

  DevToolsWindowCreationObserver menu_observer;
  chrome::ExecuteCommand(browser(), IDC_DEV_TOOLS);
  menu_observer.WaitForLoad();
  DevToolsWindow* menu_window = menu_observer.devtools_window();
  ASSERT_NE(menu_window, nullptr);
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(menu_window->IsDocked());
  EXPECT_NE(view_->devtools_dock_presenter()->BoundFrontendContents(0),
            nullptr);
  ExpectInvariants();
  DevToolsWindowTesting::CloseDevToolsWindowSync(menu_window);
}

}  // namespace
}  // namespace tangent
