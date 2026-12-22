// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <fcntl.h>
#include <sys/file.h>

#include "base/base_paths.h"
#include "base/files/scoped_file.h"
#include "base/posix/eintr_wrapper.h"
#include "base/test/scoped_path_override.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/extension_install_prompt.h"
#include "chrome/browser/extensions/extension_install_prompt_show_params.h"
#include "chrome/browser/extensions/install_tracker_factory.h"
#include "chrome/browser/ui/extensions/extension_post_install_dialog.h"
#include "chrome/common/url_constants.h"
#include "chrome/common/webui_url_constants.h"
#include "components/permissions/permission_request_manager.h"
#include "components/permissions/request_type.h"
#include "components/permissions/test/mock_permission_request.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/web_contents_observer.h"
#include "extensions/browser/active_install_data.h"
#include "extensions/browser/install_prompt_data.h"
#include "extensions/browser/install_tracker.h"
#include "extensions/common/extension_builder.h"
#include "extensions/test/test_extension_dir.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/surfaces/tangent_protected_media.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/test/address_form.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/import_prompt_test.h"
#include "tangent/browser/test/protected_media_test.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/update/tangent_updater_mac.h"
#include "tangent_gpui.h"
#include "ui/base/hit_test.h"
#include "ui/base/test/scoped_fake_full_keyboard_access.h"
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

@protocol WelcomeForm <NSObject>
- (void)showEmail;
- (BOOL)retryAuthentication:(NSString*)error;
@end

@interface WelcomeAccountProbe : NSObject
@property(nonatomic) NSInteger attempts;
@end
@implementation WelcomeAccountProbe
@synthesize attempts = _attempts;
- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code {
  ++_attempts;
}
@end

namespace tangent::presentation_test {
namespace {
NSString* const kHint = @"TangentFavoritesHintDismissed";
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
  void SetUpCommandLine(base::CommandLine* command) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(command);
    if (GetParam().name == "OnboardingSync")
      command->AppendSwitch("disable-sync");
  }

  void SetUp() override {
    if (GetParam().name == "FavoritesHint") {
      // Browser tests have their own application defaults domain, one for all
      // of them. The product keeps this setting there and reads it as it
      // starts, so journeys that run at the same time take turns from before
      // the start, and each begins and ends without it.
      hint_turn_.reset(open("/tmp/tangent-favorites-hint-test.lock",
                            O_CREAT | O_RDWR | O_CLOEXEC, 0600));
      ASSERT_TRUE(hint_turn_.is_valid());
      ASSERT_EQ(HANDLE_EINTR(flock(hint_turn_.get(), LOCK_EX)), 0);
      ForgetHint();
    }
    TangentWorkspacePresentationTest::SetUp();
  }

  static void ForgetHint() {
    [NSUserDefaults.standardUserDefaults removeObjectForKey:kHint];
    [NSUserDefaults.standardUserDefaults synchronize];
  }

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
    if (GetParam().name.starts_with("FairPlayPrivate")) {
      auto* private_browser =
          BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
      ASSERT_TRUE(private_browser);
      view_ = views::AsViewClass<TangentBrowserView>(
          BrowserView::GetBrowserViewForBrowser(private_browser));
      view_->InitializeWorkspaceViewportForTesting();
      base::RunLoop().RunUntilIdle();
      const auto private_tab = AddTab(private_browser, true);
      base::test::TestFuture<TabSelectionOutcome> selected;
      service_->SelectTab(view_->viewport_id(),
                          workspace::TabTarget{ProfileKey(ProfileRuntimeKey(
                              private_browser->GetProfile())), TabId(private_tab)},
                          selected.GetCallback());
      ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
      ASSERT_TRUE(view_->EffectiveActiveWebContents()
                      ->GetBrowserContext()->IsOffTheRecord());
    }
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    // Like the owned-surfaces test, permit the first click while our
    // offscreen application is inactive. Never move the hardware cursor.
    level_ = window_.level;
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    // The launcher names every journey's data folder "user_data"; the folder
    // around it is the journey's own and stays the same after a relaunch.
    auto dir =
        browser()->GetProfile()->GetPath().DirName().DirName().BaseName();
    suite_ = [@"tangent_browser_tests.update."
        stringByAppendingString:base::SysUTF8ToNSString(dir.AsUTF8Unsafe())];
    defaults_ = [[NSUserDefaults alloc] initWithSuiteName:suite_];
    ASSERT_TRUE(defaults_);
  }

  void TearDownOnMainThread() override {
    if (GetParam().name.starts_with("FairPlay"))
      webkit::TangentWebKitSurface::SetTrustLoopbackCertsForTesting(false);
    // Leave the chrome pane before FakeNSWindowFocusDonor orders out
    // the test window. It does not deliver AppKit's normal blur sequence.
    if (view_->GetFocusManager()->GetFocusedView() == view_->chrome_pane()) {
      EXPECT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_FOCUS_NEXT_PANE));
    }
    if (window_.attachedSheet)
      [window_.attachedSheet cancelOperation:nil];
    if (GetParam().name == "FavoritesHint") {
      ForgetHint();
      hint_turn_.reset();
    }
    if (keychain_)
      keychain_->Release();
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
        view_, NSProcessInfo.processInfo.environment[@"TANGENT_UPDATE_CAPTURE"],
        crash_scope_);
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
    for (NSString* status in @[ @"Checking", @"Downloading", @"Preparing" ]) {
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
    // A focus change republishes the media controller. Use a real session
    // so a synthetic player cannot disappear when keyboard focus moves.
    if (media && !media_) {
      ASSERT_NO_FATAL_FAILURE(StartPlayback());
    } else if (!media && media_) {
      ASSERT_NO_FATAL_FAILURE(TestPage());
      ASSERT_TRUE(
          base::test::RunUntil([&] { return !Find(window_, @"Pause"); }));
    }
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
    EXPECT_EQ(Find(window_, @"Pause") != nil, media_);
    EXPECT_EQ(Find(window_, @"File.pdf · Downloading · 50%") != nil, file_);
  }
  void Both() { Footer(true, true); }
  void File() { Footer(false, true); }
  void Media() { Footer(true, false); }
  void Neither() { Footer(false, false); }

  ChromeControl Welcome() { return ChromeControl::Welcome(view_, welcome_); }

  void WelcomePress(NSString* label) {
    ASSERT_TRUE(Find(welcome_, label));
    if (keyboard_) {
      ASSERT_TRUE(Welcome().TabTo(label, nil));
      Welcome().Key(ui::VKEY_SPACE);
    } else {
      NSRect host =
          gpui_bridge_internal::HostViewFor(view_->gpui_handle()).frame;
      Welcome().Move(
          [welcome_ convertPointToScreen:NSMakePoint(NSMidX(host),
                                                     NSMinY(host) + 70)],
          450);
      control_test::Target target{label, nil};
      target.hover_ms = 500;
      Welcome().Click(target);
    }
    Frames(400);
    EXPECT_FALSE(second_.attachedSheet);
    EXPECT_FALSE(Find(second_, @"Not now"));
  }

  void OpenWelcome() {
    ui::test::ScopedFakeFullKeyboardAccess::GetInstance()
        ->set_full_keyboard_access_state(true);
    if (!home_)
      home_.emplace(base::DIR_HOME);
    ASSERT_TRUE(StartOnboardingGpuiMac(view_->gpui_handle()));
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    ASSERT_TRUE(base::test::RunUntil([&] { return host.welcomePanel != nil; }));
    welcome_ = host.welcomePanel;
    welcome_.appearance = [NSAppearance
        appearanceNamed:GetParam().light ? NSAppearanceNameAqua
                                         : NSAppearanceNameDarkAqua];
    [welcome_ makeKeyWindow];
    // The arrival film can keep the run loop busy continuously. Pump
    // frames before reading AX instead of waiting for an idle callback.
    Frames(600);
    for (int i = 0; i < 50 && !Find(welcome_, @"Mute sound"); ++i) {
      [welcome_ makeKeyWindow];
      Welcome().Move([welcome_ convertPointToScreen:NSMakePoint(
          NSMidX(host.frame) + i, NSMidY(host.frame))], 100);
    }
    ASSERT_TRUE(Find(welcome_, @"Mute sound"));
    Welcome().Key(ui::VKEY_RETURN);
    Frames(400);
    // This isn't the startup owner. Supply readiness without a Keychain
    // request. Discovery runs in the test's empty home.
    WelcomeReply(R"({"kind":"storage_ready"})");
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(welcome_, @"Start fresh") != nil; }));
    ASSERT_TRUE(welcome_.isKeyWindow);
  }

  void WelcomeReply(const char* json) {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    gpui_bridge_internal::g_api.window_onboarding_update(host.tangentHandle,
                                                         json);
    Frames(500);
  }

  void SetupSync() {
    ASSERT_NO_FATAL_FAILURE(OpenWelcome());
    ASSERT_TRUE(Welcome().TabTo(@"Start fresh", nil));
    Welcome().Key(ui::VKEY_RETURN);
    Frames(400);
    Welcome().Key(ui::VKEY_RETURN);
    Frames(400);
    ASSERT_TRUE(Find(welcome_, @"Pine"));
    // Release snapshots must not use a live account. Supply only the offer
    // projection. The separate local-service test owns the real session.
    WelcomeReply(R"({"kind":"account","available":true})");
    if (GetParam().light) {
      ASSERT_TRUE(Welcome().TabTo(@"Linen", nil));
      Welcome().Key(ui::VKEY_SPACE);
      ASSERT_TRUE(Welcome().TabTo(@"Continue", nil));
    }
    Welcome().Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_TRUE(Find(welcome_, @"Not now"));
    ASSERT_TRUE(Find(welcome_, @"Sign in"));
    ASSERT_FALSE(welcome_.attachedSheet);
  }

  // A made-up Dia with one password. Everything else about the import has
  // tests of its own. These hold the states that pass by quickly.
  void ImportChoice() {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(source_dir_.CreateUniqueTempDir());
    const auto profile = source_dir_.GetPath().Append(
        "Library/Application Support/Dia/User Data/Default");
    ASSERT_TRUE(base::CreateDirectory(profile));
    ASSERT_TRUE(base::WriteFile(
        profile.Append("Bookmarks"),
        import_test::BookmarksJson({{"https://saved.test/", u"Saved"}})));
    import_test::WriteLogins(profile.Append("Login Data"),
                             {{"https://shop.test/", u"ann", u"word-1"}});
    home_.emplace(base::DIR_HOME, source_dir_.GetPath(), true, false);
    keychain_.emplace();
    ASSERT_NO_FATAL_FAILURE(OpenWelcome());
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Dia"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(welcome_, @"Customize") != nil; }));
  }
  void ToggleImportPasswords() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Saved passwords"));
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Saved passwords"));
    EXPECT_TRUE(keychain_->asked().empty());
  }
  void ExplainApproval() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Import Dia"));
    ASSERT_TRUE(Find(welcome_, @"Import the rest"));
  }
  void LeaveApproval() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Back"));
    ASSERT_TRUE(Find(welcome_, @"Customize"));
    EXPECT_TRUE(keychain_->asked().empty());
  }
  void HoldApproval() {
    keychain_->Answer(errSecUserCanceled);
    keychain_->Hold();
    ASSERT_NO_FATAL_FAILURE(ExplainApproval());
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Continue"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return keychain_->asked().size() == 1u; }));
  }
  void DenyApproval() {
    keychain_->Release();
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(welcome_, @"Try again") != nil; }));
  }
  void RetryImport() {
    keychain_->Answer(noErr);
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Try again"));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return Find(welcome_, @"Continue") && !Find(welcome_, @"Try again");
    }));
    EXPECT_EQ(keychain_->asked().size(), 2u);
  }
  void LeaveImport() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Continue"));
    EXPECT_TRUE(Find(welcome_, @"DuckDuckGo"));
  }

  void SyncBackAndForward() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Back"));
    ASSERT_TRUE(Find(welcome_, @"Pine"));
    ASSERT_TRUE(Welcome().TabTo(@"Continue", nil));
    Welcome().Key(ui::VKEY_RETURN);
    Frames(450);
    ASSERT_TRUE(Find(welcome_, @"Not now"));
  }

  void SyncSound() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Mute sound"));
    ASSERT_TRUE(Find(welcome_, @"Turn sound on"));
  }

  void SyncNotNow() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Not now"));
    ASSERT_TRUE(Find(welcome_, @"Open a tab"));
    ASSERT_FALSE(welcome_.attachedSheet);
  }

  void ReturnToSync() {
    ASSERT_TRUE(Welcome().TabTo(@"Back", nil));
    Welcome().Key(ui::VKEY_SPACE);
    Frames(500);
    ASSERT_TRUE(Find(welcome_, @"Not now"));
  }

  void SyncSkip() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Turn sound on"));
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Skip setup"));
    ASSERT_TRUE(Find(welcome_, @"Open a tab"));
    ASSERT_NO_FATAL_FAILURE(ReturnToSync());
    Welcome().Key(ui::VKEY_ESCAPE);
    Frames(450);
    ASSERT_TRUE(Find(welcome_, @"Open a tab"));
  }

  void NarrowSync() {
    ASSERT_NO_FATAL_FAILURE(ReturnToSync());
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    NSRect rect = host.frame;
    host.frame = NSMakeRect(NSMinX(rect), NSMaxY(rect) - 640, 360, 640);
    gpui_bridge_internal::g_api.window_set_scale(host.tangentHandle,
                                                 welcome_.backingScaleFactor);
    Frames(500);
    NSRect a = [Find(welcome_, @"Not now") accessibilityFrame];
    NSRect b = [Find(welcome_, @"Sign in") accessibilityFrame];
    // The resize animates and layout rounds, so not to the last decimal.
    EXPECT_NEAR(NSWidth(a), NSWidth(b), 0.5);
    EXPECT_NEAR(NSHeight(a), NSHeight(b), 0.5);
    EXPECT_FALSE(NSIntersectsRect(a, b));
    EXPECT_TRUE(NSContainsRect([welcome_ convertRectToScreen:host.frame],
                               NSUnionRect(a, b)));
  }

  void SyncOpen() {
    ASSERT_NO_FATAL_FAILURE(WelcomePress(@"Sign in"));
    NSWindow* sheet = welcome_.attachedSheet;
    ASSERT_TRUE(
        [sheet isKindOfClass:NSClassFromString(@"TangentAccountSheet")]);
    ASSERT_EQ(sheet.sheetParent, welcome_);
    ASSERT_FALSE(window_.attachedSheet);
    ASSERT_FALSE(second_.attachedSheet);
    // Use the native form with a reply probe. No server in the packaging gate.
    probe_ = [WelcomeAccountProbe new];
    [sheet setValue:probe_ forKey:@"actions"];
    ASSERT_TRUE([[sheet valueForKey:@"onboarding"] boolValue]);
    sheet.appearance = welcome_.appearance;
    [(id<WelcomeForm>)sheet showEmail];
    [sheet makeKeyWindow];
    Frames(400);
    ASSERT_TRUE(Find(sheet, @"Sign in instead"));
  }

  void FormPress(NSString* label) {
    ChromeControl sheet(welcome_.attachedSheet, nil);
    if (keyboard_) {
      ASSERT_TRUE(sheet.TabTo(label, nil));
      sheet.Key(ui::VKEY_SPACE);
    } else {
      sheet.Click({.label = label,
                   .shot = nil,
                   .cursor = [label isEqual:@"Sign in instead"]
                                 ? NSCursor.pointingHandCursor
                                 : NSCursor.arrowCursor});
    }
    Frames(400);
  }

  void SyncPassword() {
    NSWindow* sheet = welcome_.attachedSheet;
    NSTextField* email = [sheet valueForKey:@"first"];
    ASSERT_TRUE(email);
    email.stringValue = @"";
    ChromeControl(sheet, nil).Key(ui::VKEY_RETURN);
    EXPECT_EQ(probe_.attempts, 0);
    EXPECT_TRUE(Find(sheet, @"Sign in instead"));
    if (keyboard_) {
      ASSERT_TRUE([[sheet valueForKey:@"cookies"] boolValue]);
      ASSERT_NO_FATAL_FAILURE(FormPress(@"Sync cookies to stay signed in"));
      EXPECT_FALSE([[sheet valueForKey:@"cookies"] boolValue]);
      ASSERT_NO_FATAL_FAILURE(FormPress(@"Sync cookies to stay signed in"));
      EXPECT_TRUE([[sheet valueForKey:@"cookies"] boolValue]);
    }
    email.stringValue = @"example.with.a.long.address.for.the.welcome.panel@"
                        @"accounts.example.test";
    ASSERT_NO_FATAL_FAILURE(FormPress(@"Sign in instead"));
    ASSERT_TRUE([sheet.title isEqual:@"Sign in"]);
    ASSERT_TRUE(
        [[sheet valueForKey:@"first"] isKindOfClass:NSSecureTextField.class]);
    if (keyboard_) {
      // The eye lives inside the field well. AppKit can flatten that
      // subtree in the sheet's AX children. Tab must still reach the eye.
      ChromeControl form(sheet, nil);
      for (bool secure : {true, false}) {
        NSTextField* field = [sheet valueForKey:@"first"];
        NSView* eye = field.superview.subviews.lastObject;
        ASSERT_TRUE([eye isKindOfClass:NSButton.class]);
        EXPECT_TRUE([eye.accessibilityLabel hasPrefix:secure ? @"Show" : @"Hide"]);
        for (int i = 0; i < 10 && sheet.firstResponder != eye; ++i)
          form.Key(ui::VKEY_TAB);
        ASSERT_EQ(sheet.firstResponder, eye);
        form.Key(ui::VKEY_SPACE);
        Frames(350);
        EXPECT_EQ([[sheet valueForKey:@"first"]
                      isKindOfClass:NSSecureTextField.class], !secure);
      }
      ASSERT_NO_FATAL_FAILURE(FormPress(@"Back"));
      ASSERT_TRUE(Find(sheet, @"Sign in instead"));
      ASSERT_NO_FATAL_FAILURE(FormPress(@"Sign in instead"));
      ASSERT_TRUE([sheet.title isEqual:@"Sign in"]);
      EXPECT_EQ(probe_.attempts, 0);
    }
  }

  void SubmitPassword() {
    NSWindow* sheet = welcome_.attachedSheet;
    ChromeControl(sheet, nil).Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_EQ(probe_.attempts, 0);
    EXPECT_TRUE([[[sheet valueForKey:@"error"] stringValue]
        isEqual:@"Enter your password to sign in."]);
    NSTextField* password = [sheet valueForKey:@"first"];
    password.stringValue = @"sample password";
    ASSERT_NO_FATAL_FAILURE(FormPress(@"Sign in"));
    EXPECT_EQ(probe_.attempts, 1);
    EXPECT_FALSE(password.enabled);
    EXPECT_TRUE([[sheet valueForKey:@"closeButton"] isEnabled]);
  }

  void RefusePassword() {
    NSWindow<WelcomeForm>* sheet =
        (NSWindow<WelcomeForm>*)welcome_.attachedSheet;
    ASSERT_EQ(probe_.attempts, 1);
    NSTextField* field = [sheet valueForKey:@"first"];
    ASSERT_TRUE([sheet retryAuthentication:@"Check the password or code and try again."]);
    EXPECT_TRUE([sheet.title isEqual:@"Sign in"]);
    EXPECT_TRUE([[[sheet valueForKey:@"primary"] title] isEqual:@"Sign in"]);
    EXPECT_TRUE(field.enabled && field.currentEditor);
    EXPECT_EQ(field.stringValue.length, 0u);
  }

  void CloseSync() {
    ASSERT_NO_FATAL_FAILURE(FormPress(@"Close"));
    EXPECT_FALSE(welcome_.attachedSheet);
    EXPECT_FALSE(second_.attachedSheet);
    EXPECT_EQ(probe_.attempts, 1);
    ASSERT_TRUE(Find(welcome_, @"Open a tab"));
    Welcome().Key(ui::VKEY_RETURN);
    Frames(500);
    EXPECT_FALSE(welcome_.isVisible);
  }

  void AccountUnavailable() {
    // InProcessBrowserTest owns this process-local AppKit override.
    auto* access = ui::test::ScopedFakeFullKeyboardAccess::GetInstance();
    ASSERT_TRUE(access);
    access->set_full_keyboard_access_state(true);
    ASSERT_FALSE(window_.attachedSheet);
    view_->OnGpuiEvent(
        R"({"type":"browser_setting_action","key":"tangent_account","value":""})");
    ASSERT_TRUE(
        base::test::RunUntil([&] { return window_.attachedSheet != nil; }));
    NSWindow* sheet = window_.attachedSheet;
    ASSERT_TRUE(
        [sheet isKindOfClass:NSClassFromString(@"TangentAccountSheet")]);
    ASSERT_EQ(sheet.sheetParent, window_);
    [sheet makeKeyWindow];
    ASSERT_TRUE(sheet.isKeyWindow);
    ASSERT_FALSE(second_.attachedSheet);
    sheet.appearance = [NSAppearance
        appearanceNamed:GetParam().light ? NSAppearanceNameAqua
                                         : NSAppearanceNameDarkAqua];
    Frames(400);
    ASSERT_TRUE(Find(sheet, @"Done"));
    ASSERT_TRUE(Find(sheet, @"Close"));
  }

  void EndAccount(NSString* label) {
    ASSERT_TRUE(window_.attachedSheet);
    ChromeControl sheet(window_.attachedSheet, nil);
    if (!label) {
      sheet.Key(ui::VKEY_ESCAPE);
    } else if (keyboard_) {
      ASSERT_TRUE(sheet.TabTo(label, nil));
      sheet.Key(ui::VKEY_SPACE);
    } else {
      ASSERT_NO_FATAL_FAILURE(sheet.Click({label, nil}));
    }
    Frames(500);
    ASSERT_FALSE(window_.attachedSheet);
    EXPECT_FALSE(second_.attachedSheet);
  }
  void AccountDone() { EndAccount(@"Done"); }
  void AccountClose() {
    EndAccount(@"Close");
    if (keyboard_) {
      ASSERT_NO_FATAL_FAILURE(AccountUnavailable());
      EndAccount(nil);
    }
  }

  void Hint() {
    ASSERT_TRUE(Find(window_, @"Dismiss Favorites hint"));
    ASSERT_TRUE(Find(second_, @"Dismiss Favorites hint"));
  }

  void HideHint() {
    int count = host_->tab_strip_model()->count();
    Press({@"Dismiss Favorites hint", @"hide-hint"});
    EXPECT_TRUE([NSUserDefaults.standardUserDefaults boolForKey:kHint]);
    EXPECT_FALSE(Find(window_, @"Dismiss Favorites hint"));
    EXPECT_FALSE(Find(second_, @"Dismiss Favorites hint"));
    EXPECT_EQ(host_->tab_strip_model()->count(), count);
  }

  // The transfer chip only opens the library. A projected row is enough
  // here. No file commands are sent to the profile's real download manager.
  void FileStatus(GpuiDownloadState state,
                  NSString* detail,
                  int64_t total = 100) {
    file_label_ = [@"File.pdf · " stringByAppendingString:detail];
    GpuiDownloadRowInfo file{.filename = "File.pdf",
                             .id = 1,
                             .received_bytes = 50,
                             .total_bytes = total,
                             .state = state};
    if (state == GpuiDownloadState::kComplete)
      SetRecentDownloadsGpuiMac(view_->gpui_handle(), {file}, file.id);
    else
      SetActiveDownloadsGpuiMac(view_->gpui_handle(), {file});
    Frames();
    ASSERT_TRUE(Find(window_, file_label_));
    EXPECT_FALSE(Find(second_, file_label_));
  }
  void InProgress() {
    FileStatus(GpuiDownloadState::kInProgress, @"Downloading · 50%");
  }
  void UnknownFile() {
    FileStatus(GpuiDownloadState::kInProgress, @"Downloading · 50 B", 0);
  }
  void CompletedFile() {
    FileStatus(GpuiDownloadState::kComplete, @"Downloaded", 50);
  }
  void Paused() {
    FileStatus(GpuiDownloadState::kPaused, @"Paused · 50 B of 100 B");
  }
  void Held() { FileStatus(GpuiDownloadState::kHeld, @"Waiting for approval"); }
  void OpenDownloads() {
    ASSERT_FALSE(Find(window_, @"Back to tabs"));
    ASSERT_NO_FATAL_FAILURE(Press({.label = file_label_, .shot = @"open-downloads",
                                   .cursor = NSCursor.pointingHandCursor}));
    EXPECT_TRUE(Find(window_, @"Back to tabs"));
    EXPECT_TRUE(Find(window_, @"Downloads"));
    EXPECT_FALSE(Find(second_, @"Back to tabs"));
    EXPECT_FALSE(Find(window_, file_label_));
    Controls().Key(ui::VKEY_ESCAPE);
    Frames(400);
    EXPECT_FALSE(Find(window_, @"Back to tabs"));
    EXPECT_FALSE(Find(second_, @"Back to tabs"));
    SetActiveDownloadsGpuiMac(view_->gpui_handle(), {});
    Frames();
  }

  // What the open Archive says before its file is read, when it can't be, and
  // with a tab in it. The projection is enough: TangentTabArchiveTest has the
  // records and what each control does to them.
  void ShowArchive(uint8_t state, NSString* says) {
    WindowRunCommandGpuiMac(view_->gpui_handle(),
                            TANGENT_COMMAND_TANGENT_ARCHIVE);
    Frames(600);
    std::vector<GpuiArchivedTabInfo> rows;
    if (state == TANGENT_ARCHIVE_READY) {
      rows.push_back({.id = "row", .title = "Tides", .site = "example.com"});
      rows.back().archived_unix_sec = base::Time::Now().ToTimeT();
      rows.back().panes = 1;
    }
    SetArchiveGpuiMac(view_->gpui_handle(), rows, rows.size(), state);
    Frames(400);
    ASSERT_TRUE(Find(window_, @"Back to tabs"));
    EXPECT_FALSE(Find(second_, @"Back to tabs"));
    for (NSString* words in
         @[ @"No archived tabs", @"The Archive isn’t available", @"Tides" ]) {
      EXPECT_EQ(Says(window_, words), [words isEqual:says])
          << base::SysNSStringToUTF8(words);
    }
    EXPECT_EQ(Find(window_, @"Clear All") != nil,
              state == TANGENT_ARCHIVE_READY);
  }
  static bool Says(id node, NSString* words, int depth = 0) {
    if (depth > 64 ||
        ![node respondsToSelector:@selector(accessibilityChildren)]) {
      return false;
    }
    if ([[node accessibilityLabel] isEqual:words] ||
        [[node accessibilityTitle] isEqual:words] ||
        ([node respondsToSelector:@selector(accessibilityValue)] &&
         [[node accessibilityValue] isEqual:words])) {
      return true;
    }
    for (id child in [node accessibilityChildren]) {
      if (Says(child, words, depth + 1)) {
        return true;
      }
    }
    return false;
  }
  void ArchiveLoading() { ShowArchive(TANGENT_ARCHIVE_LOADING, @""); }
  void ArchiveUnavailable() {
    ShowArchive(TANGENT_ARCHIVE_UNAVAILABLE, @"The Archive isn’t available");
  }
  void ArchiveRows() { ShowArchive(TANGENT_ARCHIVE_READY, @"Tides"); }
  void LeaveArchive() {
    ASSERT_NO_FATAL_FAILURE(Press({.label = @"Back to tabs",
                                   .shot = @"leave-archive",
                                   .feedback = Feedback::kCircle,
                                   .navigates = true}));
    EXPECT_FALSE(Find(window_, @"Back to tabs"));
    EXPECT_FALSE(Find(second_, @"Back to tabs"));
  }

  using Requests = surfaces::TangentTabSurfaces;
  using Request = permissions::MockPermissionRequest;
  void TestPage() {
    if (!embedded_test_server()->Started())
      ASSERT_TRUE(embedded_test_server()->Start());
    [window_ makeKeyWindow];
    Frames();
    ASSERT_TRUE(window_.isKeyWindow);
    content::WebContents* page = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(page);
    ASSERT_TRUE(content::NavigateToURL(
        page, embedded_test_server()->GetURL("/empty.html")));
    ASSERT_TRUE(Requests::SurfacesOf(page).empty());
  }

#include "tangent/browser/test/fairplay_controls.inc"

#include "tangent/browser/test/address_controls.inc"

  void Ask(permissions::RequestType type) {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    auto* page = view_->EffectiveActiveWebContents();
    request_ = std::make_unique<Request::MockPermissionRequestState>();
    auto* manager =
        permissions::PermissionRequestManager::FromWebContents(page);
    ASSERT_TRUE(manager);
    manager->AddRequest(
        page->GetPrimaryMainFrame(),
        std::make_unique<Request>(embedded_test_server()->GetURL("/"), type,
                                  request_->GetWeakPtr()));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(window_, @"Don't allow") != nil; }));
    Frames(550);
    ASSERT_FALSE(request_->finished);
    ASSERT_TRUE(Find(window_, @"Allow"));
    ASSERT_TRUE(Find(window_, @"Dismiss"));
    EXPECT_EQ(Find(window_, @"Allow this time") != nil,
              type == permissions::RequestType::kGeolocation);
    EXPECT_FALSE(Find(second_, @"Don't allow"));
  }
  void Midi() { Ask(permissions::RequestType::kMidiSysex); }
  void Location() { Ask(permissions::RequestType::kGeolocation); }
  void Decide(NSString* label, bool granted, bool cancelled) {
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = label, .shot = @"permission", .ends_on_down = true}));
    EXPECT_TRUE(request_->finished);
    EXPECT_EQ(request_->granted, granted);
    EXPECT_EQ(request_->cancelled, cancelled);
    EXPECT_TRUE(
        Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
    EXPECT_FALSE(Find(window_, @"Don't allow"));
    EXPECT_FALSE(Find(second_, @"Don't allow"));
  }
  void Grant() { Decide(@"Allow", true, false); }
  void Deny() { Decide(@"Don't allow", false, false); }
  void Cancel() {
    Decide(@"Dismiss", false, true);
    if (keyboard_) {
      ASSERT_NO_FATAL_FAILURE(Midi());
      ASSERT_TRUE(Controls().TabTo(@"Allow", nil));
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
      EXPECT_TRUE(request_->finished && request_->cancelled);
      EXPECT_FALSE(Find(window_, @"Don't allow"));
    }
  }
  void Once() { Decide(@"Allow this time", true, false); }

  void Crash() {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    auto* page = view_->EffectiveActiveWebContents();
    content::CrashTab(page);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !Requests::SurfacesOf(page).empty(); }));
    auto live = Requests::SurfacesOf(page);
    ASSERT_EQ(live.size(), 1u);
    auto* facts = std::get_if<surfaces::SadTabFacts>(&live.front().facts);
    ASSERT_TRUE(facts);
    crash_button_ = base::SysUTF8ToNSString(facts->button_label);
    crash_help_ = base::SysUTF8ToNSString(facts->link_text);
    Frames(600);
    // The toolbar also has a Reload. Require the button in this dialog.
    crash_scope_ = base::SysUTF8ToNSString(facts->message);
    ASSERT_TRUE(Find(Find(window_, crash_scope_), crash_button_));
    ASSERT_TRUE(Find(window_, crash_help_));
    EXPECT_FALSE(Find(second_, crash_help_));
    ASSERT_FALSE(facts->error_code.empty());
    EXPECT_FALSE(Find(window_, base::SysUTF8ToNSString(facts->error_code)));
  }
  void Reload() {
    auto* page = view_->EffectiveActiveWebContents();
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = crash_button_, .shot = @"reload", .navigates = true}));
    ASSERT_TRUE(content::WaitForLoadStop(page));
    EXPECT_EQ(page, view_->EffectiveActiveWebContents());
    EXPECT_FALSE(page->IsCrashed());
    EXPECT_EQ(page->GetLastCommittedURL(),
              embedded_test_server()->GetURL("/empty.html"));
    EXPECT_FALSE(Find(window_, crash_scope_));
    EXPECT_TRUE(Requests::SurfacesOf(page).empty());
    EXPECT_FALSE(Find(window_, crash_help_));
  }
  void Help() {
    auto* page = view_->EffectiveActiveWebContents();
    // The external destination resolves to loopback. Observe what the
    // action actually requested, independently of the failed load.
    struct Navigation : content::WebContentsObserver {
      explicit Navigation(content::WebContents* contents)
          : content::WebContentsObserver(contents) {}
      void DidStartNavigation(content::NavigationHandle* handle) override {
        if (handle->IsInPrimaryMainFrame())
          urls.push_back(handle->GetURL());
      }
      std::vector<GURL> urls;
    } navigation(page);
    ASSERT_NO_FATAL_FAILURE(
        Press({.label = crash_help_, .shot = @"help", .navigates = true}));
    EXPECT_EQ(page, view_->EffectiveActiveWebContents());
    EXPECT_TRUE(
        std::ranges::contains(navigation.urls, GURL(chrome::kCrashReasonURL)));
    EXPECT_TRUE(Requests::SurfacesOf(page).empty());
    EXPECT_FALSE(Find(window_, crash_help_));
  }

  using InstallFacts = surfaces::ExtensionInstallFacts;
  using InstallReply =
      base::test::TestFuture<ExtensionInstallPrompt::DoneCallbackPayload>;
  std::unique_ptr<InstallReply> reply_;
  scoped_refptr<const extensions::Extension> extension_;
  NSString* accept_ = nil;
  NSString* reject_ = nil;
  extensions::InstallTracker* Tracker() {
    return extensions::InstallTrackerFactory::GetForBrowserContext(
        browser()->GetProfile());
  }
  void ExtensionPrompt() {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    extension_ = extensions::ExtensionBuilder("Vault").Build();
    auto prompt = std::make_unique<extensions::InstallPromptData>(
        extensions::InstallPromptData::INSTALL_PROMPT);
    prompt->set_extension(extension_.get());
    auto* page = view_->EffectiveActiveWebContents();
    reply_ = std::make_unique<InstallReply>();
    ExtensionInstallPrompt::GetDefaultShowDialogCallback().Run(
        std::make_unique<ExtensionInstallPromptShowParams>(page),
        reply_->GetCallback(), std::move(prompt));
    auto live = Requests::SurfacesOf(page);
    ASSERT_EQ(live.size(), 1u);
    auto* facts = std::get_if<InstallFacts>(&live.front().facts);
    ASSERT_TRUE(facts);
    ASSERT_EQ(facts->phase, InstallFacts::Phase::kPrompt);
    accept_ = base::SysUTF8ToNSString(facts->accept_label);
    reject_ = base::SysUTF8ToNSString(facts->abort_label);
    Frames(650);
    ASSERT_TRUE(Find(window_, accept_));
    ASSERT_TRUE(Find(window_, reject_));
    EXPECT_FALSE(Find(second_, accept_));
    ASSERT_FALSE(reply_->IsReady());
  }
  void AcceptInstall() {
    Tracker()->AddActiveInstall(
        extensions::ActiveInstallData(extension_->id()));
    // The raised primary face has a 2.5-point drop shadow. Its shadow
    // moves with the face on press. Measure that larger painted shape
    // and keep the four-point spill guard outside it.
    NSRect button = [Find(window_, accept_) accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(button));
    NSRect face = NSInsetRect(button, -2.5, -2.5);
    ASSERT_NO_FATAL_FAILURE(Press({.label = accept_,
                                   .shot = @"install",
                                   .paint = face,
                                   .guard = NSInsetRect(face, -4, -4)}));
    ASSERT_TRUE(reply_->IsReady());
    auto result = reply_->Get().result;
    EXPECT_TRUE(
        result == ExtensionInstallPrompt::Result::ACCEPTED ||
        result ==
            ExtensionInstallPrompt::Result::ACCEPTED_WITH_WITHHELD_PERMISSIONS);
    EXPECT_FALSE(Find(window_, accept_));
  }
  void CancelInstall() {
    if (keyboard_) {
      ASSERT_TRUE(Controls().TabTo(reject_, nil));
      Controls().Key(ui::VKEY_ESCAPE);
      Frames();
      ASSERT_TRUE(reply_->IsReady());
      EXPECT_TRUE(
          Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
      ASSERT_NO_FATAL_FAILURE(ExtensionPrompt());
    }
    ASSERT_NO_FATAL_FAILURE(Press({reject_, @"cancel-install"}));
    ASSERT_TRUE(reply_->IsReady());
    EXPECT_EQ(reply_->Get().result,
              ExtensionInstallPrompt::Result::USER_CANCELED);
    EXPECT_TRUE(
        Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
    EXPECT_FALSE(Find(window_, accept_));
  }
  void Installing() {
    auto live = Requests::SurfacesOf(view_->EffectiveActiveWebContents());
    ASSERT_EQ(live.size(), 1u);
    EXPECT_EQ(std::get<InstallFacts>(live.front().facts).phase,
              InstallFacts::Phase::kInstalling);
    EXPECT_TRUE(Find(window_, @"Dismiss"));
  }
  void FailInstall() {
    Tracker()->OnInstallFailure(extension_->id());
    auto live = Requests::SurfacesOf(view_->EffectiveActiveWebContents());
    ASSERT_EQ(live.size(), 1u);
    EXPECT_EQ(std::get<InstallFacts>(live.front().facts).phase,
              InstallFacts::Phase::kFailed);
    Frames(600);
  }
  void DismissInstall() {
    ASSERT_NO_FATAL_FAILURE(Press({.label = @"Dismiss",
                                   .shot = @"dismiss-install",
                                   .ends_on_down = true}));
    EXPECT_TRUE(
        Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
    EXPECT_FALSE(Find(window_, @"Dismiss"));
    EXPECT_FALSE(Find(second_, @"Dismiss"));
  }

  // Install a disposable, local extension. The shortcut link must open
  // the right page in a new tab without replacing the requesting page.
  std::unique_ptr<extensions::TestExtensionDir> extension_dir_;
  void InstalledExtension() {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    auto* profile = browser()->GetProfile();
    if (!extension_dir_) {
      extension_dir_ = std::make_unique<extensions::TestExtensionDir>();
      // The PRE_ profile can retain the earlier extension's shortcut.
      // Give the second install a different accelerator.
      std::string manifest = R"({
        "name":"Vault","version":"1","manifest_version":3,"action":{},
        "commands":{"_execute_action":{"suggested_key":{"default":"Ctrl+Shift+9"}}}
      })";
      if (keyboard_)
        manifest[manifest.find('9')] = '8';
      extension_dir_->WriteManifest(manifest);
      extension_ = extensions::ChromeTestExtensionLoader(profile).LoadExtension(
          extension_dir_->UnpackedPath());
      ASSERT_TRUE(extension_);
    }
    extensions::TriggerPostInstallDialog(
        profile, extension_, SkBitmap(), base::BindLambdaForTesting([&] {
          return view_->EffectiveActiveWebContents();
        }));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(window_, @"Manage shortcuts") != nil; }));
    auto live = Requests::SurfacesOf(view_->EffectiveActiveWebContents());
    ASSERT_EQ(live.size(), 1u);
    ASSERT_EQ(std::get<InstallFacts>(live.front().facts).phase,
              InstallFacts::Phase::kInstalled);
    EXPECT_FALSE(Find(second_, @"Manage shortcuts"));
  }
  void OpenShortcuts() {
    auto* page = view_->EffectiveActiveWebContents();
    int count = host_->tab_strip_model()->count();
    ASSERT_NO_FATAL_FAILURE(Press({.label = @"Manage shortcuts",
                                   .shot = @"shortcuts",
                                   .feedback = Feedback::kUnderline,
                                   .cursor = NSCursor.pointingHandCursor,
                                   .ends_on_down = true}));
    EXPECT_TRUE(Requests::SurfacesOf(page).empty());
    EXPECT_EQ(host_->tab_strip_model()->count(), count + 1);
    ASSERT_NE(view_->EffectiveActiveWebContents(), page);
    // The WebUI redirects configureCommands to its canonical path.
    ASSERT_TRUE(content::WaitForLoadStop(view_->EffectiveActiveWebContents()));
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetVisibleURL(),
              GURL(chrome::kChromeUIExtensionsURL).Resolve("shortcuts"));
    EXPECT_FALSE(Find(second_, @"Manage shortcuts"));
  }

  void StartPlayback() {
    ASSERT_NO_FATAL_FAILURE(TestPage());
    ASSERT_TRUE(content::ExecJs(view_->EffectiveActiveWebContents(), R"JS(
      document.title = "Song";
      navigator.mediaSession.metadata = new MediaMetadata({title: "Song"});
      window.video = document.body.appendChild(document.createElement("video"));
      video.src = "/media/bigbuck.webm";
      video.loop = true;
      video.volume = 0.00001;
      video.play().then(() => true);
    )JS"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(window_, @"Pause") && Find(window_, @"Mute"); }));
  }
  void Player(NSString* label, NSString* next, const char* expected) {
    auto* page = view_->EffectiveActiveWebContents();
    auto* other = other_->EffectiveActiveWebContents();
    ASSERT_TRUE(Find(window_, label));
    ASSERT_NO_FATAL_FAILURE(Press({.label = label,
                                   .shot = @"player",
                                   .hover_ms = 350,
                                   .ends_on_down = true}));
    EXPECT_EQ(true, content::EvalJs(page, expected));
    EXPECT_FALSE(page->IsAudioMuted());
    EXPECT_TRUE(Find(window_, next));
    EXPECT_EQ(view_->EffectiveActiveWebContents(), page);
    EXPECT_EQ(other_->EffectiveActiveWebContents(), other);
  }
  void Mute() { Player(@"Mute", @"Unmute", "video.muted && !video.paused"); }
  void Unmute() { Player(@"Unmute", @"Mute", "!video.muted && !video.paused"); }
  void Pause() { Player(@"Pause", @"Play", "video.paused && !video.muted"); }
  void Play() { Player(@"Play", @"Pause", "!video.paused && !video.muted"); }

  NSString* file_label_ = nil;
  NSString* crash_scope_ = nil;
  NSString* crash_button_ = nil;
  NSString* crash_help_ = nil;
  std::unique_ptr<Request::MockPermissionRequestState> request_;

  void CheckUpdate(const char* phase, NSString* name) {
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
  }
  using Step = void (TangentRareStateTest::*)();
  void State(const char* phase,
             NSString* name,
             Step setup,
             std::initializer_list<Step> actions) {
    SCOPED_TRACE(base::SysNSStringToUTF8(name));
    ASSERT_NO_FATAL_FAILURE((this->*setup)());
    Frames(350);
    if (std::string_view(phase).find('.') == std::string_view::npos)
      ASSERT_NO_FATAL_FAILURE(CheckUpdate(phase, name));
    if (!keyboard_) {
      NSString* dir =
          NSProcessInfo.processInfo.environment[@"TANGENT_RARE_CAPTURE"];
      NSString* prefix = [dir
          stringByAppendingPathComponent:GetParam().light ? @"Light" : @"Dark"];
      if (welcome_) {
        ASSERT_TRUE(ChromeControl(welcome_.attachedSheet ?: welcome_, prefix)
                        .Save(name));
      } else if (window_.attachedSheet) {
        ASSERT_TRUE(ChromeControl(window_.attachedSheet, prefix).Save(name));
      } else {
        ASSERT_TRUE(ChromeControl(view_, prefix).Save(name));
      }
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
  NSWindow* welcome_ = nil;
  WelcomeAccountProbe* probe_ = nil;
  base::ScopedTempDir source_dir_;
  std::optional<base::ScopedPathOverride> home_;
  std::optional<import_test::SourceKeychain> keychain_;
  NSWindowLevel level_ = NSNormalWindowLevel;
  NSString* suite_ = nil;
  base::ScopedFD hint_turn_;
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
