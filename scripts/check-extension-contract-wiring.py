#!/usr/bin/env python3
"""Fail when extension code can reach a hidden Tangent host around its gateway.

Three parts, all of which must hold (docs/extension-model.md section 4):

1. Structural contracts. Each Tangent interception is a hunk in
   tangent-chromium/patches/apply-wiring.py. A contract names the stock file
   the hunk patches and the calls the hunk must ADD there (replacement minus
   anchor, so a later hunk that merely re-quotes an earlier one proves
   nothing, and an idempotence sentinel is never read). Deleting any
   interception turns this red.

2. Inventory. TangentTabListGateway sees every mutation made through
   TabListInterface. Extension code can still reach a Browser another way:
   Navigate(), GetTabStripModel(), chrome:: tab commands, OpenURL(), a
   singleton tab, a Browser chosen by profile, or a downcast of a tab list.
   Every such call site in STOCK Chromium (the checkout's HEAD, so an
   upstream bump re-runs the audit) must be classified below, either as a
   site some contract intercepts, or with the reason it cannot mutate a hidden
   host. A new, moved or removed site turns this red until it is classified.

3. Interface coverage. The gateway is only a gateway for the methods it
   classifies. Every virtual of stock TabListInterface must be listed in
   TAB_LIST_METHODS as a read or with the TabListMutation verdicts it takes;
   the gateway must override it, and each mutating override must classify
   exactly those verdicts. An upstream virtual with a default body compiles
   without an override, so the compiler alone would let it bypass the gateway.

Usage: check-extension-contract-wiring.py [--chromium-src PATH]
       check-extension-contract-wiring.py --wiring PATH [--chromium-src PATH]
       check-extension-contract-wiring.py --self-test
"""

import ast
import collections
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]
WIRING_PATH = ROOT / "tangent-chromium/patches/apply-wiring.py"
GATEWAY = ROOT / "tangent-chromium/browser/extensions/tangent_tab_list_gateway"
MUTATIONS_H = ROOT / "tangent-chromium/browser/extensions/tab_list_mutation.h"
TAB_LIST_INTERFACE = "chrome/browser/tab_list/tab_list_interface.h"
CHROMIUM_SRC = shared_chromium_dir(ROOT) / "src"

TABS_API = "chrome/browser/extensions/api/tabs/tabs_api.cc"
API = "tangent::TangentExtensionApi::"

# A contract part whose path starts with "//" is a Tangent source in this
# repo, not a stock file: its calls are counted in the file's code (comment
# lines dropped), since Tangent code is not added by a wiring hunk.
FUNCTIONS = "//tangent-chromium/browser/extensions/tangent_extension_functions.cc"
FN_API = "TangentExtensionApi::"
# The function seam (docs/extension-model.md section 5): stock
# RunWithValidation asks one installed hook before Run(), and the Tangent
# handlers answer by function name. A contract carried by the seam holds only
# while the hook is consulted, installed, and its handler registered.
FUNCTION_SEAM = [
    ("extensions/browser/extension_function.cc", {
        "tangent::ExtensionFunctionPreRunHookSlot();\n": 1,
        "        return RespondNow(Error(std::move(tangent_error)));\n": 1,
        "        return RespondNow(ArgumentList(std::move(tangent_results)));\n": 1,
    }),
    ("chrome/browser/extensions/chrome_extensions_browser_api_provider.cc", {
        "  tangent::InstallTangentExtensionFunctions();\n": 1,
    }),
    (FUNCTIONS, {
        "ExtensionFunctionPreRunHookSlot() = &RunTangentExtensionFunctionPreRun;": 1,
    }),
]


def seam(*handlers):
    """Parts of a contract carried by the function seam: the seam itself plus,
    in the handler file, each (registered name -> handler, {call: minimum})."""
    parts = list(FUNCTION_SEAM)
    for registration, calls in handlers:
        parts.append((FUNCTIONS, {registration: 1, **calls}))
    return parts


# label -> (stock path, {added call: minimum net additions in that file}), or
# a list of such parts that must all hold.
CONTRACTS = {
    "tab-list gateway install": (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        {
            "if (tangent::IsTangentLogicalBrowser(browser)) {": 1,
            "std::make_unique<tangent::TangentTabListGateway>(": 1,
        },
    ),
    "stock bridge downcast guard": (
        "chrome/browser/ui/tabs/tab_list_bridge.cc",
        {"tangent::TangentTabListGateway::RefuseForeignInsertion();": 2},
    ),
    "refusal reaches the extension (record)": (
        "extensions/browser/extension_function.cc",
        {
            "&RunningFunctionForEmbedderRefusal(), this);": 1,
            "running->embedder_refusal_ = std::move(error);": 1,
        },
    ),
    # In the one response sink. RespondNow() binds SendResponseImpl directly,
    # so an override in Respond() alone misses every synchronous answer.
    "refusal reaches the extension (respond)": (
        "extensions/browser/extension_function.cc",
        {
            "void ExtensionFunction::SendResponseImpl(bool success) {\n"
            "  DCHECK(!response_callback_.is_null());\n"
            "  DCHECK(!did_respond()) << name_;\n"
            "\n"
            "  // Tangent: an embedder refusal replaces the function's own response.\n"
            "  if (embedder_refusal_) {\n": 1,
        },
    ),
    "tabs.create background insert and presentation": (
        "chrome/browser/extensions/open_tab_helper.cc",
        {
            API + "ShouldRejectTabCreation(": 1,
            "navigate_params.tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;": 1,
            API + "PresentCreatedTab(": 1,
        },
    ),
    "developerPrivate.openDevTools activation": (
        "chrome/browser/extensions/api/developer_private/"
        "developer_private_functions.cc",
        {"tab_list->ActivateTab(tab->GetHandle());": 1},
    ),
    "bookmarkManagerPrivate split refusal": (
        "chrome/browser/extensions/api/bookmark_manager_private/"
        "bookmark_manager_private_api.cc",
        {API + "ShouldRejectTabCreation(": 1},
    ),
    "logical active tab (window controller)": (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        {API + "LogicalActiveContents(logical_id);": 1},
    ),
    # The seam windows.get/getCurrent, tabs.getAllInWindow, windows events
    # and ExtensionTabUtil::GetWindowId/CreateWindowValueForExtension answer
    # through: a controller resolved to a Tangent window reports its logical
    # id, window value and tab list, never its host's.
    "logical window id, value and tab list (window controller)": (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        {"    return logical_id;\n": 1,
         API + "CreateWindowValue(": 1,
         API + "CreateTabList(": 1},
    ),
    "logical active tab (getSelected, captureVisibleTab)": [
        (TABS_API,
         {"      window_controller->GetActiveTab();\n"
          "  ::tabs::TabInterface* tab =": 1}),
        *seam(('{"tabs.getSelected", &SelectedTab}',
               {"logical_window->active_tab": 1,
                "extensions::tabs_constants::kNoSelectedTabError": 1})),
    ],
    "tabGroups logical windowId": (
        "chrome/browser/extensions/extension_tab_util.cc",
        {"    return ExtensionTabUtil::GetWindowId(browser);\n": 1},
    ),
    "tab resolution": (
        "chrome/browser/extensions/extension_tab_util.cc",
        {API + "ResolveTab(": 1, API + "ResolveWindow(": 1,
         API + "ResolveCurrentWindow(": 1},
    ),
    "window resolution": (
        "chrome/browser/extensions/api/tabs/windows_util.cc",
        {API + "ResolveWindowForFunction(": 1},
    ),
    "current-window resolution": (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        {API + "ResolveCurrentWindow(": 1},
    ),
    "windows.create rejection": seam(
        ('{"windows.create", &WindowCreate}',
         {FN_API + "ShouldRejectWindowCreate(": 1,
          "*call.function, popup, moves_tab, incognito, &*call.error)": 1})),
    # Opens that name no window (docs/tab-model.md): a profile's window is
    # the window that shows it, and every tab open whose window stock would
    # choose by profile goes through tangent::RouteWindowlessOpen. With no
    # window showing the profile the open is refused; none creates a window.
    "windowless open gateway": (
        "chrome/browser/ui/navigator/browser_navigator.cc",
        {"tangent::RouteWindowlessOpen(params);": 1},
    ),
    "profile's window shows it (FindTabbedBrowser)": (
        "chrome/browser/ui/browser_window/internal/profile_browser_collection.cc",
        {"tangent::WindowShowingProfile(": 1,
         "tangent::IsNeverATabTarget(browser)": 1},
    ),
    "profile's window shows it (GetLastActiveNormalBrowserWithProfile)": (
        "chrome/browser/extensions/browser_window_util.cc",
        {"tangent::WindowShowingProfile(": 1,
         "tangent::IsNeverATabTarget(&browser)": 1},
    ),
    "windowless open gateway (window.open)": (
        "chrome/browser/extensions/chrome_extension_host_delegate.cc",
        {"NavigateParams params(static_cast<BrowserWindowInterface*>(nullptr),": 1},
    ),
    "windowless open gateway (openOptionsPage)": (
        "chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
        {"tangent_params.disposition = WindowOpenDisposition::SINGLETON_TAB;": 1},
    ),
    "windowless open gateway (options page from Incognito)": (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        {"NavigateParams params(regular, url, ui::PAGE_TRANSITION_AUTO_BOOKMARK);": 1},
    ),
    "logical active tab (search.query)": (
        "chrome/browser/extensions/api/search/search_api.cc",
        {API + "LogicalActiveContents(": 1},
    ),
    "windowless open gateway (app launch)": (
        "chrome/browser/ui/extensions/application_launch.cc",
        {"NavigateParams params(profile, url, ui::PAGE_TRANSITION_AUTO_BOOKMARK);": 1},
    ),
    "windowless open gateway (install UI)": (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        {"params.disposition = WindowOpenDisposition::SINGLETON_TAB;": 1,
         "tangent::DisplayedContentsForProfile": 2},
    ),
    "windowless open gateway (link from another app)": (
        "chrome/browser/app_controller_mac.mm",
        {"NavigateParams params(profile, tab.url, ui::PAGE_TRANSITION_AUTO_TOPLEVEL);": 1},
    ),
    "windows.update rejection": seam(
        ('{"windows.update", &WindowUpdate}',
         {FN_API + "ShouldRejectWindowUpdate(": 1})),
    "windows.remove rejection": seam(
        ('{"windows.remove", &WindowRemove}',
         {FN_API + "ShouldRejectWindowRemove(": 1})),
    "tabs.move destination routing": (TABS_API, {API + "MoveWithinLogicalWindow(": 1}),
    "multi-tab move preflight": seam(
        ('{"tabs.move", &TabMove}',
         {FN_API + "PreflightLogicalTabMoves(": 1,
          "std::make_unique<ExtensionTopologyMutationBarrier>()": 1})),
    # windows.getCurrent/getLastFocused name the current logical window, which
    # exists for a committed hostless space; getAll lists every one.
    "hostless-space enumeration": seam(
        ('{"windows.getAll", &AllWindows}',
         {FN_API + "CreateAllWindowValues(": 1}),
        ('{"windows.getCurrent", &CurrentLogicalWindow<windows::GetCurrent::Params>}',
         {FN_API + "CurrentLogicalWindowId(": 1}),
        ('{"windows.getLastFocused",\n'
         '     &CurrentLogicalWindow<windows::GetLastFocused::Params>}', {})),
    "hostless tabs.create materialization": (
        TABS_API, {API + "MaterializeLogicalWindow(": 1}),
    "tabs.update activation": (TABS_API, {API + "ActivateLogicalTab(": 1}),
    # Each verdict is given by Call::Refuses, the one place the handlers ask
    # the gateway, before the function's first effect.
    "topology preflights": seam(
        ("bool Refuses(int tab_id, TabListMutation mutation) {\n"
         "    return " + FN_API + "ShouldRejectTopologyMutation(", {}),
        ('{"tabs.duplicate", &TabDuplicate}',
         {"call.Refuses(params->tab_id, TabListMutation::kDuplicateTab)": 1}),
        ('{"tabs.update", &TabUpdate}',
         {"call.Refuses(tab_id, *pinned ? TabListMutation::kPinTab\n"
          "                                             : TabListMutation::kUnpinTab)": 1,
          "call.Refuses(tab_id, TabListMutation::kHighlightActiveOnly)": 1}),
        ('{"tabs.move", &TabMove}',
         {"call.Refuses(tab_id, TabListMutation::kMoveTab)": 1}),
        ('{"tabs.group",\n'
         '     &TabGrouping<tabs::Group::Params, TabListMutation::kAddTabsToGroup>}',
         {"call.Refuses(tab_id, kMutation)": 1}),
        ('{"tabs.ungroup",\n'
         '     &TabGrouping<tabs::Ungroup::Params, TabListMutation::kUngroup>}', {})),
}

# Every virtual of stock TabListInterface: () for a read, otherwise the
# TabListMutation verdicts the gateway's override must classify.
TAB_LIST_METHODS = {
    "AddTabListInterfaceObserver": (),
    "RemoveTabListInterfaceObserver": (),
    "GetTabCount": (),
    "GetActiveIndex": (),
    "GetActiveTab": (),
    "ActivateTab": ("kActivateTab",),
    "OpenTab": ("kOpenBackgroundTab", "kOpenForegroundTab"),
    "SetOpenerForTab": ("kSetOpenerForTab",),
    "GetOpenerForTab": (),
    "InsertWebContentsAt": ("kInsertWebContents",),
    "DiscardTab": ("kDiscardTab",),
    "DuplicateTab": ("kDuplicateTab",),
    "GetTab": (),
    "GetIndexOfTab": (),
    "HighlightTabs": ("kHighlightActiveOnly", "kHighlightMany"),
    "MoveTab": ("kMoveTab",),
    "CloseTab": ("kCloseTab",),
    "DetachWebContents": ("kDetachWebContents",),
    "GetAllTabs": (),
    "PinTab": ("kPinTab",),
    "UnpinTab": ("kUnpinTab",),
    "ContainsTabGroup": (),
    "ListTabGroups": (),
    "ListSplits": (),
    "GetTabGroupVisualData": (),
    "GetTabGroupTabIndices": (),
    "CreateTabGroup": ("kCreateTabGroup",),
    "CreateSplit": ("kCreateSplit",),
    "SetTabGroupVisualData": ("kSetTabGroupVisualData",),
    "AddTabsToGroup": ("kAddTabsToGroup",),
    "Ungroup": ("kUngroup",),
    "Unsplit": ("kUnsplit",),
    "MoveGroupTo": ("kMoveGroupTo",),
    "MoveTabToWindow": ("kMoveTabToWindow",),
    "MoveTabGroupToWindow": ("kMoveTabGroupToWindow",),
    "IsThisTabListEditable": (),
    "IsClosingAllTabs": (),
}

# Ways extension code reaches a Browser's tabs other than TabListInterface.
PRIMITIVES = {
    # Any free call with arguments: Navigate(&params), Navigate(raw_params),
    # chrome::Navigate(...). Not member calls, not `Navigate()` in prose.
    "Navigate": r"(^|[^A-Za-z_.>])Navigate\([^)]",
    "GetTabStripModel": r"GetTabStripModel\(",
    "tab_strip_model": r"tab_strip_model\(\)",
    "chrome tab command": (
        r"chrome::(AddTabAt|NewTab|DuplicateTabAt|CloseTab|CloseWebContents"
        r"|SelectNumberedTab|MoveTabsToNewWindow|AddWebContents)\("
    ),
    "TabListBridge downcast": r"static_cast<TabListBridge\*>",
    # A disposition other than CURRENT_TAB opens through the target's Browser.
    "OpenURL": r"->OpenURL\(",
    # git grep -E has no \\w: spell the class out.
    "ShowSingletonTab": r"ShowSingletonTab[A-Za-z]*\(",
    "Browser chosen by profile": (
        r"FindTabbedBrowser\(|GetLastActiveNormalBrowserWithProfile\("
        r"|FindBrowserWithProfile\("
    ),
}
INVENTORY_PATHS = [
    "chrome/browser/extensions",
    "chrome/browser/ui/extensions",
    "extensions/browser",
    "chrome/browser/ui/tabs/tab_list_bridge.cc",
]
EXCLUDED = re.compile(r"(^|/)test/|test\.(cc|h|mm)$|_test_|test_util|android")

READ = "read-only"
NEW_WINDOW = "creates or targets a non-Tangent window"
NOT_MAC = "not built on macOS"
IN_PLACE = "navigates an existing tab in place"
# Opens from a tab's own WebContents into that tab's Browser, the route a
# page's own links take. On a hidden host the insertion lands in the host
# model and the host reconciles its selection into the viewports committed to
# it (TangentBrowserView's generic command routing), as for page links.
HOST_ROUTE = "opens from a tab into its own Browser, like a page link"
OPEN = "OPEN"
DISPOSITIONS = (READ, NEW_WINDOW, NOT_MAC, IN_PLACE, HOST_ROUTE, OPEN)

# (stock path, primitive) -> (sites, contract label | READ | NEW_WINDOW |
#                             NOT_MAC | OPEN, why).
# OPEN marks a site whose target Browser is chosen by profile and is not
# yet routed through the windowless-open gateway (docs/tab-model.md "Opens
# that name no window"); the checker prints every OPEN site on success.
INVENTORY = {
    ("chrome/browser/extensions/open_tab_helper.cc", "Navigate"): (
        1, "tabs.create background insert and presentation",
        "tabs.create inserts in the background, then presents"),
    (TABS_API, "Navigate"): (
        2, "windows.create rejection",
        "windows.create's navigations target the window it just created"),
    (TABS_API, "chrome tab command"): (
        1, "windows.create rejection",
        "windows.create's empty-window NewTab targets the new window"),
    ("chrome/browser/extensions/api/developer_private/"
     "developer_private_functions.cc", "GetTabStripModel"): (
        1, "developerPrivate.openDevTools activation",
        "the direct ActivateTabAt is replaced by TabListInterface"),
    ("chrome/browser/extensions/api/bookmark_manager_private/"
     "bookmark_manager_private_api.cc", "GetTabStripModel"): (
        1, "bookmarkManagerPrivate split refusal",
        "AddToNewSplit on a Tangent host is refused before the tab opens"),
    ("chrome/browser/extensions/api/bookmark_manager_private/"
     "bookmark_manager_private_api.cc", "Navigate"): (
        1, NEW_WINDOW,
        "openInNewWindow: NEW_WINDOW/OFF_THE_RECORD, then tabs in that window"),
    ("chrome/browser/extensions/api/identity/web_auth_flow.cc",
     "GetTabStripModel"): (
        1, NEW_WINDOW, "launchWebAuthFlow fills the TYPE_POPUP it created"),
    ("chrome/browser/ui/extensions/hosted_app_browser_controller.cc",
     "GetTabStripModel"): (1, READ, "app window's active contents"),
    ("chrome/browser/extensions/api/search/search_api.cc",
     "GetTabStripModel"): (
        1, "logical active tab (search.query)",
        "replaced by the current logical window's active tab"),
    ("chrome/browser/extensions/chrome_extensions_browser_client.cc",
     "GetTabStripModel"): (1, READ, "marks tabs reload-required"),
    ("chrome/browser/extensions/extension_tab_util.cc", "GetTabStripModel"): (
        3, READ, "definition, model lookup, SupportsTabGroups query"),
    ("chrome/browser/extensions/extension_tab_util.h", "GetTabStripModel"): (
        1, READ, "declaration"),
    ("chrome/browser/extensions/external_install_error_desktop.cc",
     "GetTabStripModel"): (1, READ, "active contents to anchor a prompt"),
    ("chrome/browser/extensions/theme_installed_infobar_delegate.cc",
     "GetTabStripModel"): (1, READ, "active contents for the undo infobar"),
    ("chrome/browser/extensions/api/terminal/terminal_private_api.cc",
     "chrome tab command"): (1, NOT_MAC, "ChromeOS terminalPrivate (ash)"),
    ("chrome/browser/ui/tabs/tab_list_bridge.cc", "TabListBridge downcast"): (
        2, "stock bridge downcast guard",
        "a Tangent destination is refused before the cast"),
    ("chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
     "Navigate"): (
        1, "windowless open gateway",
        "runtime.setUninstallURL page: a Navigate() naming no window"),
    ("chrome/browser/extensions/extension_uninstall_dialog.cc", "Navigate"): (
        1, "windowless open gateway",
        "report-abuse page: a Navigate() naming no window"),
    ("chrome/browser/ui/extensions/application_launch.cc",
     "GetTabStripModel"): (
        3, "windowless open gateway (app launch)",
        "the in-place launch into a found Browser is replaced by the gateway"),
    ("chrome/browser/ui/extensions/application_launch.cc", "Navigate"): (
        2, "windowless open gateway (app launch)",
        "the tab launch goes through the gateway; the other navigates the app "
        "window the launch created"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "GetTabStripModel"): (
        2, "windowless open gateway (install UI)",
        "replaced by the tab a window displays for the profile"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "chrome tab command"): (
        1, "windowless open gateway (install UI)",
        "the blank tab put in an empty found Browser is gone"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "Navigate"): (
        1, "windowless open gateway (install UI)",
        "apps page: a windowless open, no window found or created"),
    # A Browser chosen by profile is the window that SHOWS that profile
    # (tangent::WindowShowingProfile), never a hidden host; null when no
    # window shows it. Tab work sent to it goes through the gateway.
    (TABS_API, "Browser chosen by profile"): (
        1, "tabs.create background insert and presentation",
        "tabs.create with no window falls back to it; a host is presented"),
    ("chrome/browser/extensions/open_tab_helper.cc",
     "Browser chosen by profile"): (
        1, "tabs.create background insert and presentation",
        "the same fallback inside OpenTabHelper"),
    ("chrome/browser/extensions/browser_window_util.cc",
     "Browser chosen by profile"): (1, READ, "definition"),
    ("chrome/browser/extensions/browser_window_util.h",
     "Browser chosen by profile"): (1, READ, "declaration"),
    ("chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
     "Browser chosen by profile"): (
        1, "windowless open gateway (openOptionsPage)",
        "no window shows the profile: the gateway opens one on its "
        "last-used space"),
    ("chrome/browser/extensions/api/search/search_api.cc",
     "Browser chosen by profile"): (
        1, "logical active tab (search.query)",
        "the background-context fallback reads the logical active tab"),
    ("chrome/browser/extensions/chrome_extension_host_delegate.cc",
     "Browser chosen by profile"): (
        1, "windowless open gateway (window.open)",
        "the shown window, or Navigate() with no window (never a created one)"),
    ("chrome/browser/extensions/chrome_extension_host_delegate.cc",
     "Navigate"): (
        2, "windowless open gateway (window.open)",
        "Navigate() into the shown window or with none (one is Android-only)"),
    ("chrome/browser/extensions/external_install_error_desktop.cc",
     "Browser chosen by profile"): (1, READ, "anchors the install prompt"),
    ("chrome/browser/extensions/theme_installed_infobar_delegate.cc",
     "Browser chosen by profile"): (1, READ, "anchors the undo infobar"),
    ("chrome/browser/ui/extensions/application_launch.cc",
     "Browser chosen by profile"): (
        2, "windowless open gateway (app launch)",
        "the tabbed-Browser search is gone"),
    ("chrome/browser/extensions/extension_tab_util.cc", "Navigate"): (
        1, HOST_ROUTE,
        "NavigateToURL: search.query/developerPrivate open from the sender "
        "tab's Browser (NEW_WINDOW there makes a stock window)"),
    ("chrome/browser/extensions/api/chrome_extensions_api_client.cc",
     "OpenURL"): (1, IN_PLACE, "CURRENT_TAB file URL in the active tab"),
    ("chrome/browser/extensions/browser_extension_window_controller.cc",
     "OpenURL"): (1, NOT_MAC, "Android OpenOptionsPage branch"),
    ("chrome/browser/extensions/browser_extension_window_controller.cc",
     "ShowSingletonTab"): (
        1, "windowless open gateway (options page from Incognito)",
        "into the controller's Browser (a shell is routed by Navigate()); "
        "from Incognito, a windowless open of the regular profile"),
    ("chrome/browser/extensions/extension_context_menu_model.cc", "OpenURL"): (
        1, HOST_ROUTE, "toolbar menu links from the active tab"),
    ("chrome/browser/extensions/extension_view_host.cc", "OpenURL"): (
        1, HOST_ROUTE, "popup links forward to the popup's delegate"),
    ("chrome/browser/extensions/extension_view_host_factory.cc", "OpenURL"): (
        2, HOST_ROUTE, "the popup's anchor Browser, or the tab's Browser"),
    ("chrome/browser/ui/extensions/application_launch.cc", "OpenURL"): (
        1, "windowless open gateway (app launch)",
        "the in-place launch into an existing tab is gone"),
    ("chrome/browser/ui/extensions/controlled_home_dialog_controller.cc",
     "OpenURL"): (1, HOST_ROUTE, "learn-more link from the dialog's tab"),
    ("chrome/browser/ui/extensions/extension_install_friction_dialog.cc",
     "OpenURL"): (1, HOST_ROUTE, "learn-more link from the dialog's tab"),
    ("chrome/browser/ui/extensions/extension_post_install_dialog.cc",
     "OpenURL"): (1, HOST_ROUTE, "shortcuts page from the dialog's tab"),
    ("extensions/browser/api/runtime/runtime_api.cc", "OpenURL"): (
        2, "windowless open gateway",
        "update/uninstall URL: the delegate's Navigate() naming no window"),
}


def parse_edits(source, path):
    try:
        module = ast.parse(source, filename=str(path))
        node = next(
            node.value
            for node in module.body
            if isinstance(node, ast.Assign)
            and any(
                isinstance(target, ast.Name) and target.id == "EDITS"
                for target in node.targets
            )
        )
        edits = ast.literal_eval(node)
    except (StopIteration, SyntaxError, ValueError) as error:
        raise ValueError(f"cannot parse literal EDITS from {path}: {error}") from error
    return [edit for edit in edits if isinstance(edit, tuple) and len(edit) == 4]


def tangent_code(path):
    """A Tangent source's text without its comment lines."""
    return tangent_code_text((ROOT / path[2:]).read_text())


def tangent_code_text(text):
    return "".join(line for line in text.splitlines(keepends=True)
                   if not line.lstrip().startswith("//"))


def contract_parts(value):
    return value if isinstance(value, list) else [value]


def contract_failures(edits, read_tangent=tangent_code):
    """Contracts whose calls a hunk on their stock path does not add, or whose
    Tangent half (a "//" path) does not contain."""
    failures = []
    for label, value in CONTRACTS.items():
        for path, calls in contract_parts(value):
            if path.startswith("//"):
                try:
                    code = read_tangent(path)
                except OSError as error:
                    failures.append(f"{label}: cannot read {path}: {error}")
                    continue
                for call, minimum in calls.items():
                    found = code.count(call)
                    if found < minimum:
                        failures.append(
                            f"{label}: {path} has {found} of {minimum} `{call}`")
                continue
            for call, minimum in calls.items():
                added = sum(
                    replacement.count(call) - anchor.count(call)
                    for edit_path, anchor, replacement, _sentinel in edits
                    if edit_path == path
                )
                if added < minimum:
                    failures.append(
                        f"{label}: {path} adds {added} of {minimum} `{call}`"
                    )
    return failures


def interface_virtuals(header):
    """Names of the virtual methods a C++ header declares (no destructors)."""
    return re.findall(r"virtual\s+[^;{(~]*?\b(\w+)\s*\(", header)


def method_body(source, method):
    """The body of TangentTabListGateway::`method` in `source`, or None."""
    match = re.search(rf"TangentTabListGateway::{method}\(", source)
    if not match:
        return None
    start = source.index("{", match.end())
    depth = 0
    for index in range(start, len(source)):
        depth += {"{": 1, "}": -1}.get(source[index], 0)
        if depth == 0:
            return source[start:index]
    return None


def coverage_failures(stock_header, gateway_h, gateway_cc, mutations_h):
    """TabListInterface virtuals the gateway does not classify."""
    failures = []
    virtuals = interface_virtuals(stock_header)
    for name in sorted(set(virtuals) - set(TAB_LIST_METHODS)):
        failures.append(f"TabListInterface::{name} is new: list it in "
                        "TAB_LIST_METHODS and classify it in the gateway")
    for name in sorted(set(TAB_LIST_METHODS) - set(virtuals)):
        failures.append(f"TabListInterface::{name} is gone: drop it")
    enum = re.search(r"enum class TabListMutation \{(.*?)\};", mutations_h,
                     re.S)
    declared = set(re.findall(r"\b(k\w+)\b", enum.group(1))) if enum else set()
    listed = {value for values in TAB_LIST_METHODS.values() for value in values}
    for value in sorted(declared ^ listed):
        failures.append(f"TabListMutation::{value} is not one method's verdict")
    for name in sorted(set(virtuals) & set(TAB_LIST_METHODS)):
        if not re.search(rf"\b{name}\([^;]*\)\s*(const\s*)?override;",
                         gateway_h, re.S):
            failures.append(f"TangentTabListGateway does not override {name}")
            continue
        body = method_body(gateway_cc, name)
        if body is None:
            failures.append(f"TangentTabListGateway::{name} has no definition")
            continue
        found = set(re.findall(r"TabListMutation::(k\w+)", body))
        if found != set(TAB_LIST_METHODS[name]):
            failures.append(
                f"TangentTabListGateway::{name} classifies {sorted(found)}, "
                f"expected {sorted(TAB_LIST_METHODS[name])}")
    return failures


def stock_interface(chromium_src):
    result = subprocess.run(
        ["git", "-C", str(chromium_src), "show", f"HEAD:{TAB_LIST_INTERFACE}"],
        capture_output=True, text=True,
    )
    if result.returncode != 0:
        raise ValueError(f"cannot read {TAB_LIST_INTERFACE}: {result.stderr}")
    return result.stdout


def stock_sites(chromium_src):
    """(path, primitive) -> sites in the checkout's HEAD (stock) sources."""
    pattern = "|".join(f"({regex})" for regex in PRIMITIVES.values())
    result = subprocess.run(
        ["git", "-C", str(chromium_src), "grep", "-n", "-E", pattern, "HEAD",
         "--", *INVENTORY_PATHS],
        capture_output=True, text=True,
    )
    if result.returncode not in (0, 1):
        raise ValueError(f"git grep failed in {chromium_src}: {result.stderr}")
    lines = []
    for line in result.stdout.splitlines():
        _rev, path, _number, text = line.split(":", 3)
        lines.append((path, text))
    return classify_lines(lines)


def classify_lines(lines):
    sites = collections.Counter()
    for path, text in lines:
        if EXCLUDED.search(path) or text.lstrip().startswith("//"):
            continue
        for name, regex in PRIMITIVES.items():
            if re.search(regex, text):
                sites[(path, name)] += 1
                break
    return sites


def inventory_failures(sites):
    failures = []
    for key in sorted(set(sites) | set(INVENTORY)):
        found = sites.get(key, 0)
        expected = INVENTORY.get(key, (0, None, None))[0]
        if found != expected:
            path, primitive = key
            failures.append(
                f"{path}: {found} `{primitive}` site(s), {expected} classified"
            )
    for key, (_count, disposition, _why) in INVENTORY.items():
        if (disposition not in DISPOSITIONS
                and disposition not in CONTRACTS):
            failures.append(f"{key[0]}: unknown contract `{disposition}`")
    return failures


def run(wiring_path, chromium_src):
    try:
        edits = parse_edits(wiring_path.read_text(), wiring_path)
    except (OSError, ValueError) as error:
        print(f"FAIL: {error}")
        return 1
    if not (chromium_src / "chrome").is_dir():
        print(
            f"FAIL: no Chromium checkout at {chromium_src}; the inventory "
            "half audits its stock sources (pass --chromium-src)"
        )
        return 1
    try:
        sites = stock_sites(chromium_src)
    except ValueError as error:
        print(f"FAIL: {error}")
        return 1

    try:
        uncovered = coverage_failures(
            stock_interface(chromium_src),
            GATEWAY.with_suffix(".h").read_text(),
            GATEWAY.with_suffix(".cc").read_text(),
            MUTATIONS_H.read_text(),
        )
    except (OSError, ValueError) as error:
        print(f"FAIL: {error}")
        return 1

    failures = contract_failures(edits)
    unclassified = inventory_failures(sites)
    if failures:
        print("FAIL: extension contract wiring is incomplete:")
        for failure in failures:
            print(f"  - {failure}")
    if unclassified:
        print(
            "FAIL: stock extension sites that reach a Browser without "
            "TabListInterface changed; classify them in INVENTORY:"
        )
        for failure in unclassified:
            print(f"  - {failure}")
    if uncovered:
        print("FAIL: TabListInterface methods the gateway does not classify:")
        for failure in uncovered:
            print(f"  - {failure}")
    if failures or unclassified or uncovered:
        return 1

    open_sites = sorted(key for key, value in INVENTORY.items() if value[1] == OPEN)
    print(
        f"PASS: {len(CONTRACTS)} extension contracts wired; "
        f"{len(TAB_LIST_METHODS)} TabListInterface methods classified; "
        f"{sum(sites.values())} stock host-reaching sites classified "
        f"({len(open_sites)} OPEN, target chosen by profile):"
    )
    for path, primitive in open_sites:
        print(f"  OPEN {path} ({primitive}): {INVENTORY[(path, primitive)][2]}")
    return 0


def self_test():
    real = parse_edits(WIRING_PATH.read_text(), WIRING_PATH)
    if contract_failures(real):
        print(f"FAIL: the tracked wiring fails: {contract_failures(real)}")
        return 1

    # Deleting one interception must turn the checker red, naming it.
    without_install = [
        edit for edit in real
        if "std::make_unique<tangent::TangentTabListGateway>(" not in edit[2]
    ]
    failures = contract_failures(without_install)
    if len(without_install) != len(real) - 1 or not any(
        failure.startswith("tab-list gateway install:") for failure in failures
    ):
        print(f"FAIL: deleting the gateway install was not caught: {failures}")
        return 1

    # A call on the wrong file, or only quoted from its own anchor, or only
    # in a sentinel, is not an interception.
    moved = [
        ("chrome/browser/other.cc", anchor, replacement, sentinel)
        if path == "chrome/browser/ui/tabs/tab_list_bridge.cc"
        else (path, anchor, replacement, sentinel)
        for path, anchor, replacement, sentinel in real
    ]
    requoted = [
        (path, replacement, replacement, sentinel)
        for path, _anchor, replacement, sentinel in real
    ]
    sentinel_only = [
        (path, anchor, anchor, replacement)
        for path, anchor, replacement, _sentinel in real
    ]
    if not any(f.startswith("stock bridge downcast guard:")
               for f in contract_failures(moved)):
        print("FAIL: a guard hunk on the wrong file was accepted")
        return 1
    for name, edits in (("re-quoted", requoted), ("sentinel-only", sentinel_only)):
        if len(contract_failures(edits)) < len(CONTRACTS):
            print(f"FAIL: {name} calls were mistaken for installed hunks")
            return 1

    # A contract the function seam carries fails when the seam is not
    # consulted, when a handler is unregistered, and when its call survives
    # only in a comment.
    no_hook = [edit for edit in real
               if "tangent::ExtensionFunctionPreRunHookSlot();\n" not in edit[2]]
    if not any(f.startswith("windows.remove rejection:")
               for f in contract_failures(no_hook)):
        print("FAIL: a seam contract passed with the hook never consulted")
        return 1
    handlers = tangent_code(FUNCTIONS)
    unregistered = handlers.replace('{"windows.remove", &WindowRemove}', "")
    if not any(f.startswith("windows.remove rejection:")
               for f in contract_failures(real, lambda _path: unregistered)):
        print("FAIL: an unregistered seam handler was accepted")
        return 1
    commented = tangent_code(FUNCTIONS).replace(
        "TangentExtensionApi::ShouldRejectWindowRemove(",
        "\n// TangentExtensionApi::ShouldRejectWindowRemove(\n")
    if not any(f.startswith("windows.remove rejection:")
               for f in contract_failures(
                   real, lambda _path: tangent_code_text(commented))):
        print("FAIL: a seam call only in a comment was accepted")
        return 1

    # The inventory must fail on a new, unclassified site and on a removed one.
    sample = {
        "Navigate": "  Navigate(&params);",
        "GetTabStripModel": "  x->GetTabStripModel()",
        "tab_strip_model": "  x->tab_strip_model()",
        "chrome tab command": "  chrome::NewTab(b, t);",
        "TabListBridge downcast": "  static_cast<TabListBridge*>(x);",
        "OpenURL": "  contents->OpenURL(params, {});",
        "ShowSingletonTab": "  ShowSingletonTabOverwritingNTP(b, url, p);",
        "Browser chosen by profile": "  b = c->FindTabbedBrowser(true);",
    }
    if set(sample) != set(PRIMITIVES):
        print("FAIL: self-test samples do not cover every primitive")
        return 1
    classified = [
        (path, sample[primitive])
        for (path, primitive), (count, _d, _w) in INVENTORY.items()
        for _ in range(count)
    ]
    if inventory_failures(classify_lines(classified)):
        print(f"FAIL: the classified inventory fixture fails: "
              f"{inventory_failures(classify_lines(classified))}")
        return 1
    new_site = classified + [
        ("chrome/browser/extensions/api/tabs/tabs_api.cc", "  Navigate(&p);")]
    if not inventory_failures(classify_lines(new_site)):
        print("FAIL: a new unclassified Navigate site was accepted")
        return 1
    if not inventory_failures(classify_lines(classified[1:])):
        print("FAIL: a removed classified site was accepted")
        return 1
    # The calls the first inventory missed: a NavigateParams pointer, and an
    # OpenURL with a new-tab disposition. Prose mentions are not calls.
    for missed in ("  Navigate(raw_params);", "  chrome::Navigate(params);",
                   "  web_contents->OpenURL(params, {});"):
        if not inventory_failures(classify_lines(
                classified + [("chrome/browser/extensions/x.cc", missed)])):
            print(f"FAIL: an unclassified `{missed.strip()}` was accepted")
            return 1
    prose = classified + [
        ("chrome/browser/extensions/x.cc", "  // Navigate() takes care of it"),
        ("chrome/browser/extensions/x.cc", "  // see web_contents->OpenURL(p)"),
    ]
    if inventory_failures(classify_lines(prose)):
        print("FAIL: comments were inventoried as calls")
        return 1

    tests_only = classified + [
        ("chrome/browser/extensions/api/tabs/tabs_apitest.cc", "Navigate(&p);"),
        ("extensions/browser/test/foo.cc", "Navigate(&p);"),
    ]
    if inventory_failures(classify_lines(tests_only)):
        print("FAIL: test sources were inventoried")
        return 1

    # Interface coverage: the tracked gateway passes against a synthetic
    # interface with exactly the listed virtuals; a new virtual (even one with
    # a default body), a gateway method that stops classifying, and an
    # unlisted verdict each fail.
    gateway_h = GATEWAY.with_suffix(".h").read_text()
    gateway_cc = GATEWAY.with_suffix(".cc").read_text()
    mutations_h = MUTATIONS_H.read_text()
    interface = "".join(f"  virtual void {name}() = 0;\n"
                        for name in TAB_LIST_METHODS)
    if coverage_failures(interface, gateway_h, gateway_cc, mutations_h):
        print("FAIL: the tracked gateway fails interface coverage: "
              f"{coverage_failures(interface, gateway_h, gateway_cc, mutations_h)}")
        return 1
    grown = interface + "  virtual void ReorderEverything(int i) {}\n"
    if not any("ReorderEverything is new" in failure for failure in
               coverage_failures(grown, gateway_h, gateway_cc, mutations_h)):
        print("FAIL: a new TabListInterface virtual was accepted")
        return 1
    unclassified_pin = gateway_cc.replace("TabListMutation::kPinTab", "kNothing")
    if not any("PinTab classifies" in failure for failure in
               coverage_failures(interface, gateway_h, unclassified_pin,
                                 mutations_h)):
        print("FAIL: a gateway method that stopped classifying was accepted")
        return 1
    extra_verdict = mutations_h.replace("kActivateTab,", "kActivateTab,\n  kTeleport,")
    if not any("kTeleport" in failure for failure in
               coverage_failures(interface, gateway_h, gateway_cc,
                                 extra_verdict)):
        print("FAIL: a verdict no method takes was accepted")
        return 1

    print(
        "PASS: checker accepts the tracked wiring and rejects a deleted "
        "gateway install, a misplaced guard, re-quoted and sentinel-only "
        "calls, an unconsulted function seam, an unregistered or commented-out "
        "seam handler, new or removed stock sites, missed call shapes, and an "
        "unclassified TabListInterface method or verdict"
    )
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    wiring_path, chromium_src = WIRING_PATH, CHROMIUM_SRC
    args = list(argv)
    while args:
        flag = args.pop(0)
        if flag in ("--wiring", "--chromium-src") and args:
            value = Path(args.pop(0)).resolve()
            if flag == "--wiring":
                wiring_path = value
            else:
                chromium_src = value
        else:
            print(__doc__.split("\n\n")[-1], file=sys.stderr)
            return 2
    return run(wiring_path, chromium_src)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
