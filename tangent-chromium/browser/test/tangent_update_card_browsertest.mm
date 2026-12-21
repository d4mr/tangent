// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "tangent/browser/test/chrome_control_test.h"

#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/update/tangent_updater_mac.h"
#include "ui/base/hit_test.h"
#include "ui/views/focus/focus_manager.h"

namespace tangent::updater {
id SetUpdaterForTesting(Class updater_class,
                        NSString* running,
                        NSUserDefaults* defaults);
}

@protocol CardDriver <NSObject>
- (void)showUpdateFoundWithAppcastItem:(id)item
                                 state:(id)state
                                 reply:(void (^)(NSInteger))reply;
- (void)showDownloadDidReceiveExpectedContentLength:(uint64_t)length;
- (void)showDownloadDidReceiveDataOfLength:(uint64_t)length;
- (void)showDownloadDidStartExtractingUpdate;
- (void)showInstallingUpdateWithApplicationTerminated:(BOOL)terminated
                          retryTerminatingApplication:(void (^)(void))retry;
- (void)showUpdaterError:(NSError*)error acknowledgement:(void (^)(void))ack;
@end

@interface CardSparkle : NSObject
@property(nonatomic) NSInteger stage;
@property(nonatomic) NSInteger checks;
@property(nonatomic) NSInteger installs;
@property(nonatomic) NSInteger retries;
@property(nonatomic, copy) NSDictionary* httpHeaders;
@property(nonatomic) BOOL automaticallyChecksForUpdates;
@property(nonatomic) BOOL automaticallyDownloadsUpdates;
@property(nonatomic) BOOL canCheckForUpdates;
@end

namespace {
CardSparkle* sparkle;
}
@implementation CardSparkle
@synthesize stage = _stage;
@synthesize checks = _checks;
@synthesize installs = _installs;
@synthesize retries = _retries;
- (NSString*)versionString {
  return @"456";
}
- (NSString*)displayVersionString {
  return @"1.3";
}
- (BOOL)userInitiated {
  return NO;
}
- (void)checkForUpdates {
  ++_checks;
}
@synthesize httpHeaders = _httpHeaders;
@synthesize automaticallyChecksForUpdates = _automaticallyChecksForUpdates;
@synthesize automaticallyDownloadsUpdates = _automaticallyDownloadsUpdates;
@synthesize canCheckForUpdates = _canCheckForUpdates;
- (instancetype)initWithHostBundle:(NSBundle*)host
                 applicationBundle:(NSBundle*)application
                        userDriver:(id)driver
                          delegate:(id)delegate {
  if ((self = [super init])) {
    sparkle = self;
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
    if (getenv("TANGENT_UPDATE_LIGHT")) {
      base::test::TestFuture<Status> changed;
      service_->SetSpaceTheme(space, {"#b2bef5"}, 0, 1, 0,
                              changed.GetCallback());
      ASSERT_EQ(changed.Get(), Status::kOk);
    }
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
    sparkle = nil;
    if (!persist_) {
      [defaults_ removePersistentDomainForName:suite_];
    }
    [defaults_ synchronize];
    window_.level = level_;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  enum class Phase { kInstalled, kAvailable, kReady };

  void Start(bool relaunch = false, Phase phase = Phase::kInstalled) {
    if (!relaunch) {
      [defaults_ removePersistentDomainForName:suite_];
      [defaults_ setObject:@"first launch" forKey:@"marker"];
      if (phase == Phase::kInstalled) {
        [defaults_ setObject:@{@"build" : @"123", @"version" : @"1.2"}
                      forKey:kStaged];
      }
    } else {
      ASSERT_TRUE([[defaults_ stringForKey:@"marker"] isEqual:@"first launch"]);
    }
    driver_ =
        updater::SetUpdaterForTesting(CardSparkle.class, @"123", defaults_);
    ASSERT_TRUE(driver_);
    if (phase != Phase::kInstalled) {
      sparkle.stage = phase == Phase::kReady ? 2 : 0;
      [driver_ showUpdateFoundWithAppcastItem:sparkle
                                        state:sparkle
                                        reply:^(NSInteger choice) {
                                          if (choice == 1) {
                                            ++sparkle.installs;
                                          } else {
                                            EXPECT_EQ(choice, 2);
                                          }
                                        }];
    }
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

  // Check both the Views result and AppKit's native window-drag handoff.
  // Synthetic input must never move the user's hardware cursor.
  void CheckDrag(TangentBrowserView* view, int x, int y) {
    NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    EXPECT_EQ(HTCAPTION, view->NonClientHitTest(gfx::Point(x, y)))
        << x << "," << y;
    NSPoint point = NSMakePoint(x, NSHeight(window.contentView.bounds) - y);
    EXPECT_FALSE([window.contentView
        hitTest:[window.contentView.superview convertPoint:point
                                                  fromView:nil]]);
  }

  void CheckBoth(TangentBrowserView* other, bool closed) {
    for (auto* v : {view_.get(), other}) {
      CheckDrag(v, 90, 600);
      CheckDrag(v, 145, 20);
      if (closed)
        CheckDrag(v, 90, 730);
    }
  }

  id<CardDriver> driver_ = nil;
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
  CheckBoth(other, false);
  NSRect link = [Find(window_, kNotes) accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(link));
  NSRect guard =
      NSMakeRect(NSMinX(link) - 50, NSMinY(link) - 10, NSWidth(link) + 95, 58);
  controls.Click({.label = kNotes,
                  .shot = @"link",
                  .feedback = Feedback::kUnderline,
                  .paint = link,
                  .guard = guard,
                  .cursor = NSCursor.pointingHandCursor});
  ExpectNotes();
  EXPECT_TRUE(Find(second, kDismiss));
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  controls.Click({kDismiss, @"close", Feedback::kCircle});
  EXPECT_TRUE(controls.Save(@"closed"));
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE(Find(second, kDismiss));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  CheckBoth(other, true);
  persist_ = true;
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Installed) {
  ASSERT_NO_FATAL_FAILURE(Start(true));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  EXPECT_FALSE(Find(window_, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, PRE_Available) {
  ASSERT_NO_FATAL_FAILURE(Start(false, Phase::kAvailable));
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  Controls().Click({kDismiss, @"available-close", Feedback::kCircle});
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE(Find(second, kDismiss));
  EXPECT_TRUE(
      [[defaults_ stringForKey:@"TangentDismissedUpdateBuild"] isEqual:@"456"]);
  EXPECT_EQ(sparkle.checks, 0);
  persist_ = true;
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Available) {
  ASSERT_NO_FATAL_FAILURE(Start(true, Phase::kAvailable));
  EXPECT_TRUE(
      [[defaults_ stringForKey:@"TangentDismissedUpdateBuild"] isEqual:@"456"]);
  EXPECT_FALSE(Find(window_, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Ready) {
  ASSERT_NO_FATAL_FAILURE(Start(false, Phase::kReady));
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  auto controls = Controls();
  controls.Click({.label = @"Update ready 1.3",
                  .shot = @"ready",
                  .feedback = Feedback::kInk,
                  .hover_ms = 100});
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  ASSERT_TRUE(Find(window_, @"Restart and update"));
  EXPECT_FALSE(Find(second, @"Restart and update"));
  controls.Click({@"Automatically download updates", @"automatic"});
  EXPECT_TRUE(sparkle.automaticallyDownloadsUpdates);
  EXPECT_EQ(sparkle.installs, 0);
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  controls.Click({@"Restart and update", @"restart", Feedback::kOutline});
  EXPECT_EQ(sparkle.installs, 1);
  EXPECT_EQ(sparkle.checks, 0);
  EXPECT_FALSE(Find(window_, @"Restart and update"));
  // Restart and Retry overlap. Sample Retry from a real resting state.
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  [driver_ showInstallingUpdateWithApplicationTerminated:NO
                             retryTerminatingApplication:^{
                               ++sparkle.retries;
                             }];
  Frames();
  EXPECT_TRUE(Find(second, @"Retry quit"));
  controls.Click({@"Retry quit", @"retry"});
  EXPECT_EQ(sparkle.retries, 1);
  EXPECT_EQ(sparkle.installs, 1);
  EXPECT_FALSE(Find(second, @"Retry quit"));
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  controls.Click({kDismiss, @"quit-close", Feedback::kCircle});
  EXPECT_FALSE(Find(second, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Download) {
  ASSERT_NO_FATAL_FAILURE(Start(false, Phase::kAvailable));
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  auto controls = Controls();
  controls.Click({.label = @"Update available 1.3",
                  .shot = @"available",
                  .feedback = Feedback::kInk,
                  .hover_ms = 100});
  controls.Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
  controls.Click({@"Download update", @"download", Feedback::kOutline});
  EXPECT_EQ(sparkle.checks, 1);
  EXPECT_EQ(sparkle.installs, 0);
  [driver_ showDownloadDidReceiveExpectedContentLength:100];
  [driver_ showDownloadDidReceiveDataOfLength:42];
  Frames(350);
  EXPECT_TRUE(Find(window_, @"Downloading"));
  EXPECT_TRUE(controls.Save(@"downloading"));
  [driver_ showDownloadDidStartExtractingUpdate];
  Frames();
  EXPECT_TRUE(Find(window_, @"Preparing…"));
  EXPECT_TRUE(controls.Save(@"preparing"));
  controls.Click({kDismiss, @"preparing-close", Feedback::kCircle});
  EXPECT_EQ(sparkle.checks, 1);
  EXPECT_FALSE(Find(second, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Disabled) {
  ASSERT_NO_FATAL_FAILURE(Start(false, Phase::kAvailable));
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  sparkle.automaticallyChecksForUpdates = NO;
  sparkle.canCheckForUpdates = NO;
  Frames();
  auto controls = Controls();
  ASSERT_TRUE(controls.TabTo(@"Update available 1.3", @"available"));
  controls.Key(ui::VKEY_RETURN);
  Frames(600);
  EXPECT_FALSE(Find(second, @"Download update"));
  controls.Click({.label = @"Enable automatic checks in Update Settings to "
                           @"download automatically",
                  .shot = @"disabled-automatic",
                  .feedback = Feedback::kDisabled,
                  .cursor = NSCursor.arrowCursor});
  controls.Click({.label = @"Download update",
                  .shot = @"disabled-download",
                  .feedback = Feedback::kDisabled,
                  .cursor = NSCursor.arrowCursor});
  EXPECT_FALSE(sparkle.automaticallyDownloadsUpdates);
  EXPECT_EQ(sparkle.checks, 0);
  EXPECT_EQ(sparkle.installs, 0);
  EXPECT_TRUE(Find(window_, kDismiss));
  EXPECT_TRUE(Find(second, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Stopped) {
  ASSERT_NO_FATAL_FAILURE(Start(false, Phase::kReady));
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  [driver_ showUpdaterError:[NSError errorWithDomain:@"test"
                                                code:1
                                            userInfo:nil]
            acknowledgement:^{
            }];
  Frames();
  EXPECT_TRUE(Find(window_, @"Update stopped"));
  EXPECT_TRUE(Find(second, @"Update stopped"));
  Controls().Click({kDismiss, @"stopped-close", Feedback::kCircle});
  EXPECT_FALSE(Find(second, kDismiss));
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_EQ(sparkle.installs, 0);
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
