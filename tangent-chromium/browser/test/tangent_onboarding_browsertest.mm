// Copyright 2026 The Tangent Authors

#import <AppKit/AppKit.h>

#include <memory>
#include <optional>
#include <string_view>
#include <utility>

#include "base/base_paths.h"
#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/single_thread_task_runner.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/test/scoped_command_line.h"
#include "base/test/scoped_path_override.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/app_controller_mac.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/chrome_browser_main.h"
#include "chrome/browser/chrome_browser_main_extra_parts.h"
#include "chrome/browser/first_run/first_run.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/chrome_switches.h"
#include "components/os_crypt/async/browser/keychain_key_provider.h"
#include "components/os_crypt/common/os_crypt_switches.h"
#include "components/prefs/pref_service.h"
#include "components/viz/common/frame_sinks/copy_output_result.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/content_switches.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "ui/base/clipboard/test/clipboard_test_util.h"
#include "ui/base/clipboard/test/test_clipboard.h"
#include "ui/base/ime/input_method.h"
#include "ui/base/ime/text_input_client.h"
#include "ui/views/widget/widget.h"
#include "crypto/apple/fake_keychain_v2.h"
#include "net/base/apple/url_conversions.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/import/tangent_onboarding_service.h"
#include "tangent/browser/safe_storage/safe_storage_guard.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/gfx/native_ui_types.h"

namespace tangent {
namespace {

int VisibleWelcomes() {
  int count = 0;
  for (NSWindow* window in NSApp.windows) {
    if (window.isVisible &&
        [window.title isEqualToString:@"Welcome to Tangent"])
      ++count;
  }
  return count;
}

class InstallTestProvider : public ChromeBrowserMainExtraParts {
 public:
  explicit InstallTestProvider(base::OnceClosure install)
      : install_(std::move(install)) {}
  void PostEarlyInitialization() override { std::move(install_).Run(); }

 private:
  base::OnceClosure install_;
};

class TangentOnboardingTest : public TangentBrowserTestBase {
 protected:
  explicit TangentOnboardingTest(OSStatus result = errSecItemNotFound) {
    keychain_.set_find_generic_result(result);
    set_open_about_blank_on_browser_launch(false);
  }

  void SetUpDefaultCommandLine(base::CommandLine* command_line) override {
    TangentBrowserTestBase::SetUpDefaultCommandLine(command_line);
    command_line->RemoveSwitch(::switches::kNoFirstRun);
  }

  // Chromium can have finished its first run without Tangent ever having
  // recorded completion. No saved window exists to restore.
  bool SetUpUserDataDirectory() override {
    base::FilePath dir;
    return TangentBrowserTestBase::SetUpUserDataDirectory() &&
           base::PathService::Get(chrome::DIR_USER_DATA, &dir) &&
           base::WriteFile(dir.Append(chrome::kFirstRunSentinel), "");
  }

  void CreatedBrowserMainParts(content::BrowserMainParts* parts) override {
    // Replace InProcessBrowserTest's SlowTestKeyProvider in the single extra
    // provider slot. The stock --use-mock-keychain provider always succeeds.
    static_cast<ChromeBrowserMainParts*>(parts)->AddParts(
        std::make_unique<InstallTestProvider>(
            base::BindLambdaForTesting([this] { InstallProvider(); })));
  }

  void InstallProvider() {
    ASSERT_TRUE(base::CommandLine::ForCurrentProcess()->HasSwitch(
        os_crypt::switches::kUseMockKeychain));
    safe_storage::ResetSafeStorageGuardForTesting(false);
    os_crypt_async::SetSafeStorageUnreadableHandler(base::BindLambdaForTesting(
        [this](OSStatus status, base::OnceClosure retry) {
          EXPECT_EQ(status, errSecItemNotFound);
          EXPECT_FALSE(retried_);
          retried_ = true;
          // Empty-session startup is in a nested restore loop waiting for
          // OSCrypt. The alert's answer must run before the test body.
          EXPECT_TRUE(GetAllBrowserWindowInterfaces().empty());
          base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
              FROM_HERE, base::BindOnce(
                             [](base::OnceClosure retry) {
                               safe_storage::GrantOneTimeStartOverForTesting();
                               std::move(retry).Run();
                             },
                             std::move(retry)));
        }));
    auto provider = os_crypt_async::KeychainKeyProvider::CreateForTesting(
        &keychain_, "onboarding");
    safe_storage::ConfigureForOnboarding(*provider);
    g_browser_process->set_additional_os_crypt_async_provider_for_test(
        1u, std::move(provider));
  }

  void TearDownOnMainThread() override {
    os_crypt_async::SetSafeStorageUnreadableHandler({});
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  void StartViewport() {
    ASSERT_TRUE(browser());
    auto* cmd = command_line_.emplace().GetProcessCommandLine();
    cmd->RemoveSwitch(::switches::kTestType);
    ASSERT_FALSE(cmd->HasSwitch(::switches::kNoFirstRun));
    auto* view = TangentBrowserView::ForBrowser(browser());
    ASSERT_TRUE(view);
    view->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view->has_gpui_bridge());
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(TangentWorkspaceService::GetInstance()->catalog_initialized());
    ASSERT_FALSE(TangentWorkspaceService::GetInstance()
                     ->catalog_authority_unestablished());
  }

  void ExpectOneWelcome() {
    EXPECT_EQ(BrowserInitState::From(browser())->creation_source(),
              BrowserInitState::CreationSource::kStartupCreator);
    EXPECT_EQ(VisibleWelcomes(), 1);
    EXPECT_FALSE(browser()
                     ->GetWindow()
                     ->GetNativeWindow()
                     .GetNativeNSWindow()
                     .isVisible);
    EXPECT_FALSE(IsOnboardingCompleted(g_browser_process->local_state()));
    auto* other = CreateBrowser(browser()->GetProfile());
    ASSERT_TRUE(other);
    EXPECT_EQ(BrowserInitState::From(other)->creation_source(),
              BrowserInitState::CreationSource::kUnknown);
    TangentBrowserView::ForBrowser(other)
        ->InitializeWorkspaceViewportForTesting();
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(VisibleWelcomes(), 1);
    EXPECT_TRUE(
        other->GetWindow()->GetNativeWindow().GetNativeNSWindow().isVisible);
  }

  crypto::apple::FakeKeychainV2 keychain_{"test-access-group"};
  bool retried_ = false;
  std::optional<base::test::ScopedCommandLine> command_line_;
};

IN_PROC_BROWSER_TEST_F(TangentOnboardingTest,
                       StartOverPresentsOnStartupWindow) {
  ASSERT_FALSE(first_run::IsChromeFirstRun());
  ASSERT_TRUE(retried_);
  ASSERT_TRUE(keychain_.called_add_generic());
  EXPECT_FALSE(safe_storage::IsKeyCreationAllowedForTesting());
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  EXPECT_TRUE(ShouldPresentOnboarding(g_browser_process->local_state(),
                                      *base::CommandLine::ForCurrentProcess()));
  ExpectOneWelcome();
}

class TangentOnboardingCompletedTest : public TangentOnboardingTest {
 public:
  void SetUpLocalStatePrefService(PrefService* local_state) override {
    TangentOnboardingTest::SetUpLocalStatePrefService(local_state);
    MarkOnboardingCompleted(local_state, /*skipped=*/false);
  }
};

IN_PROC_BROWSER_TEST_F(TangentOnboardingCompletedTest,
                       CompletedBeforeStartOver) {
  ASSERT_FALSE(first_run::IsChromeFirstRun());
  ASSERT_TRUE(retried_);
  ASSERT_TRUE(keychain_.called_add_generic());
  ASSERT_TRUE(IsOnboardingCompleted(g_browser_process->local_state()));
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  EXPECT_EQ(VisibleWelcomes(), 0);
}

class TangentOnboardingReadyTest : public TangentOnboardingTest {
 public:
  TangentOnboardingReadyTest() : TangentOnboardingTest(noErr) {}
  bool SetUpUserDataDirectory() override {
    return TangentBrowserTestBase::SetUpUserDataDirectory();
  }

  // scripts/test-onboarding-sync.mjs supplies a disposable loopback worker,
  // mail and a gate that observes contact before any bytes are forwarded.
  void SyncJourney(std::string_view scenario) {
    using control_test::ChromeControl;
    using control_test::Find;
    using control_test::Frames;
    const auto* command = base::CommandLine::ForCurrentProcess();
    ASSERT_TRUE(command->HasSwitch("tangent-sync-lab"));
    const auto dir = command->GetSwitchValuePath("tangent-sync-test-dir");
    ASSERT_TRUE(dir.IsAbsolute());
    auto email = base::SysUTF8ToNSString(
        command->GetSwitchValueASCII("tangent-sync-email"));
    ASSERT_TRUE([email hasSuffix:@"@example.test"]);
    bool light =
        command->GetSwitchValueASCII("tangent-sync-appearance") == "Light";
    base::ScopedPathOverride home(base::DIR_HOME);
    ASSERT_NO_FATAL_FAILURE(StartViewport());
    ASSERT_EQ(gpui_bridge_internal::g_api.account_service(), 2u);
    auto* view = TangentBrowserView::ForBrowser(browser());
    auto* host = gpui_bridge_internal::HostViewFor(view->gpui_handle());
    NSWindow* panel = host.welcomePanel;
    ASSERT_TRUE(panel);
    NSWindow* owner =
        browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow();
    panel.appearance =
        [NSAppearance appearanceNamed:light ? NSAppearanceNameAqua
                                            : NSAppearanceNameDarkAqua];
    [panel makeKeyWindow];
    NSString* prefix = base::SysUTF8ToNSString(dir.AppendASCII("Sync").value());
    auto welcome = ChromeControl::Welcome(view, panel, prefix);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(panel, @"Mute sound") != nil; }));
    Frames(500);
    welcome.Key(ui::VKEY_RETURN);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(panel, @"Start fresh") != nil; }));
    Frames(450);
    ASSERT_TRUE(welcome.TabTo(@"Start fresh", nil));
    welcome.Key(ui::VKEY_RETURN);
    Frames(500);
    welcome.Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_TRUE(Find(panel, @"Pine"));
    ASSERT_TRUE(account::CanOfferSignIn());
    if (light) {
      ASSERT_TRUE(welcome.TabTo(@"Linen", nil));
      welcome.Key(ui::VKEY_SPACE);
      ASSERT_TRUE(welcome.TabTo(@"Continue", nil));
    }
    welcome.Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_TRUE(Find(panel, @"Not now"));
    NSBitmapImageRep* offer = welcome.Save(@"offer");
    ASSERT_TRUE(offer);
    // Linen colors the space, never the sky. Sample the clear left margin
    // and the white fill well away from the Sign in label and corners.
    auto brightness = [&](NSPoint point) {
      CGFloat scale = offer.pixelsWide / NSWidth(panel.frame);
      NSColor* color =
          [offer colorAtX:(point.x - NSMinX(panel.frame)) * scale
                        y:(NSMaxY(panel.frame) - point.y) * scale];
      return [color colorUsingColorSpace:NSColorSpace.sRGBColorSpace].brightnessComponent;
    };
    NSRect sky = [panel convertRectToScreen:host.frame];
    EXPECT_LT(brightness(NSMakePoint(NSMinX(sky) + 16, NSMidY(sky))), 0.32);
    NSRect sign_in = [Find(panel, @"Sign in") accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(sign_in));
    EXPECT_GT(brightness(NSMakePoint(NSMinX(sign_in) + 19, NSMidY(sign_in))), 0.8);
    auto contacted = [&] {
      base::ScopedAllowBlockingForTesting allow;
      return base::PathExists(dir.AppendASCII("contacted"));
    };
    auto mark = [&](const char* name) {
      base::ScopedAllowBlockingForTesting allow;
      ASSERT_TRUE(base::WriteFile(dir.AppendASCII(name), ""));
    };
    ASSERT_FALSE(contacted());
    const bool decline = scenario == "decline";
    const bool create = scenario == "create";
    const bool leave = scenario == "leave";
    const bool failure = scenario == "wrong" || scenario == "offline";
    const bool success = !leave && !decline;
    const bool settings = command->HasSwitch("tangent-sync-settings");
    const bool inbox = command->HasSwitch("tangent-sync-inbox");
    id account_owner = nil;
    if (decline) {
      // Exercise both shortcuts with a live service. Neither exit should
      // leave a network request, a new preference or an account draft.
      for (bool escape : {false, true}) {
        if (escape) {
          welcome.Key(ui::VKEY_ESCAPE);
        } else {
          ASSERT_NO_FATAL_FAILURE(welcome.Click({@"Skip setup", nil}));
        }
        Frames(450);
        ASSERT_TRUE(Find(panel, @"Open a tab"));
        EXPECT_FALSE(panel.attachedSheet);
        EXPECT_FALSE(contacted());
        EXPECT_FALSE(IsOnboardingCompleted(g_browser_process->local_state()));
        ASSERT_TRUE(welcome.TabTo(@"Back", nil));
        welcome.Key(ui::VKEY_SPACE);
        Frames(450);
        ASSERT_TRUE(Find(panel, @"Not now"));
      }
    }
    auto finish = [&] {
      ASSERT_TRUE(welcome.Save(@"home"));
      ASSERT_TRUE(welcome.TabTo(@"Open a tab", nil));
      welcome.Key(ui::VKEY_RETURN);
      Frames(600);
      ASSERT_TRUE(IsOnboardingCompleted(g_browser_process->local_state()));
      EXPECT_FALSE(
          g_browser_process->local_state()->GetBoolean(kOnboardingSkippedPref));
      ASSERT_FALSE(host.welcomePanel);
      EXPECT_TRUE(owner.visible);
      ASSERT_FALSE(owner.attachedSheet);
    };
    auto openSettings = [&] {
      view->OnGpuiEvent(
          R"({"type":"browser_setting_action","key":"tangent_account","value":""})");
      Frames(500);
    };
    if (!decline) {
      NSWindow* parent = settings ? owner : panel;
      if (settings) {
        ASSERT_NO_FATAL_FAILURE(welcome.Click({@"Not now", nil}));
        ASSERT_NO_FATAL_FAILURE(finish());
        if (inbox) {
          ASSERT_TRUE(view->HandleBrowserCommand(IDC_OPTIONS));
          Frames(750);
          ChromeControl settings_ui(view, prefix);
          ASSERT_TRUE(settings_ui.Save(@"settings"));
          ASSERT_NO_FATAL_FAILURE(settings_ui.Click({
              .label = @"Tangent Account", .shot = nil,
              .cursor = NSCursor.pointingHandCursor}));
          Frames(500);
        } else {
          openSettings();
        }
      } else {
        ASSERT_NO_FATAL_FAILURE(welcome.Click({@"Sign in", @"offer-button"}));
        ASSERT_FALSE(owner.attachedSheet);
      }
      NSWindow* sheet = parent.attachedSheet;
      ASSERT_TRUE(sheet && sheet.sheetParent == parent);
      sheet.appearance = panel.appearance;
      [sheet makeKeyWindow];
      account_owner = [sheet valueForKey:@"actions"];
      ASSERT_TRUE([[account_owner valueForKey:@"lab"] boolValue]);
      ChromeControl form(sheet, prefix);
      auto fill = [&](NSString* key, NSString* value) {
        NSTextField* box = [sheet valueForKey:key];
        ASSERT_TRUE(box && box.enabled);
        ASSERT_TRUE([sheet makeFirstResponder:box]);
        // Paste into the real field editor from a private pasteboard.
        NSPasteboard* board = [NSPasteboard pasteboardWithUniqueName];
        ASSERT_TRUE([board setString:value forType:NSPasteboardTypeString]);
        NSTextView* editor = (NSTextView*)box.currentEditor;
        [editor selectAll:nil];
        ASSERT_TRUE([editor readSelectionFromPasteboard:board]);
        [board releaseGlobally];
        ASSERT_TRUE([box.stringValue isEqual:value]);
      };
      auto offline = [&] {
        mark("offline");
        Frames(250);  // Allow the local gate to drop pooled connections.
      };
      auto online = [&] {
        base::ScopedAllowBlockingForTesting allow;
        ASSERT_TRUE(base::DeleteFile(dir.AppendASCII("offline")));
      };
      auto refused = [&](NSString* action, NSString* message, NSString* shot) {
        ASSERT_TRUE(base::test::RunUntil([&] {
          NSTextField* error = [sheet valueForKey:@"error"];
          return error.stringValue.length != 0;
        }));
        NSTextField* error = [sheet valueForKey:@"error"];
        NSTextField* field = [sheet valueForKey:@"first"];
        NSButton* button = [sheet valueForKey:@"primary"];
        ASSERT_TRUE([error.stringValue isEqual:message])
            << base::SysNSStringToUTF8(error.stringValue);
        ASSERT_TRUE([button.title isEqual:action]) << base::SysNSStringToUTF8(button.title);
        EXPECT_TRUE(button.enabled && field.enabled && field.currentEditor);
        EXPECT_TRUE([[sheet valueForKey:@"email"] isEqual:email]);
        NSString* expected = [action isEqual:@"Create account"] ? email : @"";
        EXPECT_TRUE([field.stringValue isEqual:expected]);
        EXPECT_FALSE([account_owner valueForKey:@"record"][@"session"]);
        Frames(250);
        ASSERT_TRUE(form.Save(shot));
      };
      NSString* unavailable = @"The server is unavailable. Try again later.";
      NSString* incorrect = @"Check the password or code and try again.";
      ASSERT_NO_FATAL_FAILURE(fill(@"first", email));
      ASSERT_FALSE(contacted());
      NSString* password = @"a long synthetic test passphrase";
      if (create) {
        offline();
        ASSERT_NO_FATAL_FAILURE(form.Click({@"Create account", nil}));
        ASSERT_NO_FATAL_FAILURE(refused(@"Create account", unavailable, @"email-error"));
        ASSERT_NO_FATAL_FAILURE(online());
        form.Key(ui::VKEY_RETURN);
      } else {
        ASSERT_NO_FATAL_FAILURE(
            form.Click({.label = @"Sign in instead",
                        .shot = @"existing",
                        .cursor = settings ? NSCursor.arrowCursor
                                           : NSCursor.pointingHandCursor}));
        ASSERT_TRUE([sheet.title isEqual:@"Sign in"]);
        form.Key(ui::VKEY_RETURN);
        Frames(500);
        ASSERT_FALSE(contacted());
        ASSERT_NO_FATAL_FAILURE(fill(
            @"first", scenario == "wrong" ? @"incorrect password" : password));
        ASSERT_FALSE(contacted());
        if (leave)
          mark("hold");
        if (scenario == "offline")
          offline();
        ASSERT_NO_FATAL_FAILURE(form.Click({@"Sign in", @"submit"}));
      }
      ASSERT_TRUE(base::test::RunUntil(contacted));
      if (leave) {
        ASSERT_TRUE(form.Save(@"pending"));
        ASSERT_FALSE([account_owner valueForKey:@"record"][@"session"]);
        ASSERT_NO_FATAL_FAILURE(form.Click({@"Close", nil}));
      } else {
        if (failure) {
          bool wrong = scenario == "wrong";
          ASSERT_NO_FATAL_FAILURE(refused(@"Sign in", wrong ? incorrect : unavailable, @"error"));
          if (wrong) {
            ASSERT_NO_FATAL_FAILURE(fill(@"first", @"still incorrect"));
            form.Key(ui::VKEY_RETURN);
            ASSERT_NO_FATAL_FAILURE(refused(@"Sign in", incorrect, @"second-error"));
          } else {
            ASSERT_NO_FATAL_FAILURE(online());
          }
          ASSERT_NO_FATAL_FAILURE(fill(@"first", password));
          form.Key(ui::VKEY_RETURN);
        }
        ASSERT_TRUE(base::test::RunUntil(
            [&] { return [sheet.title isEqual:@"Check your email"] == YES; }));
        mark("mail");
        std::string digits;
        ASSERT_TRUE(base::test::RunUntil([&] {
          base::ScopedAllowBlockingForTesting allow;
          return base::ReadFileToString(dir.AppendASCII("digits"), &digits) &&
                 digits.size() == 6;
        }));
        if (scenario == "offline") {
          offline();
          ASSERT_NO_FATAL_FAILURE(fill(@"first", base::SysUTF8ToNSString(digits)));
          form.Key(ui::VKEY_RETURN);
          ASSERT_NO_FATAL_FAILURE(refused(@"Continue", unavailable, @"code-error"));
          ASSERT_NO_FATAL_FAILURE(online());
        }
        if (inbox && scenario == "login") {
          // A wrong code keeps the same verification and clears only the
          // editor. Then let a real code expire on the local server's clock.
          std::string wrong = digits;
          wrong[0] = wrong[0] == '0' ? '1' : '0';
          ASSERT_NO_FATAL_FAILURE(fill(@"first", base::SysUTF8ToNSString(wrong)));
          ASSERT_NO_FATAL_FAILURE(form.Click({
              .label = @"Continue", .shot = @"verify",
              .cursor = NSCursor.pointingHandCursor}));
          ASSERT_NO_FATAL_FAILURE(refused(@"Continue", incorrect, @"wrong-code"));
          mark("expire");
          ASSERT_TRUE(base::test::RunUntil([&] {
            base::ScopedAllowBlockingForTesting allow;
            return !base::PathExists(dir.AppendASCII("expire"));
          }));
          ASSERT_NO_FATAL_FAILURE(fill(@"first", base::SysUTF8ToNSString(digits)));
          form.Key(ui::VKEY_RETURN);
          ASSERT_NO_FATAL_FAILURE(refused(@"Continue", incorrect, @"expired"));
          ASSERT_NO_FATAL_FAILURE(form.Click({
              .label = @"Change email or resend", .shot = nil,
              .cursor = NSCursor.pointingHandCursor}));
          EXPECT_TRUE([[[sheet valueForKey:@"first"] stringValue] isEqual:email]);
          EXPECT_FALSE([sheet valueForKey:@"password"]);
          ASSERT_NO_FATAL_FAILURE(form.Click({
              .label = @"Sign in instead", .shot = nil,
              .cursor = settings ? NSCursor.arrowCursor : NSCursor.pointingHandCursor}));
          ASSERT_NO_FATAL_FAILURE(fill(@"first", password));
          form.Key(ui::VKEY_RETURN);
          ASSERT_TRUE(base::test::RunUntil(
              [&] { return [sheet.title isEqual:@"Check your email"] == YES; }));
          mark("mail");
          ASSERT_TRUE(base::test::RunUntil([&] {
            base::ScopedAllowBlockingForTesting allow;
            return !base::PathExists(dir.AppendASCII("mail")) &&
                   base::ReadFileToString(dir.AppendASCII("digits"), &digits) &&
                   digits.size() == 6;
          }));
        }
        if (inbox) {
          ASSERT_TRUE(form.Save(@"code"));
          ASSERT_TRUE(sheet.isVisible && parent.attachedSheet == sheet);
          EXPECT_EQ(bool(owner.visible), settings);
          EXPECT_FALSE([account_owner valueForKey:@"record"][@"session"]);
          ASSERT_NO_FATAL_FAILURE(fill(@"first", @"12"));
          if (scenario == "close") {
            for (bool hide : {false, true}) {
              if (hide) {
                ASSERT_TRUE(form.TabTo(@"Hide sign-in code", nil));
                form.Key(ui::VKEY_SPACE);
              } else {
                ASSERT_NO_FATAL_FAILURE(form.Click({
                    .label = @"Show sign-in code", .shot = nil,
                    .cursor = NSCursor.pointingHandCursor}));
              }
              NSTextField* field = [sheet valueForKey:@"first"];
              EXPECT_EQ(bool([field isKindOfClass:NSSecureTextField.class]), hide);
              EXPECT_TRUE([field.stringValue isEqual:@"12"]);
              EXPECT_TRUE(field.currentEditor);
              EXPECT_TRUE(Find(sheet, @"Browse for code"));
            }
            // Dismissal, unlike browsing, ends the local draft.
            if (light) {
              form.Key(ui::VKEY_ESCAPE);
            } else {
              ASSERT_NO_FATAL_FAILURE(form.Click({
                  .label = @"Close", .shot = nil,
                  .cursor = NSCursor.pointingHandCursor}));
            }
            ASSERT_TRUE(base::test::RunUntil([&] {
              return !parent.attachedSheet && account::CanOfferSignIn();
            }));
            EXPECT_FALSE([account_owner valueForKey:@"record"][@"session"]);
            EXPECT_FALSE([sheet valueForKey:@"password"]);
            EXPECT_FALSE([sheet valueForKey:@"code"]);
            EXPECT_FALSE([[[sheet valueForKey:@"first"] stringValue] length]);
            EXPECT_EQ(IsOnboardingCompleted(g_browser_process->local_state()), settings);
            if (!settings)
              EXPECT_TRUE(Find(panel, @"Not now"));
            return;
          }
          auto* sibling = CreateBrowser(browser()->GetProfile());
          TangentBrowserView::ForBrowser(sibling)
              ->InitializeWorkspaceViewportForTesting();
          NSWindow* second =
              sibling->GetWindow()->GetNativeWindow().GetNativeNSWindow();
          [second makeKeyAndOrderFront:nil];
          Frames(300);
          EXPECT_TRUE(second.visible && !second.attachedSheet);
          EXPECT_EQ(parent.attachedSheet, sheet);
          [sheet makeKeyAndOrderFront:nil];
          Frames(300);
          NSTextField* code = [sheet valueForKey:@"first"];
          EXPECT_TRUE([code.stringValue isEqual:@"12"]);
          ASSERT_TRUE(Find(sheet, @"Browse for code"));
          if (light) {
            ASSERT_TRUE(form.TabTo(@"Browse for code", nil));
            form.Key(ui::VKEY_SPACE);
          } else {
            ASSERT_NO_FATAL_FAILURE(form.Click({
                .label = @"Browse for code", .shot = @"browse",
                .feedback = control_test::Feedback::kUnderline,
                .cursor = NSCursor.pointingHandCursor}));
          }
          Frames(650);
          ASSERT_TRUE(owner.visible);
          ASSERT_FALSE(owner.attachedSheet);
          ASSERT_FALSE(panel.visible);
          ASSERT_FALSE(sheet.visible);
          ASSERT_EQ(host.window, owner);
          if (light && scenario == "quit") {
            // Re-expose the host after Metal had to skip a drawable. Its
            // frame clock can remain active throughout in browser tests.
            [owner orderOut:nil];
            Frames(300);
          }
          [owner makeKeyAndOrderFront:nil];
          ChromeControl chrome(view, prefix);
          ASSERT_TRUE(base::test::RunUntil([&] {
            return Find(owner, @"Enter sign-in code") != nil;
          }));
          ASSERT_TRUE(chrome.Save(@"browsing"));
          EXPECT_FALSE(Find(second, @"Enter sign-in code"));
          EXPECT_FALSE(second.attachedSheet);
          EXPECT_FALSE(account::CanOfferSignIn());
          if (scenario == "quit") {
            if (light) {
              // Leave the draft live for normal browser shutdown. The next
              // process uses this same user data directory.
              EXPECT_EQ(IsOnboardingCompleted(g_browser_process->local_state()), settings);
              return;
            }
            // Close the owning browser while the code is set aside. A second
            // window stays open to witness the coordinator after teardown.
            CloseBrowserSynchronously(browser());
            ASSERT_TRUE(base::test::RunUntil([] { return account::CanOfferSignIn(); }));
            EXPECT_FALSE([account_owner valueForKey:@"record"][@"session"]);
            EXPECT_FALSE([sheet valueForKey:@"password"]);
            EXPECT_FALSE([[[sheet valueForKey:@"first"] stringValue] length]);
            EXPECT_TRUE(second.visible && !second.attachedSheet);
            EXPECT_FALSE(Find(second, @"Enter sign-in code"));
            EXPECT_EQ(IsOnboardingCompleted(g_browser_process->local_state()), settings);
            return;
          }
          EXPECT_EQ(IsOnboardingCompleted(g_browser_process->local_state()), settings);
          ASSERT_TRUE(view->HandleBrowserCommand(IDC_NEW_TAB));
          Frames(500);
          auto* input = view->GetWidget()->GetInputMethod();
          ASSERT_TRUE(base::test::RunUntil([&] {
            auto* client = input->GetTextInputClient();
            return client && client->GetTextInputType() != ui::TEXT_INPUT_TYPE_NONE;
          }));
          GURL url(command->GetSwitchValueASCII("tangent-sync-inbox"));
          ASSERT_EQ(url.host(), "127.0.0.1");
          input->GetTextInputClient()->InsertText(
              base::UTF8ToUTF16(url.spec()),
              ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
          Frames(500);
          chrome.Key(ui::VKEY_RETURN);
          auto* service = TangentWorkspaceService::GetInstance();
          ASSERT_TRUE(base::test::RunUntil([&] {
            auto* page = service->DisplayedContents(view->viewport_id());
            return page && page->GetLastCommittedURL() == url && !page->IsLoading();
          }));
          auto* page = service->DisplayedContents(view->viewport_id());
          ASSERT_TRUE(content::ExecJs(page, R"(
            const range = document.createRange();
            range.selectNodeContents(document.querySelector("code"));
            getSelection().removeAllRanges();
            getSelection().addRange(range);
          )"));
          // Exercise the renderer's Copy, but never touch a person's clipboard.
          auto original = ui::Clipboard::TakeForCurrentThread();
          auto* board = ui::TestClipboard::CreateForCurrentThread();
          page->Copy();
          std::u16string copied;
          bool read = base::test::RunUntil([&] {
            copied = ui::clipboard_test_util::ReadText(
                board, ui::ClipboardBuffer::kCopyPaste, nullptr);
            return !copied.empty();
          });
          ui::Clipboard::DestroyClipboardForCurrentThread();
          if (original)
            ui::Clipboard::SetClipboardForCurrentThread(std::move(original));
          ASSERT_TRUE(read);
          ASSERT_EQ(copied, base::UTF8ToUTF16(digits.substr(0, 3) +
                                              (light ? " " : "-") + digits.substr(3)));
          Frames(500);
          // The WindowServer capture can omit Chromium's remote layer.
          // Check that the inbox actually painted text above the fold.
          auto* renderer = page->GetRenderWidgetHostView();
          ASSERT_TRUE(renderer && renderer->IsShowing());
          base::test::TestFuture<content::CopyFromSurfaceResult> picture;
          renderer->CopyFromSurface(
              gfx::Rect(), gfx::Size(), base::Seconds(2),
              base::BindPostTaskToCurrentDefault(
                  picture.GetCallback<const content::CopyFromSurfaceResult&>()));
          const auto& result = picture.Get();
          ASSERT_TRUE(result.has_value());
          const SkBitmap& bitmap = result->bitmap;
          ASSERT_FALSE(bitmap.drawsNothing());
          int ink = 0;
          for (int y = 0; y < bitmap.height() / 2; ++y) {
            for (int x = 0; x < bitmap.width(); ++x) {
              if (SkColorGetR(bitmap.getColor(x, y)) < 128)
                ++ink;
            }
          }
          EXPECT_GT(ink, 100);
          const NSRect original_frame = owner.frame;
          [owner setContentSize:NSMakeSize(600, 400)];
          Frames(500);
          NSRect resume = [Find(owner, @"Enter sign-in code") accessibilityFrame];
          ASSERT_FALSE(NSIsEmptyRect(resume));
          EXPECT_TRUE(NSContainsRect(owner.frame, resume));
          ASSERT_TRUE(chrome.Save(@"narrow"));
          [owner setFrame:original_frame display:YES];
          Frames(500);
          ASSERT_TRUE(chrome.Save(@"inbox"));
          if (light && !create) {
            ASSERT_TRUE(chrome.TabTo(@"Enter sign-in code", @"return"));
            chrome.Key(ui::VKEY_RETURN);
          } else {
            ASSERT_NO_FATAL_FAILURE(chrome.Click({
                .label = @"Enter sign-in code", .shot = @"resume",
                .cursor = NSCursor.pointingHandCursor}));
          }
          ASSERT_TRUE(base::test::RunUntil([&] {
            return parent.attachedSheet == sheet && code.currentEditor;
          }));
          if (light && !create) {
            // Settings loses its Views focus. The welcome can already have
            // reclaimed its own key host. A blurred chrome pane must never
            // leave an input client behind with no focused view.
            EXPECT_FALSE(view->chrome_pane()->HasFocus());
            if (input->GetTextInputClient()) {
              EXPECT_FALSE(settings);
              EXPECT_TRUE(view->gpui_host()->HasFocus());
            }
          }
          EXPECT_EQ([sheet valueForKey:@"first"], code);
          EXPECT_TRUE([code.stringValue isEqual:@"12"]);
          EXPECT_TRUE([[sheet valueForKey:@"email"] isEqual:email]);
          EXPECT_TRUE(second.visible && !second.attachedSheet);
          EXPECT_FALSE([account_owner valueForKey:@"record"][@"session"]);
          ASSERT_NO_FATAL_FAILURE(fill(@"first", base::SysUTF16ToNSString(copied)));
        } else {
          ASSERT_NO_FATAL_FAILURE(fill(@"first", base::SysUTF8ToNSString(digits)));
        }
        form.Key(ui::VKEY_RETURN);
        Frames(450);
        if (create) {
          ASSERT_TRUE([sheet.title isEqual:@"Create a password"]);
          ASSERT_NO_FATAL_FAILURE(fill(@"first", password));
          ASSERT_NO_FATAL_FAILURE(fill(@"confirm", password));
          offline();
          ASSERT_NO_FATAL_FAILURE(form.Click({@"Turn on sync", nil}));
          ASSERT_NO_FATAL_FAILURE(refused(@"Turn on sync", unavailable, @"create-error"));
          ASSERT_NO_FATAL_FAILURE(online());
          ASSERT_NO_FATAL_FAILURE(fill(@"first", password));
          ASSERT_NO_FATAL_FAILURE(fill(@"confirm", password));
          form.Key(ui::VKEY_RETURN);
          ASSERT_TRUE(base::test::RunUntil([&] {
            return [sheet.title isEqual:@"Save your recovery key"] == YES;
          }));
        }
        ASSERT_TRUE(base::test::RunUntil([&] {
          return [[account_owner valueForKey:@"status"] isEqual:@"Connected"] ==
                 YES;
        }));
        ASSERT_TRUE([account_owner valueForKey:@"record"][@"session"]);
        form.Key(ui::VKEY_ESCAPE);
      }
      ASSERT_TRUE(base::test::RunUntil([&] { return !parent.attachedSheet; }));
      [parent makeKeyWindow];
      Frames(500);
    }
    if (decline) {
      ASSERT_TRUE(Find(panel, @"Not now"));
      ASSERT_NO_FATAL_FAILURE(welcome.Click({@"Not now", nil}));
    }
    if (!settings)
      ASSERT_TRUE(Find(panel, @"Open a tab"));
    if (success && !settings) {
      ASSERT_TRUE(welcome.TabTo(@"Back", nil));
      welcome.Key(ui::VKEY_SPACE);
      Frames(500);
      ASSERT_TRUE(Find(panel, @"Pine"));
      ASSERT_FALSE(Find(panel, @"Not now"));
      ASSERT_TRUE(welcome.TabTo(@"Continue", nil));
      welcome.Key(ui::VKEY_RETURN);
      Frames(450);
      ASSERT_TRUE(Find(panel, @"Open a tab"));
      ASSERT_FALSE(Find(panel, @"Not now"));
      EXPECT_TRUE([account_owner valueForKey:@"record"][@"session"]);
    }
    if (!settings)
      ASSERT_NO_FATAL_FAILURE(finish());
    if (leave) {
      // The first response is withheld until the browser is usable. A new
      // device needs a code, so this abandoned login cannot commit a session.
      base::ScopedAllowBlockingForTesting allow;
      ASSERT_TRUE(base::DeleteFile(dir.AppendASCII("hold")));
    }
    if (!success)
      ASSERT_TRUE(
          base::test::RunUntil([] { return account::CanOfferSignIn(); }));
    if (decline)
      EXPECT_FALSE(contacted());
    openSettings();
    NSWindow* later = owner.attachedSheet;
    ASSERT_TRUE(later);
    later.appearance = panel.appearance;
    id current = [later valueForKey:@"actions"];
    if (account_owner)
      EXPECT_EQ(current, account_owner);
    EXPECT_EQ([current valueForKey:@"record"][@"session"] != nil, success);
    EXPECT_TRUE(
        Find(later, success ? @"Sign out of this Mac" : @"Sign in instead"));
    if (decline)
      EXPECT_FALSE(contacted());
    Frames(300);
    ASSERT_TRUE(ChromeControl(later, prefix).Save(@"later"));
    [later makeKeyWindow];
    ChromeControl(later, nil).Key(ui::VKEY_ESCAPE);
    Frames(400);
    EXPECT_FALSE(owner.attachedSheet);
  }
};

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncCreate) {
  SyncJourney("create");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncClose) {
  SyncJourney("close");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_PRE_SyncQuit) {
  SyncJourney("quit");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncQuit) {
  const auto* cmd = base::CommandLine::ForCurrentProcess();
  ASSERT_TRUE(cmd->HasSwitch("tangent-sync-lab"));
  const bool settings = cmd->HasSwitch("tangent-sync-settings");
  base::ScopedPathOverride home(base::DIR_HOME);
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  EXPECT_EQ(IsOnboardingCompleted(g_browser_process->local_state()), settings);
  ASSERT_TRUE(base::test::RunUntil([] { return account::CanOfferSignIn(); }));
  auto* view = TangentBrowserView::ForBrowser(browser());
  auto* host = gpui_bridge_internal::HostViewFor(view->gpui_handle());
  EXPECT_EQ(VisibleWelcomes(), settings ? 0 : 1);
  EXPECT_FALSE(host.window.attachedSheet);
  EXPECT_FALSE(control_test::Find(host.window, @"Enter sign-in code"));
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncWrong) {
  SyncJourney("wrong");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncOffline) {
  SyncJourney("offline");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncLeave) {
  SyncJourney("leave");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncSignIn) {
  SyncJourney("login");
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, DISABLED_SyncDecline) {
  SyncJourney("decline");
}

// Measures the setup pages' frames; see tangent_frame_rate_browsertest.mm.
IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, MANUAL_FrameRate) {
  using control_test::ChromeControl;
  using control_test::Frames;
  base::ScopedPathOverride home(base::DIR_HOME);
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  auto* view = TangentBrowserView::ForBrowser(browser());
  NSWindow* panel =
      gpui_bridge_internal::HostViewFor(view->gpui_handle()).welcomePanel;
  ASSERT_TRUE(panel);
  [panel makeKeyWindow];
  auto welcome = ChromeControl::Welcome(view, panel);
  auto span = [&](const char* name, int ms, base::FunctionRef<void()> work) {
    LOG(INFO) << "FrameSpan begin=" << name << " page=setup t="
              << base::NumberToString(CACurrentMediaTime());
    work();
    Frames(ms);
    LOG(INFO) << "FrameSpan end=" << name
              << " t=" << base::NumberToString(CACurrentMediaTime());
  };
  span("setup.arrive", 3000, [] {});
  span("setup.welcome", 1500, [] {});
  span("setup.next", 1200, [&] { welcome.Key(ui::VKEY_RETURN); });
  span("setup.import", 1000, [] {});
  // Reading the labels turns accessibility on, so this comes after the pages
  // that need none.
  ASSERT_TRUE(welcome.TabTo(@"Start fresh", nil));
  span("setup.fresh", 1200, [&] { welcome.Key(ui::VKEY_RETURN); });
  span("setup.favorites", 1000, [] {});
  span("setup.next", 1200, [&] { welcome.Key(ui::VKEY_RETURN); });
  span("setup.colour", 1000, [] {});
}

// Closing setup is not declining sync or completing onboarding. Exercise
// shutdown with a live sibling as well as relaunch with the same Local State.
IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, PRE_InterruptedSync) {
  using control_test::ChromeControl;
  using control_test::Find;
  using control_test::Frames;
  base::ScopedPathOverride home(base::DIR_HOME);
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  auto* view = TangentBrowserView::ForBrowser(browser());
  auto* host = gpui_bridge_internal::HostViewFor(view->gpui_handle());
  NSWindow* panel = host.welcomePanel;
  ASSERT_TRUE(panel);
  [panel makeKeyWindow];
  {
    auto keys = ChromeControl::Welcome(view, panel);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(panel, @"Mute sound") != nil; }));
    keys.Key(ui::VKEY_RETURN);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(panel, @"Start fresh") != nil; }));
    Frames(500);
    ASSERT_TRUE(keys.TabTo(@"Start fresh", nil));
    keys.Key(ui::VKEY_RETURN);
    Frames(500);
    keys.Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_TRUE(Find(panel, @"Pine"));
    gpui_bridge_internal::g_api.window_onboarding_update(
        host.tangentHandle, R"({"kind":"account","available":true})");
    Frames(300);
    keys.Key(ui::VKEY_RETURN);
    Frames(500);
    ASSERT_TRUE(Find(panel, @"Not now"));
  }
  auto* sibling = CreateBrowser(browser()->GetProfile());
  TangentBrowserView::ForBrowser(sibling)
      ->InitializeWorkspaceViewportForTesting();
  NSWindow* second =
      sibling->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(second.visible);
  EXPECT_FALSE(Find(second, @"Not now"));
  EXPECT_EQ(VisibleWelcomes(), 1);
  [panel makeKeyWindow];
  // Through the app: the menu has a Command-W of its own.
  [NSApp sendEvent:[NSEvent keyEventWithType:NSEventTypeKeyDown
                                          location:NSZeroPoint
                                     modifierFlags:NSEventModifierFlagCommand
                                         timestamp:NSProcessInfo.processInfo
                                                       .systemUptime
                                      windowNumber:panel.windowNumber
                                           context:nil
                                        characters:@"w"
                       charactersIgnoringModifiers:@"w"
                                         isARepeat:NO
                                           keyCode:13]];
  ASSERT_TRUE(base::test::RunUntil([] { return VisibleWelcomes() == 0; }));
  EXPECT_TRUE(second.visible);
  EXPECT_FALSE(second.attachedSheet);
  EXPECT_FALSE(IsOnboardingCompleted(g_browser_process->local_state()));
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, InterruptedSync) {
  ASSERT_FALSE(IsOnboardingCompleted(g_browser_process->local_state()));
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  ASSERT_EQ(VisibleWelcomes(), 1);
  auto* view = TangentBrowserView::ForBrowser(browser());
  NSWindow* panel =
      gpui_bridge_internal::HostViewFor(view->gpui_handle()).welcomePanel;
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return control_test::Find(panel, @"Skip setup") != nil; }));
  EXPECT_FALSE(panel.attachedSheet);
  EXPECT_FALSE(control_test::Find(panel, @"Not now"));
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, LinkWaitsBehindWelcome) {
  ASSERT_TRUE(embedded_test_server()->Start());
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  ASSERT_EQ(VisibleWelcomes(), 1);
  const auto id = TangentBrowserView::ForBrowser(browser())->viewport_id();
  auto* service = TangentWorkspaceService::GetInstance();
  // Startup selection may still be pending while the panel is visible.
  const auto space = service->InitialSpaceId();
  ASSERT_FALSE(space.empty());
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  [AppController.sharedController application:NSApp
                                     openURLs:@[ net::NSURLWithGURL(url) ]];
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* page = service->DisplayedContents(id);
    return page && page->GetVisibleURL() == url;
  }));
  EXPECT_EQ(service->CommittedSpaceId(id), space);
  EXPECT_EQ(VisibleWelcomes(), 1);
  EXPECT_FALSE(
      browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow().isVisible);
  EXPECT_FALSE(IsOnboardingCompleted(g_browser_process->local_state()));
}

IN_PROC_BROWSER_TEST_F(TangentOnboardingReadyTest, ImmediateKeyPresentsOnce) {
  ASSERT_TRUE(first_run::IsChromeFirstRun());
  EXPECT_FALSE(retried_);
  ASSERT_NO_FATAL_FAILURE(StartViewport());
  ExpectOneWelcome();
}

}  // namespace
}  // namespace tangent
