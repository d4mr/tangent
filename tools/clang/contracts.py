"""Semantic contracts over compiler-resolved declarations in the macOS build."""

from collections import defaultdict
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
GATEWAY = "tangent::TangentTabListGateway::"
WRITES = set("""
ActivateTabAt AddToNewSplit AddWebContents AppendWebContents CloseAllTabs
CloseWebContentsAt DetachAndDeleteWebContentsAt DetachWebContentsAtForInsertion
DiscardWebContents DiscardWebContentsAt InsertWebContentsAt MoveGroupTo
ExecuteCloseTabsCommand MoveSelectedTabsTo MoveSplitTo MoveTabForSplit MoveWebContentsAt
RemoveSplit ReplaceWebContentsAt RestoreSplit ReverseTabsInSplit SetTabPinned
UpdateSplitLayout UpdateSplitRatio UpdateTabInSplit
""".split())
READS = set("""
GetActiveWebContents GetActiveTabInterface GetActiveTab active_index
GetBrowserWindowInterface FindBrowserWithTab FindBrowserWithWindow
GetActiveContentsWebView GetTopLevelNativeWindow GetActiveIndex WindowToAskIn
IsActivated GetActiveTabIndex GetActiveTabId GetBrowserForTabContents
IdForTab IdForWindowContainingTab SetAudioMuted GetMuteStatus
""".split())
EXT = ("extensions/browser/", "chrome/browser/extensions/", "chrome/browser/ui/extensions/",
       "chrome/browser/ui/tabs/tab_list_bridge.cc")
HOST = set("""
Navigate GetTabStripModel tab_strip_model OpenURL FindTabbedBrowser
GetLastActiveNormalBrowserWithProfile FindBrowserWithProfile
chrome::AddTabAt chrome::NewTab chrome::DuplicateTabAt chrome::CloseTab
chrome::CloseWebContents chrome::SelectNumberedTab chrome::MoveTabsToNewWindow
chrome::AddWebContents
""".split())


def added_lines(diff, prefix=""):
    """Use the actual zero-context Git hunk ranges, even after an offset replay."""
    lines = defaultdict(set)
    for row in diff.splitlines():
        if row.startswith("+++ b/"):
            path = prefix + row[6:]
        elif row.startswith("@@ "):
            start, _, count = row.split()[2].partition(",")
            first = int(start)
            lines[path].update(range(first, first + int(count or "1")))
    return lines


def collect(rows, changed):
    # Policy is keyed by the operation and its owning declaration. Reflow,
    # comments, unrelated methods of the same spelling and path moves are free.
    edges = defaultdict(dict)
    declarations = defaultdict(set)
    overrides = set()
    mutations = defaultdict(set)
    classified = set()
    failures = []
    for path, line, caller, kind, name, detail in rows:
        path = path.removeprefix("../../")
        caller = caller.replace("(anonymous namespace)::", "")
        name = name.replace("(anonymous namespace)::", "")
        symbol = name.rsplit("::", 1)[-1]
        owned = path.startswith("tangent/browser/")
        added = line in changed.get(path, ())
        location = f"{path}:{line}"

        def record(group, target=name):
            edges[group][f"{caller} -> {target}"] = location

        if kind == "interface":
            declarations[name].add(location)
        if caller.startswith(GATEWAY):
            method = caller[len(GATEWAY):]
            if kind == "override" and name == "TabListInterface::" + method:
                overrides.add(method)
            if kind == "enum" and name.startswith("tangent::TabListMutation::"):
                mutations[method].add(symbol)
            if kind == "call" and name == GATEWAY + "Classify":
                classified.add(method)

        if kind in ("call", "reference") and (owned or added):
            # The Mojo bindings exist in production, but invoking the recorder
            # requires EnableVizTestApis and terminates an ordinary browser.
            if name in {"viz::mojom::FrameSinkManager::CreateMetricsRecorderForTest",
                        "viz::HostFrameSinkManager::GetFrameSinksMetricsRecorderForTest"}:
                failures.append(f"{location}: Viz test recording is unavailable in production")
            if (caller.startswith("tangent::TangentDownloadsController::") and
                    name == "DownloadCoreService::GetDownloadHistory"):
                failures.append(f"{location}: use InitializeHistory to load deferred downloads")
            if name.startswith("TabStripModel::") and symbol in WRITES:
                record("writers")
                if symbol == "AddToNewSplit" and (
                        caller != "tangent::production::SplitParticipants::Commit" or detail != "2"):
                    failures.append(f"{location}: split requires two explicit participants at Commit")
            if symbol in READS or symbol.startswith(("FindLastActive", "GetLastActiveBrowser",
                                                     "GetActiveBrowser")):
                record("physical")
        if kind == "null-page":
            record("bubbles")
        if path.endswith("render_widget_host_view_cocoa.mm"):
            if kind == "cursor" and name != "fullscreen":
                failures.append(f"{location}: unguarded cursor query")
            if caller == "mouseEvent:" and (kind == "cursor" or name == "NSEventTypeLeftMouseDragged"):
                record("cursor")
        if path.startswith(EXT):
            if kind == "cast" or (kind == "call" and (
                    name in HOST or symbol in HOST or symbol.startswith("ShowSingletonTab"))):
                record("extension-hosts")
        if path.endswith("/tangent_extension_functions.cc"):
            if kind == "handler":
                edges["functions"][f"{name} -> {detail.replace('(anonymous namespace)::', '')}"] = location
            if kind in ("call", "reference") and (
                    name.startswith("tangent::TangentExtensionApi::")
                    or symbol in {"RunTangentExtensionFunctionPreRun", "ExtensionFunctionPreRunHookSlot",
                                  "Refuses"}):
                record("hooks")
        if path.endswith("/video_picture_in_picture_window_controller_impl.cc") and kind == "call":
            if symbol in ("SetAudioMuted", "IsAudioMuted", "IsPlayerMuted", "RequestMute"):
                record("media")
        if path.endswith("/extension_api_adapter.cc") and caller.endswith("::ResolveRequestEventIds"):
            if kind == "call" and symbol in ("LookupIndexedIds", "TabForContents", "IdForTab"):
                record("hooks")
        if added and not owned:
            if kind == "indirect" and symbol in ("tangent_hook", "g_event_id_resolver"):
                record("hooks")
            if kind in ("call", "reference") and name.startswith("tangent::") and (
                    path.startswith(EXT) or symbol in {
                        "FullscreenAccessForPage", "IsFullscreenForPage", "FullscreenPageForWindow", "CursorAfterMove",
                        "PresentationWindowForTab", "PresentUnownedSurface",
                        "IsWindowlessTabOpen", "OpenUrlInLastUsedProfile", "OpenWindowlessTab",
                        "IsTangentLogicalBrowser", "MaybeOpenLinkInSplit", "VisibleWindowForContents",
                        "WindowShowingProfile", "IsNeverATabTarget", "MaybeOpenContextMenuLinkInSplit",
                        "MaybeOpenPeekForNewWindow", "MaybeAddPeekNavigationThrottle",
                        "WatchWebStorePresentation", "BrowserForUnhandledCommand",
                        "InspectedBrowserWindow", "ActivatePresentingViewport", "ResolveCreateTarget",
                        "PresentationBrowserForContents", "ForContents", "ShowRepostFormWarning",
                        "CreateJavaScriptDialog", "HandleQuitConfirmation"
                    } or "Windowless" in name or "Extension" in name):
                record("hooks")
            if (kind == "enum" and name.startswith("WindowOpenDisposition::")) or (
                    kind == "call" and name in {"extensions::ExtensionTabUtil::GetWindowId", "Navigate"}):
                record("hooks")
            if kind == "call" and symbol == "make_unique" and "TangentTabListGateway" in detail:
                record("hooks", "construct TangentTabListGateway")
            if kind in ("call", "field", "enum") and symbol in {
                    "event_ids", "embedder_refusal_", "RunningFunctionForEmbedderRefusal",
                    "SetEventIdResolver", "ActivateTab", "ADD_ACTIVE", "GetActiveTab",
                    "RequestMute", "IsPlayerMuted", "CGWarpMouseCursorPosition",
                    "OnSetMute", "IsMuted", "GetMediaPlayerRemote", "player_id",
                    "RespondNow", "ArgumentList", "frame_tree_node_id", "FromFrameTreeNodeId"}:
                record("hooks")
    for method, locations in declarations.items():
        if len(locations) > 1:
            failures.append(f"TabListInterface::{method}: ambiguous overloads at {sorted(locations)}")
    return edges, set(declarations), overrides, mutations, classified, failures


def check(rows, changed):
    edges, methods, overrides, mutations, classified, failures = collect(rows, changed)
    interface = json.loads((HERE / "tab-list.json").read_text())
    for method in sorted(methods | interface.keys()):
        if method not in methods or method not in interface or method not in overrides:
            failures.append(f"TabListInterface::{method}: require declaration, policy and override")
        elif set(interface[method]) != mutations[method] or bool(interface[method]) != (method in classified):
            failures.append(f"{GATEWAY}{method}: expected Classify for {interface[method]}")
    allowed = defaultdict(set)
    for line in (HERE / "contracts.txt").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        if line.startswith("["):
            group = line[1:-1]
        else:
            allowed[group].add(line)
    for group in sorted(edges.keys() | allowed.keys()):
        for edge in sorted(edges[group].keys() - allowed[group]):
            failures.append(f"{edges[group][edge]}: unreviewed {group} edge {edge}")
        for edge in sorted(allowed[group] - edges[group].keys()):
            failures.append(f"missing {group} edge {edge}")
    return failures
