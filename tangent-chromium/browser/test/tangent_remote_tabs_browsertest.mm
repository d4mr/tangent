// Copyright 2026 The Tangent Authors
#include "tangent/browser/test/workspace_presentation_test.h"

#include "chrome/browser/sessions/tab_restore_service_factory.h"
#include "components/sessions/core/tab_restore_service.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "ui/base/hit_test.h"
#include "ui/views/focus/focus_manager.h"

namespace tangent::presentation_test {
namespace {
using control_test::ChromeControl;
using control_test::Find;
using control_test::Frames;
NSString* const kHeader = @"On MacBook · 2 tabs";
NSString* const kLink = @"Open Field notes here";

class TangentRemoteTabsTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space_);
    ASSERT_TRUE(host_);
    strip_ = host_->tab_strip_model();
    if (getenv("TANGENT_REMOTE_LIGHT")) {
      base::test::TestFuture<Status> changed;
      service_->SetSpaceTheme(space_, {"#b2bef5"}, 0, 1, 0,
                              changed.GetCallback());
      ASSERT_EQ(changed.Get(), Status::kOk);
    }
    auto first =
        AddTab(host_, true, GURL("data:text/html,<title>Local</title>"));
    auto second =
        AddTab(host_, false, GURL("data:text/html,<title>Other</title>"));
    SelectSpace(space_);
    SelectTab(first);
    other_ = AddViewport();
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(other_->viewport_id(), space_,
                          selected.GetCallback());
    ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
    base::test::TestFuture<TabSelectionOutcome> shown;
    service_->SelectTab(other_->viewport_id(), TabTarget(second),
                        shown.GetCallback());
    ASSERT_EQ(shown.Get(), TabSelectionOutcome::kSelected);
    peer_tab_ = other_->EffectiveActiveWebContents();
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    peer_ = other_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    level_ = window_.level;
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    Frames(400);
  }

  void TearDownOnMainThread() override {
    gpui_bridge_internal::g_api.set_remote_tabs(nullptr, 0);
    if (view_->GetFocusManager()->GetFocusedView() == view_->chrome_pane())
      EXPECT_TRUE(chrome::ExecuteCommand(browser(), IDC_FOCUS_NEXT_PANE));
    window_.level = level_;
    peer_tab_ = nullptr;
    strip_ = nullptr;
    host_ = nullptr;
    other_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  void Reports(bool reverse = false, bool remove = false) {
    NSDictionary* notes =
        @{@"title" : @"Field notes", @"url" : @"https://notes.test/"};
    NSDictionary* map = @{@"title" : @"Map", @"url" : @"https://map.test/"};
    NSDictionary* book = @{
      @"device" : @"book",
      @"name" : @"MacBook",
      @"profile" : base::SysUTF8ToNSString(profile_key_),
      @"space" : base::SysUTF8ToNSString(space_),
      @"pages" : reverse ? @[ map, notes ] : @[ notes, map ]
    };
    NSDictionary* studio = @{
      @"device" : @"studio",
      @"name" : @"Studio",
      @"profile" : base::SysUTF8ToNSString(profile_key_),
      @"space" : base::SysUTF8ToNSString(space_),
      @"pages" : @[ map ]
    };
    NSData* bytes = [NSJSONSerialization
        dataWithJSONObject:remove ? @[ studio ] : @[ book, studio ]
                   options:0
                     error:nil];
    gpui_bridge_internal::g_api.set_remote_tabs(
        static_cast<const uint8_t*>(bytes.bytes), bytes.length);
    Frames(450);
  }

  ChromeControl Controls() {
    return ChromeControl(
        view_,
        NSProcessInfo.processInfo.environment[@"TANGENT_REMOTE_CAPTURE"]);
  }

  void CheckHit(NSString* label) {
    id item = Find(window_, label);
    ASSERT_TRUE(item);
    NSRect rect = [window_ convertRectFromScreen:[item accessibilityFrame]];
    for (CGFloat x : {NSMinX(rect) + 3, NSMidX(rect), NSMaxX(rect) - 3}) {
      EXPECT_NE(HTCAPTION,
                view_->NonClientHitTest(gfx::Point(
                    x, NSHeight(window_.contentView.bounds) - NSMidY(rect))));
    }
  }

  void Keyboard(ui::KeyboardCode key) {
    Reports();
    auto controls = Controls();
    ASSERT_TRUE(controls.TabTo(kHeader, @"header"));
    controls.Key(key);
    Frames();
    ASSERT_TRUE(controls.TabTo(kLink, @"row"));
    controls.Key(ui::VKEY_ESCAPE);
    Frames();
    EXPECT_FALSE(Find(window_, kLink));
    ASSERT_TRUE(controls.TabTo(kHeader, @"collapsed"));
    controls.Key(key);
    Frames();
    ASSERT_TRUE(controls.TabTo(kLink, @"reopened"));
    controls.Key(key);
    Frames();
    ExpectCopy();
  }

  void ExpectCopy() {
    ASSERT_EQ(strip_->count(), 3);
    auto* copy = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(copy);
    EXPECT_EQ(copy->GetVisibleURL(), GURL("https://notes.test/"));
    ASSERT_TRUE(window_.isKeyWindow);
    ASSERT_TRUE(Record());
    EXPECT_TRUE(Record()->focused);
    const auto* id = TangentTabId::Get(copy);
    ASSERT_TRUE(id);
    ExpectSingle(space_, id->AsLowercaseString(), host_);
    EXPECT_EQ(copy, strip_->GetActiveWebContents());
    EXPECT_EQ(other_->EffectiveActiveWebContents(), peer_tab_);
    EXPECT_TRUE(Find(window_, kLink));
    EXPECT_TRUE(Find(peer_, kLink));
    ASSERT_TRUE(service_->CloseTab(TabTarget(id->AsLowercaseString())));
    Frames();
    EXPECT_EQ(strip_->count(), 2);
    EXPECT_TRUE(Find(window_, kLink));
    EXPECT_TRUE(Find(peer_, kLink));
  }

  std::string space_;
  raw_ptr<Browser> host_ = nullptr;
  raw_ptr<content::WebContents> peer_tab_ = nullptr;
  raw_ptr<TabStripModel> strip_ = nullptr;
  raw_ptr<TangentBrowserView> other_ = nullptr;
  NSWindow* window_ = nil;
  NSWindow* peer_ = nil;
  NSWindowLevel level_ = NSNormalWindowLevel;
};

IN_PROC_BROWSER_TEST_F(TangentRemoteTabsTest, Pointer) {
  // Frontmost and focused are different facts in ScopedFakeNSWindowFocus.
  // Reproduce the old setup with the peer key. Only the focused viewport
  // drives host activation, even though both have a displayed tab.
  [window_ makeKeyWindow];
  Frames();
  [peer_ makeKeyWindow];
  [window_ orderFront:nil];
  Frames();
  ASSERT_TRUE(peer_.isKeyWindow);
  ASSERT_TRUE(Record());
  ASSERT_FALSE(Record()->focused);
  const auto* focused =
      service_->state().FindViewport(ViewportId(other_->viewport_id()));
  ASSERT_TRUE(focused && focused->focused);
  ASSERT_EQ(peer_tab_, strip_->GetActiveWebContents());
  ASSERT_NE(view_->EffectiveActiveWebContents(),
            strip_->GetActiveWebContents());

  [window_ makeKeyWindow];
  Frames();
  ASSERT_TRUE(window_.isKeyWindow);
  ASSERT_TRUE(Record()->focused);
  ASSERT_EQ(view_->EffectiveActiveWebContents(),
            strip_->GetActiveWebContents());
  auto controls = Controls();
  Reports();
  ASSERT_TRUE(Find(peer_, kHeader));
  EXPECT_FALSE(Find(window_, kLink));
  CheckHit(kHeader);
  controls.Click(
      {.label = kHeader, .shot = @"header", .cursor = NSCursor.arrowCursor});
  ASSERT_TRUE(Find(peer_, kLink));
  CheckHit(kLink);
  controls.Move(NSMakePoint(NSMidX(window_.frame), NSMidY(window_.frame)));
  controls.Click(
      {.label = kLink, .shot = @"row", .cursor = NSCursor.arrowCursor});
  ExpectCopy();
}

IN_PROC_BROWSER_TEST_F(TangentRemoteTabsTest, Return) {
  Keyboard(ui::VKEY_RETURN);
}

IN_PROC_BROWSER_TEST_F(TangentRemoteTabsTest, Space) {
  Keyboard(ui::VKEY_SPACE);
}

IN_PROC_BROWSER_TEST_F(TangentRemoteTabsTest, ReportsLeaveLocalStateAlone) {
  auto* journal =
      TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(journal);
  const auto closed = journal->entries().size();
  auto* left = strip_->GetWebContentsAt(0);
  auto* right = strip_->GetWebContentsAt(1);
  const auto selection = strip_->selection_model().GetListSelectionModel();
  auto unchanged = [&] {
    ASSERT_EQ(strip_->count(), 2);
    EXPECT_EQ(strip_->GetWebContentsAt(0), left);
    EXPECT_EQ(strip_->GetWebContentsAt(1), right);
    EXPECT_EQ(strip_->selection_model().GetListSelectionModel(), selection);
    EXPECT_EQ(view_->EffectiveActiveWebContents(), left);
    EXPECT_EQ(other_->EffectiveActiveWebContents(), right);
    EXPECT_EQ(journal->entries().size(), closed);
  };
  Reports();
  unchanged();
  Controls().Click({.label = kHeader,
                    .shot = @"disclosure",
                    .cursor = NSCursor.arrowCursor});
  ASSERT_TRUE(Find(window_, kLink));
  NSRect before = [Find(window_, kLink) accessibilityFrame];
  Reports(true);
  unchanged();
  EXPECT_LT(NSMidY([Find(window_, kLink) accessibilityFrame]), NSMidY(before));
  Reports(false, true);
  unchanged();
  EXPECT_FALSE(Find(window_, kHeader));
  EXPECT_TRUE(Find(window_, @"On Studio · 1 tab"));
  gpui_bridge_internal::g_api.set_remote_tabs(nullptr, 0);
  Frames();
  unchanged();
  EXPECT_FALSE(Find(peer_, @"On Studio · 1 tab"));
}
}  // namespace
}  // namespace tangent::presentation_test
