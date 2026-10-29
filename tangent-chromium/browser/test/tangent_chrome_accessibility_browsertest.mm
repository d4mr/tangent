// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// VoiceOver and the keyboard reach the GPUI chrome through Chromium's own
// machinery, in the production TangentBrowserView:
//   - the accessibility tree an assistive client walks down from the
//     NSWindow reaches the top bar's Address text field (GPUI's node, from
//     tangent-ui's top_bar.rs), and walking up from it passes back through
//     the browser view;
//   - pane cycling (IDC_FOCUS_NEXT_PANE, which Cmd+Opt+Down and F6 run) puts
//     the keyboard on the chrome's first control; there Tab and Shift+Tab
//     stay inside the chrome and Enter presses the control;
//   - Escape in the chrome, and pane cycling on from it, hand the keyboard to
//     the page's stop.
// Keys go through the widget's input method, the path AppKit key events
// take, so Chromium's FocusManager sees each one before any view does.

#import <Cocoa/Cocoa.h>

#include <optional>
#include <string>
#include <tuple>

#include "base/memory/raw_ptr.h"
#include "base/strings/sys_string_conversions.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/test_future.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/ime/input_method.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/views/focus/focus_manager.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using workspace::SelectionOutcome;
using workspace::Status;
using workspace::TabSelectionOutcome;

// Every element at or below `element` with `role` whose label (or title) is
// `label`, in the order an assistive client walking the tree meets them.
// Elements that do not speak the NSAccessibility protocol (the placeholders
// AppKit hands out for other processes' trees) are not the chrome's and are
// skipped.
void CollectAccessible(id element,
                       NSAccessibilityRole role,
                       NSString* label,
                       NSMutableArray* found,
                       int depth = 0) {
  if (!element || depth > 64 ||
      ![element respondsToSelector:@selector(accessibilityRole)] ||
      ![element respondsToSelector:@selector(accessibilityChildren)]) {
    return;
  }
  if ([[element accessibilityRole] isEqualToString:role] &&
      ([[element accessibilityLabel] isEqualToString:label] ||
       [[element accessibilityTitle] isEqualToString:label])) {
    [found addObject:element];
  }
  for (id child in [element accessibilityChildren]) {
    CollectAccessible(child, role, label, found, depth + 1);
  }
}

id FindAccessible(id element, NSAccessibilityRole role, NSString* label) {
  NSMutableArray* found = [NSMutableArray array];
  CollectAccessible(element, role, label, found);
  return found.firstObject;
}

class TangentChromeAccessibilityTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    BrowserView* browser_view =
        BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                         : nullptr;
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view_->has_gpui_bridge())
        << "The GPUI dylib/bridge must load before chrome assertions";
    service_ = TangentWorkspaceService::GetInstance();
    profile_key_ = browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
    service_->EnsureCatalogInitialized(profile_key_);
  }

  // A space with one tab that has been at `first` and is now at `second`,
  // displayed in this window: the top bar shows it and Back is enabled.
  content::WebContents* ShowPageWithHistory(const GURL& first,
                                            const GURL& second) {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(space_id, profile_key_, "Test space", "",
                                 /*theme_colors=*/{}, /*theme_grain=*/0.0,
                                 /*theme_appearance=*/0,
                                 /*theme_translucency=*/0.0,
                                 added.GetCallback());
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

    Browser* host = registered->browser.get();
    chrome::AddTabAt(host, first, -1, /*foreground=*/true);
    content::WebContents* contents = host->tab_strip_model()->GetWebContentsAt(
        host->tab_strip_model()->count() - 1);
    EXPECT_TRUE(content::WaitForLoadStop(contents));
    EXPECT_TRUE(content::NavigateToURL(contents, second));
    const std::string tab_id =
        TangentTabId::GetOrCreate(contents).AsLowercaseString();

    base::test::TestFuture<SelectionOutcome> space_selected;
    service_->SelectSpace(view_->viewport_id(), space_id,
                          space_selected.GetCallback());
    EXPECT_EQ(space_selected.Get(), SelectionOutcome::kCommitted);
    base::test::TestFuture<TabSelectionOutcome> tab_selected;
    service_->SelectTab(
        view_->viewport_id(),
        workspace::TabTarget{workspace::ProfileKey(profile_key_),
                             workspace::TabId(tab_id)},
        tab_selected.GetCallback());
    EXPECT_EQ(tab_selected.Get(), TabSelectionOutcome::kSelected);
    return contents;
  }

  NSWindow* Window() {
    return view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }

  // The GPUI node an assistive client finds under the window, once GPUI has
  // painted the tree AccessKit's first query asked for.
  id WaitForAccessible(NSAccessibilityRole role, NSString* label) {
    id found = nil;
    std::ignore = base::test::RunUntil([&] {
      found = FindAccessible(Window(), role, label);
      return found != nil;
    });
    return found;
  }

  void PressKey(ui::KeyboardCode key_code, int flags = ui::EF_NONE) {
    ui::KeyEvent event(ui::EventType::kKeyPressed, key_code, flags,
                       base::TimeTicks::Now());
    std::ignore =
        view_->GetWidget()->GetInputMethod()->DispatchKeyEvent(&event);
  }

  views::View* FocusedView() {
    return view_->GetFocusManager()->GetFocusedView();
  }

  std::string FocusedViewName() {
    const views::View* focused = FocusedView();
    return focused ? std::string(focused->GetClassName()) : "nothing";
  }

  bool PageHasTheKeyboard() {
    const views::View* focused = FocusedView();
    return focused && views::IsViewClass<TangentPagePane>(focused);
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  std::string profile_key_;
};

IN_PROC_BROWSER_TEST_F(TangentChromeAccessibilityTest,
                       VoiceOverReachesTheTopBarAddressField) {
  ASSERT_TRUE(ShowPageWithHistory(GURL("data:text/html,one"),
                                  GURL("data:text/html,two")));

  id address = WaitForAccessible(NSAccessibilityTextFieldRole, @"Address");
  ASSERT_NE(address, nil)
      << "the window's accessibility tree never reached the top bar";

  // Walking up from GPUI's node reaches the views node it was reached from.
  id browser_view_node = view_->GetNativeViewAccessible().Get();
  bool reached_browser_view = false;
  id ancestor = address;
  for (int depth = 0; ancestor && depth < 64; ++depth) {
    if ([ancestor isEqual:browser_view_node]) {
      reached_browser_view = true;
      break;
    }
    ancestor = [ancestor accessibilityParent];
  }
  EXPECT_TRUE(reached_browser_view);
}

IN_PROC_BROWSER_TEST_F(TangentChromeAccessibilityTest,
                       PaneCyclingEntersTheChromeAndEscapeLeavesIt) {
  const GURL first("data:text/html,one");
  content::WebContents* contents =
      ShowPageWithHistory(first, GURL("data:text/html,two"));
  ASSERT_TRUE(contents);
  ASSERT_TRUE(contents->GetController().CanGoBack());
  // Full Keyboard Access, which a keyboard or VoiceOver user is likely to
  // have on: views then focuses only accessibility-focusable views. Set here
  // rather than read from this Mac's System Settings.
  view_->GetFocusManager()->SetKeyboardAccessible(true);
  // GPUI knows the page can go back once its Back button is enabled. The
  // enabled button is a node of its own (it becomes a chrome control), so
  // each poll reads the tree afresh.
  bool back_enabled = false;
  {
    base::test::ScopedRunLoopTimeout timeout(FROM_HERE, base::Seconds(15));
    back_enabled = base::test::RunUntil([&] {
      id back = FindAccessible(Window(), NSAccessibilityButtonRole, @"Back");
      return back && [back isAccessibilityEnabled];
    });
  }
  if (!back_enabled) {
    NSMutableArray* backs = [NSMutableArray array];
    CollectAccessible(Window(), NSAccessibilityButtonRole, @"Back", backs);
    std::string states;
    for (id back in backs) {
      states += [back isAccessibilityEnabled] ? "enabled " : "disabled ";
    }
    id address =
        FindAccessible(Window(), NSAccessibilityTextFieldRole, @"Address");
    FAIL() << "Back never enabled. Back buttons: [" << states << "]; "
           << "Address value: "
           << base::SysNSStringToUTF8([[address accessibilityValue] description]
                                          ?: @"<none>")
           << "; committed surface: "
           << static_cast<int>(view_->ProjectCommittedSurfaceForTesting())
           << "; displayed contents is the test's: "
           << (view_->EffectiveActiveWebContents() == contents);
  }

  ASSERT_TRUE(chrome::ExecuteCommand(browser(), IDC_FOCUS_NEXT_PANE));
  ASSERT_EQ(FocusedView(), view_->chrome_pane());

  // Tab moves to the next control and Shift+Tab back to Back, inside the
  // chrome: views focus never leaves the chrome's stop.
  PressKey(ui::VKEY_TAB);
  PressKey(ui::VKEY_TAB, ui::EF_SHIFT_DOWN);
  ASSERT_EQ(FocusedView(), view_->chrome_pane());

  // Enter presses Back.
  PressKey(ui::VKEY_RETURN);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return contents->GetLastCommittedURL() == first; }));
  // Going back leaves the keyboard where it was.
  EXPECT_EQ(FocusedView(), view_->chrome_pane())
      << "going back moved views focus to " << FocusedViewName();

  // Escape hands the keyboard to the page; Escape never reaches Stop.
  PressKey(ui::VKEY_ESCAPE);
  bool page_has_keyboard = false;
  {
    base::test::ScopedRunLoopTimeout timeout(FROM_HERE, base::Seconds(10));
    page_has_keyboard =
        base::test::RunUntil([&] { return PageHasTheKeyboard(); });
  }
  if (!page_has_keyboard) {
    id chrome_node = view_->chrome_pane()->GetNativeViewAccessible().Get();
    id gpui_focus = [chrome_node accessibilityFocusedUIElement];
    FAIL() << "Escape left views focus on " << FocusedViewName()
           << "; GPUI focus: "
           << base::SysNSStringToUTF8([NSString
                  stringWithFormat:@"%@ %@", [gpui_focus accessibilityRole],
                                   [gpui_focus accessibilityLabel]]);
  }

  // F6 enters the chrome again, and pane cycling on from it reaches the page.
  PressKey(ui::VKEY_F6);
  ASSERT_EQ(FocusedView(), view_->chrome_pane());
  ASSERT_TRUE(chrome::ExecuteCommand(browser(), IDC_FOCUS_NEXT_PANE));
  EXPECT_TRUE(PageHasTheKeyboard());
}

}  // namespace
}  // namespace tangent
