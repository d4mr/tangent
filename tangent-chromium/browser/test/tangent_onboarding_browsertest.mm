// Copyright 2026 The Tangent Authors

#import <AppKit/AppKit.h>

#include <memory>
#include <optional>
#include <utility>

#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/task/single_thread_task_runner.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_command_line.h"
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
#include "content/public/browser/web_contents.h"
#include "content/public/common/content_switches.h"
#include "content/public/test/browser_test.h"
#include "crypto/apple/fake_keychain_v2.h"
#include "net/base/apple/url_conversions.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/import/tangent_onboarding_service.h"
#include "tangent/browser/safe_storage/safe_storage_guard.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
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
};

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
