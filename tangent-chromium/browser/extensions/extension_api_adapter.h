// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_API_ADAPTER_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_API_ADAPTER_H_

#include <optional>
#include <string>
#include <vector>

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

struct LogicalTabSnapshot;

// RAII form of ExtensionTopology's emission barrier. Stock Chromium tab APIs
// use this at the outer request boundary so synchronous detach/insert observer
// callbacks collapse into one logical extension event batch.
class ExtensionTopologyMutationBarrier {
 public:
  ExtensionTopologyMutationBarrier();
  ~ExtensionTopologyMutationBarrier();

  ExtensionTopologyMutationBarrier(const ExtensionTopologyMutationBarrier&) =
      delete;
  ExtensionTopologyMutationBarrier& operator=(
      const ExtensionTopologyMutationBarrier&) = delete;
};

// Audit-3 routing classification for chrome.tabs operations. Delegation is
// permitted only when the physical owner and logical Space semantics are
// identical; translated operations enter a Tangent authority gateway; an
// explicit failure must return an extension error without mutating either
// physical host.
enum class ExtensionTabOperation {
  kDuplicate,
  kMove,
  kGroup,
  kUngroup,
  kReload,
  kExecuteScriptEligibility,
  kPin,
  kHighlight,
};

enum class ExtensionOperationDisposition {
  kDelegate,
  kTranslate,
  kExplicitFailure,
};

// The sole adapter between Chromium's physical Browser/TabStripModel APIs and
// Tangent's derived logical extension projection. Window = Space: one logical
// window per live space host, under the space's profile. Internal space hosts
// remain valid mutation executors, but their SessionIDs never escape through
// chrome.tabs/chrome.windows. The adapter owns the production projection source
// (space -> live host via TangentWorkspaceService -> host TabStripModel) and
// the committed-host TabStripModel observer that turns authoritative mutations
// into logical event batches.
class TangentExtensionApi {
 public:
  TangentExtensionApi() = delete;

  // The presentation-commit seam. Reconciles the committed-host observer set
  // and emits one derived-projection diff batch. Idempotent: with no
  // authoritative change there is no batch.
  static bool Present(const std::string& viewport_id);
  // Viewport teardown seam. Window = Space: a closing viewport retires no
  // logical window (the space host outlives it) — this re-derives with the
  // closing viewport excluded, dropping its focus contribution and any
  // appended displayed favorite in one batch.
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
  // Handles every Tangent logical move. Same-window reorder commands the
  // owning host model; cross-space intent enters the serialized workspace
  // gateway, which moves only unclaimed tabs and explicitly rejects displayed
  // tabs before mutation. `nullopt` means only that the id is not Tangent and
  // Chromium should use its stock path.
  static std::optional<bool> MoveWithinLogicalWindow(
      int tab_id,
      content::BrowserContext* browser_context,
      bool include_incognito,
      const std::optional<int>& requested_window_id,
      int requested_index);
  static std::optional<bool> PreflightLogicalTabMoves(
      const std::vector<int>& tab_ids,
      content::BrowserContext* browser_context,
      bool include_incognito,
      const std::optional<int>& requested_window_id,
      std::string* error);
  // tabs.update({active:true}) transaction gateway. nullopt means the contents
  // is not in Tangent's logical projection and stock Chromium may handle it.
  static std::optional<bool> ActivateLogicalTab(content::WebContents* contents,
                                                Profile* requested_profile,
                                                bool include_incognito,
                                                std::string* error);
  // Logical membership/order/group operations on a displayed favorite cannot
  // delegate to its physical favorites-host WindowController. Returns true
  // with an explicit extension error when the operation must be rejected.
  static bool ShouldRejectFavoriteTopologyMutation(
      int tab_id,
      content::BrowserContext* browser_context,
      bool include_incognito,
      const std::string& operation,
      std::string* error);
  // Pure classification seam used by the production lookup above and
  // topology tests. It performs no projection installation or mutation.
  static ExtensionOperationDisposition ClassifyTabOperation(
      const LogicalTabSnapshot& tab,
      ExtensionTabOperation operation);
  static bool IsUnsupportedFavoriteTopologyMutation(
      const LogicalTabSnapshot& tab,
      const std::string& operation,
      std::string* error);
  static extensions::WindowController* ResolveWindow(Profile* profile,
                                                     int window_id,
                                                     bool include_incognito);
  static extensions::WindowController* ResolveCurrentWindow(
      Profile* profile,
      bool include_incognito);
  // Logical read identity for windows.getCurrent/getLastFocused and
  // tabs.query(currentWindow). Unlike ResolveCurrentWindow, this remains
  // available for a committed hostless space.
  static int CurrentLogicalWindowId(Profile* profile,
                                    bool include_incognito);
  // True only when ResolveCurrentWindow can return a physical mutation
  // executor. Logical current-window existence is CurrentLogicalWindowId.
  static bool HasCurrentWindow(Profile* profile, bool include_incognito);
  // Returns true when `window_id` names a recognized hostless space and an
  // asynchronous first-host transaction was started.
  static bool MaterializeLogicalWindow(Profile* profile,
                                       int window_id,
                                       bool include_incognito,
                                       base::OnceCallback<void(bool)> callback);

  // windows.remove on a Tangent space window is REJECTED with an error: space
  // lifecycle belongs to Tangent's UI, never to an extension call. Returns true
  // (filling `error`) when `window_id` resolves to a Tangent logical window for
  // this profile; the WindowsRemoveFunction wiring hook consults this before
  // closing anything. False means not a Tangent window — stock behavior
  // applies.
  static bool ShouldRejectWindowRemove(Profile* profile,
                                       int window_id,
                                       bool include_incognito,
                                       std::string* error);
  static bool ShouldRejectWindowCreate(Profile* profile, std::string* error);
  static bool ShouldRejectWindowUpdate(Profile* profile,
                                       int window_id,
                                       bool include_incognito,
                                       std::string* error);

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
