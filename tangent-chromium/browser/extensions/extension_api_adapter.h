// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_API_ADAPTER_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_API_ADAPTER_H_

#include <optional>
#include <string>

#include "base/values.h"
#include "chrome/browser/extensions/window_controller.h"
#include "extensions/common/mojom/context_type.mojom.h"

class Profile;

namespace content {
class BrowserContext;
class WebContents;
}  // namespace content

namespace extensions {
class Extension;
class WindowController;
namespace api::tabs {
struct Tab;
}
}  // namespace extensions

namespace tangent {

// The sole adapter between Chromium's physical Browser/TabStripModel APIs and
// Tangent's derived logical extension projection. Internal space hosts remain
// valid mutation executors, but their SessionIDs and strip order never escape
// through chrome.tabs/chrome.windows. The adapter owns the production
// projection source (viewport -> committed space via TangentWorkspaceService
// -> host TabStripModel) and the committed-host TabStripModel observer that
// turns authoritative mutations into logical event batches.
class TangentExtensionApi {
 public:
  TangentExtensionApi() = delete;

  // The presentation-commit seam. Reconciles the committed-host observer set
  // and emits one derived-projection diff batch. Idempotent: with no
  // authoritative change there is no batch.
  static bool Present(const std::string& viewport_id);
  // Deterministic viewport retirement (viewport Browser teardown): emits
  // removal events for the viewport's last emitted logical window.
  static void UnmountViewport(const std::string& viewport_id);

  // Logical lookup chokepoints used by ExtensionTabUtil/windows_util. On a
  // successful lookup the returned controller is deliberately the tab's real
  // physical owner so existing Chromium implementations retain all permission,
  // navigation, lifecycle, and editability behavior.
  static bool ResolveTab(int tab_id,
                         content::BrowserContext* browser_context,
                         bool include_incognito,
                         extensions::WindowController** out_window,
                         content::WebContents** out_contents,
                         int* out_physical_index);
  // Handles same-logical-window moves in workspace order by commanding the
  // committed space host's TabStripModel; the observer/diff picks up the
  // resulting projection change. `nullopt` means the id is not a Tangent
  // logical tab and Chromium should use its stock path. Cross-logical-window
  // moves return false and are left to viewport policy.
  static std::optional<bool> MoveWithinLogicalWindow(
      int tab_id,
      content::BrowserContext* browser_context,
      bool include_incognito,
      int requested_index);
  static extensions::WindowController* ResolveWindow(Profile* profile,
                                                     int window_id,
                                                     bool include_incognito);
  static extensions::WindowController* ResolveCurrentWindow(
      Profile* profile,
      bool include_incognito);
  static bool HasCurrentWindow(Profile* profile, bool include_incognito);

  static int LogicalTabId(content::WebContents* contents);
  static int LogicalWindowId(content::WebContents* contents);
  static int LogicalWindowId(extensions::WindowController* controller);
  static void OverrideTab(content::WebContents* contents,
                          extensions::api::tabs::Tab* tab);

  static base::ListValue CreateTabList(int logical_window_id,
                                       const extensions::Extension* extension,
                                       extensions::mojom::ContextType context);
  static base::DictValue CreateWindowValue(
      int logical_window_id,
      const extensions::Extension* extension,
      extensions::WindowController::PopulateTabBehavior populate_tabs,
      extensions::mojom::ContextType context);
  static base::ListValue CreateAllWindowValues(
      Profile* profile,
      bool include_incognito,
      const extensions::Extension* extension,
      extensions::WindowController::PopulateTabBehavior populate_tabs,
      extensions::mojom::ContextType context);
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_API_ADAPTER_H_
