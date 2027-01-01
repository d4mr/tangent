// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <algorithm>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/test/metrics/histogram_tester.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "extensions/browser/api/management/management_api.h"
#include "extensions/browser/api/management/management_api_constants.h"
#include "extensions/browser/api_test_utils.h"
#include "extensions/browser/background_script_executor.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_host.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_util.h"
#include "extensions/browser/process_manager.h"
#include "extensions/browser/process_manager_observer.h"
#include "extensions/common/error_utils.h"
#include "extensions/common/extension.h"
#include "extensions/common/manifest_handlers/background_info.h"
#include "extensions/common/mojom/manifest.mojom.h"
#include "extensions/test/test_extension_dir.h"
#include "net/dns/mock_host_resolver.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

class TangentUBlockBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUp() override {
    // Component extensions with background pages are skipped under --test-type
    // unless explicitly enabled by the test fixture.
    extensions::ComponentLoader::EnableBackgroundExtensionsForTesting();
    TangentBrowserTestBase::SetUp();
  }

  void SetUpOnMainThread() override {
    host_resolver()->AddRule("example.test", "127.0.0.1");
    TangentBrowserTestBase::SetUpOnMainThread();
  }
};

class TangentStartupTest : public TangentUBlockBrowserTest {
 protected:
  // Start counting before browser startup. Chromium counts even throttled
  // attempts and tests without a Crashpad handler.
  base::HistogramTester histograms_;
};

IN_PROC_BROWSER_TEST_F(TangentStartupTest, NoDumpThroughFirstServiceUse) {
  // Browser tests skip the production AddedToWidget entry. Run its posted
  // startup selection and wait for the committed viewport before sampling.
  auto* view = TangentBrowserView::ForBrowser(browser());
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(view->has_gpui_bridge());
  auto* workspace = TangentWorkspaceService::GetInstance();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !workspace->CommittedSpaceId(view->viewport_id()).empty();
  }));

  // Keep exercising first use even if Settings stops fetching the bridge
  // during startup. Incognito must still share the original profile's service.
  auto* profile = browser()->GetProfile();
  auto* bridge = UBlockBridge::GetForProfile(profile);
  ASSERT_TRUE(bridge);
  auto* otr = profile->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  ASSERT_TRUE(otr);
  EXPECT_EQ(bridge, UBlockBridge::GetForProfile(otr));
  histograms_.ExpectTotalCount("Stability.DumpWithoutCrashingStatus", 0);
}

// Guard: bundled uBlock Origin must already be enabled in the profile's
// ExtensionRegistry before startup workspace initialization begins, so no
// restored or initial web navigation can race ahead of ad blocking.
IN_PROC_BROWSER_TEST_F(TangentStartupTest,
                       UBlockActiveBeforeFirstNavigation) {
  Profile* profile = browser()->GetProfile();
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  ASSERT_TRUE(registry);
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return registry->enabled_extensions().Contains(kUBlockOriginExtensionId);
  })) << "uBlock Origin was not enabled before startup viewport initialization";

  auto* view = TangentBrowserView::ForBrowser(browser());
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(view->has_gpui_bridge());

  UBlockBridge* bridge = UBlockBridge::GetForProfile(profile);
  ASSERT_TRUE(bridge);
  bridge->Refresh();
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().ready &&
           !bridge->snapshot().filter_lists.empty();
  }));

  // Verify the very first web navigation after startup has ad blocking active.
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest& request)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        auto response =
            std::make_unique<net::test_server::BasicHttpResponse>();
        response->set_content_type("text/html");
        if (request.relative_url == "/ads/300.html") {
          response->set_content("<!doctype html><p>ad</p>");
          return response;
        }
        if (request.relative_url == "/first-nav.html") {
          response->set_content(
              "<!doctype html><html><body>"
              "<div id='AD_300' style='width:300px;height:250px'>ad</div>"
              "<iframe id='ad-frame' src='/ads/300.html'></iframe>"
              "<div id='ok'>ok</div></body></html>");
          return response;
        }
        return nullptr;
      }));
  ASSERT_TRUE(embedded_test_server()->Start());

  content::WebContents* contents =
      browser()->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(contents);
  ASSERT_TRUE(content::NavigateToURL(
      contents, embedded_test_server()->GetURL("example.test",
                                               "/first-nav.html")));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return content::EvalJs(
               contents,
               "getComputedStyle(document.getElementById('AD_300')).display === 'none' && "
               "getComputedStyle(document.getElementById('ad-frame')).display === 'none'")
        .ExtractBool();
  }));
  EXPECT_NE(
      "none",
      content::EvalJs(contents,
                      "getComputedStyle(document.getElementById('ok')).display")
          .ExtractString());
}

IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest, InstalledExtensionCards) {
  Profile* profile = browser()->GetProfile();
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  auto* service = TangentWorkspaceService::GetInstance();
  const std::string key = profile->GetBaseName().AsUTF8Unsafe();
  service->EnsureCatalogInitialized(key);
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::Status> created;
  service->CreateDetachedSpace(space, key, "Extensions", "phosphor:planet",
                               created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::Status::kOk);
  base::test::TestFuture<workspace::SelectionOutcome> selected;
  service->SelectSpace(view->viewport_id(), space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), workspace::SelectionOutcome::kCommitted);
  auto* controller = view->extensions_controller();
  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({"name":"Ordinary","version":"1","manifest_version":3,
                        "permissions":["management"],"action":{}})");
  // Applying the incognito default reloads uBlock. LoadExtension waits for
  // any load in this profile, whereas the async loader matches our path.
  base::test::TestFuture<const extensions::Extension*> loaded;
  extensions::ChromeTestExtensionLoader(profile).LoadUnpackedExtensionAsync(
      dir.UnpackedPath(), loaded.GetCallback());
  scoped_refptr<const extensions::Extension> ordinary = loaded.Get();
  ASSERT_TRUE(ordinary);
  ASSERT_EQ(ordinary->path(), dir.UnpackedPath());
  ASSERT_NE(ordinary->id(), kUBlockOriginExtensionId);
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                profile) &&
           registry->enabled_extensions().Contains(kUBlockOriginExtensionId);
  }));
  auto* toolbar = ToolbarActionsModel::Get(profile);
  ASSERT_TRUE(toolbar);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return toolbar->actions_initialized() &&
           toolbar->HasAction(kUBlockOriginExtensionId) &&
           toolbar->HasAction(ordinary->id());
  }));
  auto rows = controller->InstalledExtensions();
  const auto bundled = std::ranges::find(rows, kUBlockOriginExtensionId,
                                         &GpuiInstalledExtensionInfo::id);
  const auto other = std::ranges::find(rows, ordinary->id(),
                                       &GpuiInstalledExtensionInfo::id);
  ASSERT_NE(bundled, rows.end());
  ASSERT_NE(other, rows.end());
  EXPECT_TRUE(bundled->enabled);
  EXPECT_TRUE(bundled->can_disable);
  EXPECT_FALSE(bundled->can_uninstall);
  EXPECT_TRUE(other->can_disable);
  EXPECT_TRUE(other->can_uninstall);
  EXPECT_TRUE(bundled->can_pin);
  EXPECT_TRUE(other->can_pin);
  EXPECT_FALSE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  EXPECT_FALSE(bundled->pinned);
  const bool was_pinned = toolbar->IsActionPinned(ordinary->id());
  EXPECT_EQ(other->pinned, was_pinned);

  TangentContextMenus menus(*view);
  auto menu = menus.BuildExtensionMenu(ordinary->id());
  ASSERT_TRUE(menu);
  using browser_view_internal::kExtensionMenuRemove;
  using browser_view_internal::kExtensionMenuTogglePin;
  EXPECT_TRUE(menu->GetIndexOfCommandId(kExtensionMenuRemove).has_value());
  ASSERT_TRUE(menu->GetIndexOfCommandId(kExtensionMenuTogglePin).has_value());
  menus.ExecuteCommand(kExtensionMenuTogglePin, 0);
  EXPECT_NE(toolbar->IsActionPinned(ordinary->id()), was_pinned);
  EXPECT_FALSE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  base::DictValue event;
  event.Set("id", ordinary->id());
  controller->TogglePin(event);
  EXPECT_EQ(toolbar->IsActionPinned(ordinary->id()), was_pinned);
  menu = menus.BuildExtensionMenu(kUBlockOriginExtensionId);
  ASSERT_TRUE(menu);
  EXPECT_FALSE(menu->GetIndexOfCommandId(kExtensionMenuRemove).has_value());
  EXPECT_TRUE(menu->GetIndexOfCommandId(kExtensionMenuTogglePin).has_value());

  // Exercise the same management.uninstall function used by WebUI and
  // extensions. A denied uninstall must fail before a gesture or dialog.
  using Uninstall = extensions::ManagementUninstallFunction;
  auto uninstall = base::MakeRefCounted<Uninstall>();
  uninstall->SetName(Uninstall::static_function_name());
  uninstall->set_histogram_value(Uninstall::static_histogram_value());
  uninstall->set_extension(ordinary);
  base::ListValue args;
  args.Append(kUBlockOriginExtensionId);
  EXPECT_EQ(extensions::api_test_utils::RunFunctionAndReturnError(
                uninstall, std::move(args), profile),
            extensions::ErrorUtils::FormatErrorMessage(
                extension_management_api_constants::kUserCantModifyError,
                kUBlockOriginExtensionId));

  event.Set("id", kUBlockOriginExtensionId);
  controller->TogglePin(event);
  EXPECT_TRUE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  EXPECT_EQ(toolbar->IsActionPinned(ordinary->id()), was_pinned);
  controller->TogglePin(event);
  EXPECT_FALSE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  EXPECT_EQ(toolbar->IsActionPinned(ordinary->id()), was_pinned);
  controller->Remove(event);
  EXPECT_TRUE(registry->enabled_extensions().Contains(kUBlockOriginExtensionId));
  EXPECT_TRUE(registry->enabled_extensions().Contains(ordinary->id()));
  event.Set("enabled", false);
  controller->SetEnabled(event);
  EXPECT_TRUE(registry->disabled_extensions().Contains(kUBlockOriginExtensionId));
  EXPECT_FALSE(menus.BuildExtensionMenu(kUBlockOriginExtensionId));
  controller->Remove(event);
  EXPECT_TRUE(registry->disabled_extensions().Contains(kUBlockOriginExtensionId));
  event.Set("enabled", true);
  controller->SetEnabled(event);
  EXPECT_TRUE(registry->enabled_extensions().Contains(kUBlockOriginExtensionId));
  event.Set("id", ordinary->id());
  controller->Remove(event);
  EXPECT_FALSE(registry->GetInstalledExtension(ordinary->id()));
  EXPECT_FALSE(menus.BuildExtensionMenu(ordinary->id()));
  controller->Remove(event);  // Late delivery after the ordinary card vanished.
  EXPECT_TRUE(registry->enabled_extensions().Contains(kUBlockOriginExtensionId));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest, PRE_InstallationAndChosenPin) {
  Profile* profile = browser()->GetProfile();
  auto* bridge = UBlockBridge::GetForProfile(profile);
  bridge->Refresh();
  auto* toolbar = ToolbarActionsModel::Get(profile);
  ASSERT_TRUE(toolbar);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return toolbar->actions_initialized() &&
           toolbar->HasAction(kUBlockOriginExtensionId) &&
           extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                profile);
  }));
  EXPECT_FALSE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  std::u16string error;
  EXPECT_FALSE(extensions::ExtensionRegistrar::Get(profile)->UninstallExtension(
      kUBlockOriginExtensionId, extensions::UNINSTALL_REASON_USER_INITIATED,
      &error));
  EXPECT_TRUE(extensions::ExtensionRegistry::Get(profile)
                  ->enabled_extensions().Contains(kUBlockOriginExtensionId));
  EXPECT_FALSE(extensions::ExtensionPrefs::Get(profile)
                   ->IsExternalExtensionUninstalled(kUBlockOriginExtensionId));
  EXPECT_TRUE(bridge->HandleSettingAction("adblock_pinned", "true"));
  EXPECT_TRUE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest, InstallationAndChosenPin) {
  Profile* profile = browser()->GetProfile();
  auto* toolbar = ToolbarActionsModel::Get(profile);
  ASSERT_TRUE(toolbar);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return toolbar->actions_initialized() &&
           toolbar->HasAction(kUBlockOriginExtensionId);
  }));
  EXPECT_TRUE(extensions::ExtensionRegistry::Get(profile)
                  ->enabled_extensions().Contains(kUBlockOriginExtensionId));
  EXPECT_TRUE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  auto* bridge = UBlockBridge::GetForProfile(profile);
  EXPECT_TRUE(bridge->HandleSettingAction("adblock_pinned", "false"));
  EXPECT_FALSE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest,
                       InstallsBundledUBlockOriginAndBridgesSettings) {
  Profile* profile = browser()->GetProfile();
  ASSERT_FALSE(ResolveBundledUBlockOriginDir().empty());

  auto* registry = extensions::ExtensionRegistry::Get(profile);
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return registry->enabled_extensions().GetByID(kUBlockOriginExtensionId) !=
           nullptr;
  }));

  const extensions::Extension* ubo =
      registry->enabled_extensions().GetByID(kUBlockOriginExtensionId);
  ASSERT_NE(ubo, nullptr);
  EXPECT_EQ(ubo->manifest_version(), 2);
  EXPECT_EQ(ubo->location(), extensions::mojom::ManifestLocation::kComponent);

  UBlockBridge* bridge = UBlockBridge::GetForProfile(profile);
  ASSERT_NE(bridge, nullptr);
  bridge->Refresh();

  // Wait for uBlock Origin's background page and native MessagePort handshake
  // to populate live settings and filter lists.
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().ready &&
           !bridge->snapshot().filter_lists.empty();
  }));

  // Verify CNAME uncloaking is live end-to-end inside uBlock Origin.
  EXPECT_TRUE(bridge->snapshot().cname_uncloak_supported);
  EXPECT_TRUE(bridge->snapshot().cname_uncloak_enabled);

  // Verify browser-side uBlock Origin superpowers directly from uBO's
  // background page: dns.resolve, Promise-returning blocking webRequest,
  // WASM acceleration, CNAME uncloaker, and live localhost DNS resolution.
  base::Value caps = extensions::BackgroundScriptExecutor::ExecuteScript(
      profile, kUBlockOriginExtensionId,
      R"((async () => {
        const res = await new Promise((resolve, reject) => {
          browser.dns.resolve('localhost', ['canonical_name'], '', '', rec => {
            if (browser.runtime.lastError) {
              reject(new Error(browser.runtime.lastError.message));
            } else {
              resolve(rec);
            }
          });
        });
        chrome.test.sendScriptResult({
          hasDns: typeof browser.dns?.resolve === 'function',
          supportsBlockingPromises:
              browser.webRequest?.onBeforeRequest?.supportsBlockingPromises ===
              true,
          canWasm: self.vAPI?.canWASM === true,
          canUncloak: self.vAPI?.net?.canUncloakCnames === true,
          canSuspend:
              typeof self.vAPI?.Net?.canSuspend === 'function' &&
              self.vAPI.Net.canSuspend() === true,
          dnsResultCode: res?.resultCode,
          dnsAddressesCount: Array.isArray(res?.addresses)
              ? res.addresses.length
              : 0,
        });
      })())",
      extensions::BackgroundScriptExecutor::ResultCapture::
          kSendScriptResult);
  ASSERT_TRUE(caps.is_dict()) << caps;
  EXPECT_EQ(caps.GetDict().FindBool("hasDns"), true);
  EXPECT_EQ(caps.GetDict().FindBool("supportsBlockingPromises"), true);
  EXPECT_EQ(caps.GetDict().FindBool("canWasm"), true);
  EXPECT_EQ(caps.GetDict().FindBool("canUncloak"), true);
  EXPECT_EQ(caps.GetDict().FindBool("canSuspend"), true);
  EXPECT_EQ(caps.GetDict().FindInt("dnsResultCode"), 0);
  EXPECT_GT(caps.GetDict().FindInt("dnsAddressesCount").value_or(0), 0);

  // Verify Blink's selector-token observer binding is never exposed to a
  // page's main world (zero web-visible fingerprint).
  if (content::WebContents* contents =
          browser()->tab_strip_model()->GetActiveWebContents()) {
    EXPECT_EQ("undefined",
              content::EvalJs(contents,
                              "typeof window.__tangentObserveSelectorTokens"));
  }

  // Round-trip cnameUncloakEnabled through the native Settings bridge.
  EXPECT_TRUE(bridge->HandleSettingAction(
      "adblock_user_setting", R"({"name":"cnameUncloakEnabled","value":false})"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return !bridge->snapshot().cname_uncloak_enabled;
  }));
  EXPECT_TRUE(bridge->HandleSettingAction(
      "adblock_user_setting", R"({"name":"cnameUncloakEnabled","value":true})"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().cname_uncloak_enabled;
  }));

  // Round-trip a real uBlock Origin userSetting mutation through the bridge.
  const bool initial_collapse = bridge->snapshot().collapse_blocked;
  EXPECT_TRUE(bridge->HandleSettingAction(
      "adblock_user_setting",
      initial_collapse ? R"({"name":"collapseBlocked","value":false})"
                       : R"({"name":"collapseBlocked","value":true})"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().collapse_blocked != initial_collapse;
  }));

  // Round-trip a trusted site add and remove directly through uBlock Origin.
  EXPECT_TRUE(
      bridge->HandleSettingAction("adblock_add_trusted_site", "example.org"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return std::ranges::contains(bridge->snapshot().trusted_sites,
                                 "example.org");
  }));
  EXPECT_TRUE(bridge->HandleSettingAction("adblock_remove_trusted_site",
                                          "example.org"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return !std::ranges::contains(bridge->snapshot().trusted_sites,
                                  "example.org");
  }));

  // Disable and re-enable through the single settings gateway.
  EXPECT_TRUE(bridge->HandleSettingAction("adblock_enabled", "false"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().installed && !bridge->snapshot().enabled;
  }));
  EXPECT_TRUE(bridge->HandleSettingAction("adblock_enabled", "true"));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().enabled && bridge->snapshot().ready;
  }));
}

// Keeps uBlock's next background page from loading until it is let go.
class HeldBackgroundPage : public extensions::ProcessManagerObserver {
 public:
  explicit HeldBackgroundPage(Profile* profile) {
    observation_.Observe(extensions::ProcessManager::Get(profile));
  }

  void OnBackgroundHostCreated(extensions::ExtensionHost* host) override {
    if (host->extension_id() == kUBlockOriginExtensionId) {
      load_ = std::make_unique<content::TestNavigationManager>(
          host->host_contents(),
          extensions::BackgroundInfo::GetBackgroundURL(host->extension()));
    }
  }

  content::TestNavigationManager* load() { return load_.get(); }

 private:
  std::unique_ptr<content::TestNavigationManager> load_;
  base::ScopedObservation<extensions::ProcessManager,
                          extensions::ProcessManagerObserver>
      observation_{this};
};

// On a busy Mac uBlock can take many seconds to start. Settings has to find it
// then as well, without another reason to look.
IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest, FoundHoweverLateItStarts) {
  Profile* profile = browser()->GetProfile();
  UBlockBridge* bridge = UBlockBridge::GetForProfile(profile);
  ASSERT_TRUE(bridge);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->snapshot().ready; }));
  ASSERT_TRUE(bridge->HandleSettingAction("adblock_enabled", "false"));
  ASSERT_TRUE(
      base::test::RunUntil([&] { return !bridge->snapshot().enabled; }));
  {
    HeldBackgroundPage page(profile);
    ASSERT_TRUE(bridge->HandleSettingAction("adblock_enabled", "true"));
    ASSERT_TRUE(base::test::RunUntil([&] { return page.load() != nullptr; }));
    ASSERT_TRUE(page.load()->WaitForRequestStart());
    // Longer than the bridge would ever ask for a page that is there.
    base::RunLoop wait;
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE, wait.QuitClosure(), base::Seconds(6));
    wait.Run();
    EXPECT_FALSE(bridge->snapshot().ready);
    ASSERT_TRUE(page.load()->WaitForNavigationFinished());
  }
  EXPECT_TRUE(base::test::RunUntil([&] { return bridge->snapshot().ready; }));
}

// Verifies that the native Blink selector-token fast paths and isolated-world
// iframe-insertion observer produce identical cosmetic filtering and blocked
// iframe collapsing without exposing any web-visible globals.
IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest,
                       CosmeticSurveyAndIframeCollapsingEquivalence) {
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest& request)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        auto response =
            std::make_unique<net::test_server::BasicHttpResponse>();
        response->set_content_type("text/html");
        if (request.relative_url == "/ads/300.html") {
          response->set_content("<!doctype html><html><body>ad</body></html>");
          return response;
        }
        response->set_content(
            "<!doctype html><html><body>"
            "<div id='control' class='regular-card'>ok</div>"
            "<div id='mut-id' class='regular-card'>mut-id</div>"
            "<div id='mut-cls' class='regular-card'>mut-cls</div>"
            "</body></html>");
        return response;
      }));
  ASSERT_TRUE(embedded_test_server()->Start());

  Profile* profile = browser()->GetProfile();
  UBlockBridge* bridge = UBlockBridge::GetForProfile(profile);
  ASSERT_NE(bridge, nullptr);
  bridge->Refresh();
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return bridge->snapshot().ready &&
           !bridge->snapshot().filter_lists.empty();
  }));

  content::WebContents* contents =
      browser()->tab_strip_model()->GetActiveWebContents();
  ASSERT_NE(contents, nullptr);
  ASSERT_TRUE(content::NavigateToURL(
      contents, embedded_test_server()->GetURL("example.test", "/page")));

  // Main world must never observe either isolated-world binding.
  EXPECT_EQ("undefined",
            content::EvalJs(contents,
                            "typeof window.__tangentObserveSelectorTokens"));
  EXPECT_EQ("undefined",
            content::EvalJs(contents,
                            "typeof window.__tangentObserveInsertedIframes"));

  // Churn 500 repeated-class non-ad elements, then insert ad elements matching
  // EasyList generic cosmetic filters (###AD_300, ##.ADBox, ###AD_160,
  // ##.ADBAR) and blocked iframes matching EasyList /ads/300.$subdocument
  // (direct appendChild, nested inside innerHTML, and dynamic src mutation).
  const GURL blocked_iframe_url =
      embedded_test_server()->GetURL("example.test", "/ads/300.html");
  ASSERT_TRUE(content::ExecJs(
      contents,
      "const frag = document.createDocumentFragment();"
      "for (let i = 0; i < 500; ++i) {"
      "  const li = document.createElement('li');"
      "  li.className = 'todo-item toggle';"
      "  li.textContent = 'row ' + i;"
      "  frag.appendChild(li);"
      "}"
      "document.body.appendChild(frag);"
      "const byId = document.createElement('div');"
      "byId.id = 'AD_300';"
      "document.body.appendChild(byId);"
      "const byClass = document.createElement('div');"
      "byClass.className = 'ADBox';"
      "document.body.appendChild(byClass);"
      "document.getElementById('mut-id').setAttribute('id', 'AD_160');"
      "document.getElementById('mut-cls').setAttribute('class', 'ADBAR');"
      "const directFrame = document.createElement('iframe');"
      "directFrame.id = 'direct-ad-frame';"
      "directFrame.src = '" + blocked_iframe_url.spec() + "';"
      "document.body.appendChild(directFrame);"
      "const wrap = document.createElement('div');"
      "wrap.innerHTML = '<div><iframe id=\"nested-ad-frame\" src=\"" +
          blocked_iframe_url.spec() + "\"></iframe></div>';"
      "document.body.appendChild(wrap);"
      "const lateFrame = document.createElement('iframe');"
      "lateFrame.id = 'late-src-ad-frame';"
      "document.body.appendChild(lateFrame);"
      "lateFrame.src = '" + blocked_iframe_url.spec() + "';"));

  // Every ad element and blocked iframe must become display:none while the
  // non-ad control stays visible.
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return content::EvalJs(
               contents,
               "getComputedStyle(document.getElementById('AD_300')).display === 'none' && "
               "getComputedStyle(document.querySelector('.ADBox')).display === 'none' && "
               "getComputedStyle(document.getElementById('AD_160')).display === 'none' && "
               "getComputedStyle(document.querySelector('.ADBAR')).display === 'none' && "
               "getComputedStyle(document.getElementById('direct-ad-frame')).display === 'none' && "
               "getComputedStyle(document.getElementById('nested-ad-frame')).display === 'none' && "
               "getComputedStyle(document.getElementById('late-src-ad-frame')).display === 'none'")
        .ExtractBool();
  }));
  EXPECT_NE(
      "none",
      content::EvalJs(
          contents,
          "getComputedStyle(document.getElementById('control')).display")
          .ExtractString());
}

}  // namespace
}  // namespace tangent
