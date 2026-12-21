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
- (void)dismissUpdateInstallation;
- (NSString*)statusText;
- (void)showUserInitiatedUpdateCheckWithCancellation:(void (^)(void))cancel;
- (void)showUpdateNotFoundWithError:(NSError*)error
                    acknowledgement:(void (^)(void))ack;
- (void)showDownloadInitiatedWithCancellation:(void (^)(void))cancel;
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

struct Scenario {
  std::string name;
  bool light;
};

std::vector<Scenario> Scenarios() {
  std::vector<Scenario> result;
#define JOURNEY(name)               \
  result.push_back({#name, false}); \
  result.push_back({#name, true});
#define STATE(...)
#include "tangent/browser/test/rare_states.inc"
#undef STATE
#undef JOURNEY
  return result;
}

class TangentRareStateTest : public TangentWorkspacePresentationTest,
                             public testing::WithParamInterface<Scenario> {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space);
    ASSERT_TRUE(host_);
    if (GetParam().light) {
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
    other_ = nullptr;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  enum class Phase { kInstalled, kAvailable, kReady, kIdle };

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
    if (phase == Phase::kAvailable || phase == Phase::kReady) {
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
      return Find(window_, relaunch || phase == Phase::kIdle ? @"Address"
                                                             : kDismiss) != nil;
    }));
    Frames(400);
  }

  ChromeControl Controls() {
    return ChromeControl(
        view_,
        NSProcessInfo.processInfo.environment[@"TANGENT_UPDATE_CAPTURE"]);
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

  void Press(control_test::Target target) {
    SCOPED_TRACE(base::SysNSStringToUTF8(target.label));
    if (keyboard_) {
      ASSERT_TRUE(Controls().TabTo(target.label, target.shot));
      Controls().Key(key_);
      Frames(400);
    } else {
      Controls().Move([window_ convertPointToScreen:NSMakePoint(100, 200)]);
      Controls().Click(target);
    }
  }

  void Expand() {
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = ready_ ? @"Update ready 1.3" : @"Update available 1.3",
               .shot = ready_ ? @"ready" : @"available",
               .feedback = Feedback::kInk,
               .hover_ms = 100}));
    NSString* action = ready_ ? @"Restart and update" : @"Download update";
    ASSERT_TRUE(Find(window_, action));
    EXPECT_FALSE(Find(second_, action));
  }

  void OpenNotes() {
    const bool installed = Find(window_, kNotes) != nil;
    NSString* label = installed ? kNotes : @"Release notes";
    NSRect link = [Find(window_, label) accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(link));
    NSRect guard = installed ? NSMakeRect(NSMinX(link) - 50, NSMinY(link) - 10,
                                          NSWidth(link) + 95, 58)
                             : NSZeroRect;
    int count = host_->tab_strip_model()->count();
    ASSERT_NO_FATAL_FAILURE(Press({.label = label,
                                   .shot = @"link",
                                   .feedback = Feedback::kUnderline,
                                   .paint = link,
                                   .guard = guard,
                                   .cursor = NSCursor.pointingHandCursor}));
    EXPECT_EQ(host_->tab_strip_model()->count(), count + 1);
    ASSERT_TRUE(view_->EffectiveActiveWebContents());
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetVisibleURL(), GURL(kUrl));
    EXPECT_TRUE(Find(window_, kDismiss));
    EXPECT_TRUE(Find(second_, kDismiss));
    if (installed)
      EXPECT_TRUE([defaults_ dictionaryForKey:kStaged]);
  }

  void Automatic(bool enable) {
    EXPECT_NE(sparkle.automaticallyDownloadsUpdates, enable);
    Press({@"Automatically download updates", @"automatic"});
    EXPECT_EQ(sparkle.automaticallyDownloadsUpdates, enable);
    EXPECT_EQ(sparkle.installs, 0);
    EXPECT_EQ(sparkle.checks, 0);
  }
  void EnableAuto() { Automatic(true); }
  void DisableAuto() { Automatic(false); }

  void Download() {
    Press({@"Download update", @"download", Feedback::kOutline});
    EXPECT_EQ(sparkle.checks, 1);
    EXPECT_EQ(sparkle.installs, 0);
  }
  void Restart() {
    Press({@"Restart and update", @"restart", Feedback::kOutline});
    EXPECT_EQ(sparkle.installs, 1);
    EXPECT_EQ(sparkle.checks, 0);
    EXPECT_FALSE(Find(window_, @"Restart and update"));
  }
  void RetryQuit() {
    EXPECT_TRUE(Find(second_, @"Retry quit"));
    Press({@"Retry quit", @"retry"});
    EXPECT_EQ(sparkle.retries, 1);
    EXPECT_EQ(sparkle.installs, 1);
    EXPECT_FALSE(Find(second_, @"Retry quit"));
  }

  void Disabled(NSString* label, NSString* shot) {
    id node = Find(window_, label);
    ASSERT_TRUE(node);
    EXPECT_FALSE([node isAccessibilityEnabled]);
    if (!keyboard_)
      Controls().Click({label, shot, Feedback::kDisabled});
    EXPECT_FALSE(sparkle.automaticallyDownloadsUpdates);
    EXPECT_EQ(sparkle.checks, 0);
    EXPECT_EQ(sparkle.installs, 0);
    EXPECT_TRUE(Find(window_, kDismiss));
    EXPECT_TRUE(Find(second_, kDismiss));
  }
  void DisabledAuto() {
    Disabled(
        @"Enable automatic checks in Update Settings to download automatically",
        @"disabled-automatic");
  }
  void DisabledDownload() {
    Disabled(@"Download update", @"disabled-download");
  }

  void NoCard() {
    EXPECT_FALSE(Find(window_, kDismiss));
    EXPECT_FALSE(Find(second_, kDismiss));
    EXPECT_FALSE(Find(window_, kNotes));
    EXPECT_FALSE(notice_.sidebar_visible);
  }

  void Close(bool installed, bool escape = false) {
    NSInteger checks = sparkle.checks, installs = sparkle.installs,
              retries = sparkle.retries;
    if (escape) {
      ASSERT_TRUE(Controls().TabTo(installed ? kNotes : kDismiss, nil));
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
    } else {
      control_test::Target close{kDismiss, @"close", Feedback::kCircle};
      // Retry removes the neighboring button while this row is under
      // the pointer. Allow the replacement frame to present before sampling.
      if (notice_.phase == "quit-requested")
        close.hover_ms = 350;
      if (notice_.percent < 0 &&
          (notice_.phase == "downloading" || notice_.phase == "preparing")) {
        NSString* label =
            notice_.phase == "preparing" ? @"Preparing…" : @"Downloading";
        NSRect track = [Find(window_, label) accessibilityFrame];
        ASSERT_FALSE(NSIsEmptyRect(track));
        ASSERT_LE(NSHeight(track), 6);
        close.moving_sibling = track;
      }
      ASSERT_NO_FATAL_FAILURE(Press(close));
    }
    ASSERT_TRUE(Controls().Save(@"closed"));
    NoCard();
    if (installed) {
      EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
    } else {
      EXPECT_TRUE([[defaults_ stringForKey:@"TangentDismissedUpdateBuild"]
          isEqual:@"456"]);
    }
    EXPECT_EQ(sparkle.checks, checks);
    EXPECT_EQ(sparkle.installs, installs);
    EXPECT_EQ(sparkle.retries, retries);
    // A fresh publish of the same cause must not resurrect the notice.
    sparkle.canCheckForUpdates = !sparkle.canCheckForUpdates;
    Frames();
    NoCard();
  }
  void Acknowledge() { Close(true); }
  void Dismiss() { Close(false); }
  void ShowRestart() { EXPECT_TRUE(Find(window_, @"Restarting…")); }
  void ShowProgress() { EXPECT_TRUE(Find(window_, @"Downloading")); }

  void Install() {
    Start();
    CheckBoth(other_, false);
  }
  void FoldAndDismiss() {
    if (!keyboard_)
      return;
    for (bool staged : {false, true}) {
      staged ? Stage() : Offer();
      ASSERT_NO_FATAL_FAILURE(Expand());
      Controls().Key(ui::VKEY_ESCAPE);
      Frames(400);
      EXPECT_FALSE(
          Find(window_, staged ? @"Restart and update" : @"Download update"));
      EXPECT_TRUE(Find(window_, kDismiss));
      EXPECT_TRUE(Find(second_, kDismiss));
      Close(false, true);
    }
  }

  void Offer() {
    ready_ = false;
    Start(false, Phase::kAvailable);
  }
  void Stage() {
    ready_ = true;
    Start(false, Phase::kReady);
  }
  void Launch() { Start(false, Phase::kIdle); }
  void Continue() {}
  void Check() {
    [driver_ showUserInitiatedUpdateCheckWithCancellation:^{
    }];
  }
  void Interrupt() {
    ASSERT_EQ(notice_.phase, "checking");
    for (NSString* status in @[@"Checking", @"Downloading", @"Preparing"]) {
      if ([status isEqual:@"Downloading"])
        BeginDownload();
      if ([status isEqual:@"Preparing"]) {
        BeginDownload();
        Extract();
      }
      ASSERT_TRUE([[driver_ statusText] containsString:status]);
      [driver_ dismissUpdateInstallation];
      Frames();
      EXPECT_EQ(notice_.phase, "idle");
      EXPECT_FALSE([[driver_ statusText] containsString:status])
          << "menu still reports a running operation after dismissal";
      NoCard();
      EXPECT_EQ(sparkle.checks, 0);
      EXPECT_EQ(sparkle.installs, 0);
    }
  }
  void NoUpdate() {
    Check();
    [driver_ showUpdateNotFoundWithError:nil
                         acknowledgement:^{
                         }];
  }
  void FailCheck() {
    [driver_ showUpdaterError:[NSError errorWithDomain:@"test"
                                                  code:1
                                              userInfo:nil]
              acknowledgement:^{
              }];
  }
  void FailRestart() {
    Stage();
    FailCheck();
  }
  void WaitForQuit() {
    [driver_ showInstallingUpdateWithApplicationTerminated:NO
                               retryTerminatingApplication:^{
                                 ++sparkle.retries;
                               }];
  }
  void DelayQuit() {
    Stage();
    WaitForQuit();
  }
  void BeginDownload() {
    Offer();
    [driver_ showDownloadInitiatedWithCancellation:^{
    }];
  }
  void DownloadBytes() {
    BeginDownload();
    ReceiveBytes();
  }
  void ReceiveBytes() {
    [driver_ showDownloadDidReceiveExpectedContentLength:100];
    [driver_ showDownloadDidReceiveDataOfLength:42];
    EXPECT_EQ(notice_.percent, 42);
  }
  void Extract() { [driver_ showDownloadDidStartExtractingUpdate]; }
  void Block(bool staged) {
    staged ? Stage() : Offer();
    sparkle.automaticallyChecksForUpdates = NO;
    sparkle.canCheckForUpdates = NO;
    Frames();
    // Mixed input: keyboard disclosure followed by a disabled mouse press must
    // leave the focus ring intact.
    NSString* label = staged ? @"Update ready 1.3" : @"Update available 1.3";
    ASSERT_TRUE(Controls().TabTo(label, @"available"));
    Controls().Key(ui::VKEY_RETURN);
    Frames(600);
    EXPECT_FALSE(
        Find(second_, staged ? @"Restart and update" : @"Download update"));
  }
  void BlockChecks() { Block(false); }
  void BlockStagedChecks() { Block(true); }

  void Footer(bool media, bool file) {
    Start();
    // Only the neighbors' geometry is under test here. They carry no
    // live player or download authority and must never be activated.
    std::array<uint8_t, 16> id{1};
    WindowSetMediaGpuiMac(view_->gpui_handle(), media ? &id : nullptr,
                          profile_key_, "Song", true, false, false, {}, false,
                          false);
    std::vector<GpuiDownloadRowInfo> rows;
    if (file)
      rows.push_back({.filename = "File.pdf",
                      .id = 1,
                      .received_bytes = 50,
                      .total_bytes = 100});
    SetActiveDownloadsGpuiMac(view_->gpui_handle(), rows);
    Frames(400);
    media_ = media;
    file_ = file;
    CheckNeighbors();
  }

  void CheckNeighbors() {
    EXPECT_EQ(Find(window_, @"Go to Song") != nil, media_);
    EXPECT_EQ(Find(window_, @"File.pdf · Downloading · 50%") != nil, file_);
  }
  void Both() { Footer(true, true); }
  void File() { Footer(false, true); }
  void Media() { Footer(true, false); }
  void Neither() { Footer(false, false); }

  using Step = void (TangentRareStateTest::*)();
  void State(const char* phase,
             NSString* name,
             Step setup,
             std::initializer_list<Step> actions) {
    SCOPED_TRACE(base::SysNSStringToUTF8(name));
    ASSERT_NO_FATAL_FAILURE((this->*setup)());
    Frames(350);
    EXPECT_EQ(notice_.phase, phase);
    if (std::string_view(phase) != "idle" &&
        std::string_view(phase) != "checking" &&
        std::string_view(phase) != "up-to-date" &&
        std::string_view(phase) != "error") {
      EXPECT_TRUE(notice_.sidebar_visible);
      ASSERT_TRUE(Find(window_, kDismiss));
      ASSERT_TRUE(Find(second_, kDismiss));
    }
    if (notice_.phase == "downloading" && [name hasPrefix:@"Unknown"])
      EXPECT_EQ(notice_.percent, -1);
    if (notice_.phase == "waiting-for-quit")
      EXPECT_TRUE(Find(window_, @"Retry quit"));
    if (notice_.phase == "quit-requested")
      EXPECT_TRUE(Find(window_, @"Quit requested"));
    if (notice_.phase == "preparing") {
      EXPECT_TRUE(Find(window_, @"Preparing…"));
      EXPECT_EQ(sparkle.checks, 1);
    }
    if (notice_.phase == "restart-failed") {
      EXPECT_TRUE(Find(window_, @"Update stopped"));
      EXPECT_TRUE(Find(second_, @"Update stopped"));
      EXPECT_EQ(sparkle.installs, 0);
    }
    if (GetParam().name == "Footer") {
      CheckNeighbors();
      if (!media_ && !file_ && !notice_.sidebar_visible)
        CheckBoth(other_, true);
    }
    if (!keyboard_) {
      NSString* dir =
          NSProcessInfo.processInfo.environment[@"TANGENT_RARE_CAPTURE"];
      NSString* prefix = [dir
          stringByAppendingPathComponent:GetParam().light ? @"Light" : @"Dark"];
      ASSERT_TRUE(ChromeControl(view_, prefix).Save(name));
    }
    for (Step action : actions) {
      ASSERT_NO_FATAL_FAILURE((this->*action)());
    }
  }

  void RunJourney(bool keyboard) {
    keyboard_ = keyboard;
    auto subscription = updater::ObserveNotice(base::BindLambdaForTesting(
        [&](const updater::Notice& notice) { notice_ = notice; }));
    const auto& name = GetParam().name;
    bool installed = name == "Installed";
    bool persistent = installed || name == "Available";
    if (keyboard && persistent) {
      Start(true, installed ? Phase::kInstalled : Phase::kAvailable);
      EXPECT_FALSE(Find(window_, kDismiss));
      if (installed)
        EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
      else
        EXPECT_TRUE([[defaults_ stringForKey:@"TangentDismissedUpdateBuild"]
            isEqual:@"456"]);
    }
    other_ = AddViewport();
    second_ = other_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    Find(second_, @"Address");
    Find(window_, @"Address");
    // Focus changes refresh the real media controller. Settle that
    // publication before installing any synthetic footer neighbors.
    [window_ makeKeyWindow];
    Frames(400);
    ASSERT_TRUE(window_.isKeyWindow);
    if (installed && keyboard) {
      Start();
      Close(true, true);
    }
    bool active = false;
#define JOURNEY(group) active = name == #group;
#define STATE(phase, picture, setup, ...)                                 \
  if (active) {                                                           \
    ASSERT_NO_FATAL_FAILURE(State(                                        \
        phase, @ #picture, &TangentRareStateTest::setup, {__VA_ARGS__})); \
  }
#include "tangent/browser/test/rare_states.inc"
#undef STATE
#undef JOURNEY
    if (installed) {
      CheckBoth(other_, true);
      if (keyboard) {
        key_ = ui::VKEY_SPACE;
        Start();
        OpenNotes();
        Acknowledge();
      }
    }
    if (name == "Available") {
      EXPECT_EQ(sparkle.checks, 0);
      FoldAndDismiss();
    }
    persist_ = persistent && !keyboard;
  }

  id<CardDriver> driver_ = nil;
  NSWindow* window_ = nil;
  NSWindow* second_ = nil;
  NSWindowLevel level_ = NSNormalWindowLevel;
  NSString* suite_ = nil;
  NSUserDefaults* defaults_ = nil;
  bool persist_ = false;
  bool keyboard_ = false;
  bool ready_ = false;
  bool media_ = false;
  bool file_ = false;
  ui::KeyboardCode key_ = ui::VKEY_RETURN;
  updater::Notice notice_;
  raw_ptr<Browser> host_ = nullptr;
  raw_ptr<TangentBrowserView> other_ = nullptr;
};

IN_PROC_BROWSER_TEST_P(TangentRareStateTest, PRE_Controls) {
  RunJourney(false);
}

IN_PROC_BROWSER_TEST_P(TangentRareStateTest, Controls) {
  RunJourney(true);
}

INSTANTIATE_TEST_SUITE_P(Tangent,
                         TangentRareStateTest,
                         testing::ValuesIn(Scenarios()),
                         [](const testing::TestParamInfo<Scenario>& info) {
                           return info.param.name +
                                  (info.param.light ? "Light" : "Dark");
                         });

}  // namespace
}  // namespace tangent::presentation_test
