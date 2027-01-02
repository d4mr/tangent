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
#include "tangent/browser/extensions/tab_list_mutation.h"

class BrowserWindowInterface;
class ExtensionFunction;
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
  // Atomic preflight for compound tabs.* calls (tabs.update applies url,
  // muted and pinned in sequence; tabs.group moves before grouping). Returns
  // true, filling `error`, when TangentTabListGateway would refuse `mutation`
  // for this logical tab, so the call fails before its first effect. The
  // gateway stays the enforcement: a call without a preflight is still
  // refused at the mutation, only less atomically.
  static bool ShouldRejectTopologyMutation(
      int tab_id,
      content::BrowserContext* browser_context,
      bool include_incognito,
      TabListMutation mutation,
      std::string* error);
  // The gateway's verdict for one logical tab. Pure; used by the preflight
  // above and by topology tests.
  static bool IsRejectedTopologyMutation(const LogicalTabSnapshot& tab,
                                         TabListMutation mutation,
                                         bool tab_is_displayed,
                                         std::string* error);
  // tabs.create preflight for a Tangent logical `host`: true, filling
  // `error`, when the gateway would refuse the insertion (favorites and Peek
  // hosts) or the requested split, so no tab is created first.
  static bool ShouldRejectTabCreation(const BrowserWindowInterface& host,
                                      bool split,
                                      std::string* error);
  // tabs.create into a Tangent space inserts in the background (the host's
  // active tab is the workspace's to change) and then presents the new tab
  // through the activation gateway. False, with `error`, when Tangent could
  // not present it; the caller then closes the tab it created.
  static bool PresentCreatedTab(content::WebContents* contents,
                                std::string* error);
  static extensions::WindowController* ResolveWindow(Profile* profile,
                                                     int window_id,
                                                     bool include_incognito);
  static extensions::WindowController* ResolveCurrentWindow(
      Profile* profile,
      bool include_incognito);
  // windows_util::GetControllerFromWindowID's logical answer, called as its
  // first statement. Clears `*out_controller`. For the current window, when
  // the requesting profile has a current logical window, answers it:
  // true with that space host's controller when it passes `filter`, else
  // false (a hostless current space; `error` is left as the caller set it).
  // For an id naming a visible logical window with a live host passing
  // `filter`, true with the host's controller. nullopt means not answered
  // logically: the stock lookup runs as if Tangent were absent.
  static std::optional<bool> ResolveWindowForFunction(
      const ExtensionFunction& function,
      int window_id,
      extensions::WindowController::TypeFilter filter,
      extensions::WindowController** out_controller);
  // Logical read identity for windows.getCurrent/getLastFocused and
  // tabs.query(currentWindow). Unlike ResolveCurrentWindow, this remains
  // available for a committed hostless space.
  static int CurrentLogicalWindowId(Profile* profile,
                                    bool include_incognito);
  // Returns true when `window_id` names a recognized hostless space and an
  // asynchronous first-host transaction was started. `callback` runs in a
  // task of its own after the transaction, never inside the coordinator's
  // reducer: the caller's next step (opening and activating the tab) is a
  // coordinator transaction of its own.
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
  // windows.create: a popup or panel window is a stock popup Browser (its own
  // small window, like a page's window.open popup) and is allowed. A normal
  // window would be a new space, and space lifecycle belongs to Tangent's UI
  // (extensions may not create one yet). A popup with a `tabId` would take the
  // tab out of its space, and a regular profile opens Incognito only from
  // Tangent's UI. Each is refused with `error` before anything changes, and
  // reported (ReportExtensionRefusal).
  static bool ShouldRejectWindowCreate(const ExtensionFunction& function,
                                       bool popup,
                                       bool moves_tab,
                                       bool incognito,
                                       std::string* error);
  static bool ShouldRejectWindowUpdate(Profile* profile,
                                       int window_id,
                                       bool include_incognito,
                                       std::string* error);

  static void ResolveRequestEventIds(content::WebContents* contents,
                                     int* tab_id, int* window_id);
  static int LogicalTabId(content::WebContents* contents);
  static int LogicalWindowId(content::WebContents* contents);
  static int LogicalWindowId(extensions::WindowController* controller);
  // The active tab of logical window `window_id`: the displayed favorite
  // while a viewport committed to the space shows one, else the host's
  // active tab (tab-model.md, Extensions). Null when the window has none.
  // Every extension read of "the active tab" without a tabId answers from
  // here, never from a hidden host's physical active index.
  static content::WebContents* LogicalActiveContents(int window_id);
  // `logical` is the caller's snapshot of `contents`, taken in the same
  // call. Without it the tab is looked up in every space.
  static void OverrideTab(content::WebContents* contents,
                          extensions::api::tabs::Tab* tab,
                          const LogicalTabSnapshot* logical = nullptr);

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
