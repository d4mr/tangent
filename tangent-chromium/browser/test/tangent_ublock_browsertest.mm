// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <algorithm>
#include <string>

#include "base/functional/bind.h"
#include "base/test/run_until.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "extensions/browser/background_script_executor.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_util.h"
#include "extensions/common/extension.h"
#include "extensions/common/mojom/manifest.mojom.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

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
};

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

  // Initial one-time defaults: allowed in Incognito and pinned to toolbar.
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                 profile);
  }));
  if (auto* toolbar = ToolbarActionsModel::Get(profile)) {
    ASSERT_TRUE(base::test::RunUntil([&]() {
      return toolbar->IsActionPinned(kUBlockOriginExtensionId);
    }));
  }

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

}  // namespace
}  // namespace tangent
