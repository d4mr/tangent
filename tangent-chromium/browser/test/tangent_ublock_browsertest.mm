// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <algorithm>
#include <string>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/run_loop.h"
#include "base/scoped_observation.h"
#include "base/test/run_until.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/common/chrome_switches.h"
#include "content/public/test/browser_test.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_util.h"
#include "extensions/common/extension.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

namespace tangent {
namespace {

class TangentUBlockBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUpDefaultCommandLine(base::CommandLine* command_line) override {
    TangentBrowserTestBase::SetUpDefaultCommandLine(command_line);
    // InProcessBrowserTest appends --disable-default-apps in
    // SetUpDefaultCommandLine; remove it here so the real bundled uBlock
    // Origin ExternalProviderImpl runs.
    command_line->RemoveSwitch(::switches::kDisableDefaultApps);
  }
};

IN_PROC_BROWSER_TEST_F(TangentUBlockBrowserTest,
                       InstallsBundledUBlockOriginAndBridgesSettings) {
  Profile* profile = browser()->GetProfile();
  ASSERT_FALSE(ResolveBundledExtensionsDir().empty());

  auto* registry = extensions::ExtensionRegistry::Get(profile);
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return registry->enabled_extensions().GetByID(kUBlockOriginExtensionId) !=
           nullptr;
  }));

  const extensions::Extension* ubo =
      registry->enabled_extensions().GetByID(kUBlockOriginExtensionId);
  ASSERT_NE(ubo, nullptr);
  EXPECT_EQ(ubo->manifest_version(), 2);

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
  EXPECT_TRUE(extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                   profile));
  if (auto* toolbar = ToolbarActionsModel::Get(profile)) {
    EXPECT_TRUE(toolbar->IsActionPinned(kUBlockOriginExtensionId));
  }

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
