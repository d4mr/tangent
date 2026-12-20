// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "tangent/browser/test/chrome_control_test.h"

#include "base/task/single_thread_task_runner.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/update/tangent_updater_mac.h"
#include "ui/base/ime/input_method.h"
#include "ui/views/focus/focus_manager.h"

namespace tangent::updater {
id SetUpdaterForTesting(Class updater_class,
                        NSString* running,
                        NSUserDefaults* defaults);
}

@interface CardSparkle : NSObject
@property(nonatomic, copy) NSDictionary* httpHeaders;
@property(nonatomic) BOOL automaticallyChecksForUpdates;
@property(nonatomic) BOOL automaticallyDownloadsUpdates;
@property(nonatomic) BOOL canCheckForUpdates;
@end

@implementation CardSparkle
@synthesize httpHeaders = _httpHeaders;
@synthesize automaticallyChecksForUpdates = _automaticallyChecksForUpdates;
@synthesize automaticallyDownloadsUpdates = _automaticallyDownloadsUpdates;
@synthesize canCheckForUpdates = _canCheckForUpdates;
- (instancetype)initWithHostBundle:(NSBundle*)host
                 applicationBundle:(NSBundle*)application
                        userDriver:(id)driver
                          delegate:(id)delegate {
  if ((self = [super init])) {
    _canCheckForUpdates = YES;
    _automaticallyChecksForUpdates = YES;
  }
  return self;
}
- (BOOL)startUpdater:(NSError**)error {
  return YES;
}
@end

namespace tangent::presentation_test {
namespace {
NSString* const kDismiss = @"Dismiss update notice";
NSString* const kNotes = @"Tangent updated. Release notes";
NSString* const kStaged = @"TangentStagedUpdateNotice";
const char kUrl[] = "https://tangent.place/release-notes/";

using control_test::ChromeControl;
using control_test::Feedback;
using control_test::Find;
using control_test::Frames;

class TangentUpdateCardTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space);
    ASSERT_TRUE(host_);
    auto tab =
        AddTab(host_, true, GURL("data:text/html,<title>Welcome</title>"));
    SelectSpace(space);
    SelectTab(tab);
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    // Like the owned-surfaces test, permit the first click while our
    // offscreen application is inactive. Never move the hardware cursor.
    level_ = window_.level;
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    auto dir = browser()->GetProfile()->GetPath().DirName().BaseName();
    suite_ = [@"tangent_browser_tests.update."
        stringByAppendingString:base::SysUTF8ToNSString(dir.AsUTF8Unsafe())];
    defaults_ = [[NSUserDefaults alloc] initWithSuiteName:suite_];
    ASSERT_TRUE(defaults_);
  }

  void TearDownOnMainThread() override {
    // Leave the chrome pane before FakeNSWindowFocusDonor orders out
    // the test window. It does not deliver AppKit's normal blur sequence.
    if (view_->GetFocusManager()->GetFocusedView() == view_->chrome_pane()) {
      EXPECT_TRUE(chrome::ExecuteCommand(browser(), IDC_FOCUS_NEXT_PANE));
    }
    updater::SetUpdaterForTesting(Nil, nil, nil);
    if (!persist_ || HasFailure()) {
      [defaults_ removePersistentDomainForName:suite_];
    }
    [defaults_ synchronize];
    window_.level = level_;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  void Start(bool relaunch = false) {
    if (!relaunch) {
      [defaults_ removePersistentDomainForName:suite_];
      [defaults_ setObject:@"first launch" forKey:@"marker"];
      [defaults_ setObject:@{@"build" : @"123", @"version" : @"1.2"}
                    forKey:kStaged];
    } else {
      ASSERT_TRUE([[defaults_ stringForKey:@"marker"] isEqual:@"first launch"]);
    }
    ASSERT_TRUE(
        updater::SetUpdaterForTesting(CardSparkle.class, @"123", defaults_));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return Find(window_, relaunch ? @"Address" : kDismiss) != nil;
    }));
    Frames(400);
  }

  void ExpectNotes() {
    EXPECT_EQ(host_->tab_strip_model()->count(), 2);
    ASSERT_TRUE(view_->EffectiveActiveWebContents());
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetVisibleURL(), GURL(kUrl));
    EXPECT_TRUE(Find(window_, kDismiss));
    EXPECT_TRUE([defaults_ dictionaryForKey:kStaged]);
  }

  ChromeControl Controls() {
    return ChromeControl(
        view_,
        NSProcessInfo.processInfo.environment[@"TANGENT_UPDATE_CAPTURE"]);
  }

  void Keyboard(ui::KeyboardCode activation) {
    ASSERT_NO_FATAL_FAILURE(Start());
    ASSERT_TRUE(Controls().TabTo(kNotes, @"link"));
    Controls().Key(activation);
    Frames();
    ExpectNotes();
    ASSERT_TRUE(Controls().TabTo(kDismiss, @"close"));
    Controls().Key(activation);
    Frames();
    EXPECT_FALSE(Find(window_, kDismiss));
    EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  }

  NSWindow* window_ = nil;
  NSWindowLevel level_ = NSNormalWindowLevel;
  NSString* suite_ = nil;
  NSUserDefaults* defaults_ = nil;
  bool persist_ = false;
  raw_ptr<Browser> host_ = nullptr;
};

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, PRE_Installed) {
  ASSERT_NO_FATAL_FAILURE(Start());
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  Frames();
  auto controls = Controls();
  NSRect heading = [Find(window_, kNotes) accessibilityFrame];
  NSRect link = NSMakeRect(NSMinX(heading) + 40, NSMinY(heading) + 7, 91, 20);
  controls.Click({kNotes, @"link", Feedback::kUnderline, link,
                  NSInsetRect(heading, -3, -3)});
  ExpectNotes();
  EXPECT_TRUE(Find(second, kDismiss));
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 20)]);
  controls.Click({kDismiss, @"close", Feedback::kCircle});
  EXPECT_TRUE(controls.Save(@"closed"));
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE(Find(second, kDismiss));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  persist_ = true;
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Installed) {
  ASSERT_NO_FATAL_FAILURE(Start(true));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  EXPECT_FALSE(Find(window_, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Return) {
  Keyboard(ui::VKEY_RETURN);
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Space) {
  Keyboard(ui::VKEY_SPACE);
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Escape) {
  ASSERT_NO_FATAL_FAILURE(Start());
  ASSERT_TRUE(Controls().TabTo(kNotes, @"link"));
  Controls().Key(ui::VKEY_ESCAPE);
  Frames();
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
}
}  // namespace
}  // namespace tangent::presentation_test
