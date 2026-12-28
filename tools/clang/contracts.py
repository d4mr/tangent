"""Semantic contracts over compiler-resolved declarations in the macOS build."""

from collections import defaultdict
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOWNLOADS = "tangent::TangentDownloadsController::"
GATEWAY = "tangent::TangentTabListGateway::"
MENU_RUN = "tangent::TangentContextMenus::RunContextMenu"
MENU_PREPARE = "tangent::TangentBrowserView::PrepareForNativeContextMenu"
MENU_CLOSE = "tangent::TangentBrowserView::OnNativeContextMenuClosed"
MOUSE_ENTRY = "tangent::gpui_bridge_internal::TangentGpuiApi::window_handle_mouse"
# Source order of resolved calls. The browser tests cover the dynamic effects
# (including capture loss during the call and a missing physical mouse-up).
MENU_STEPS = {
    MENU_RUN: ["tangent::PauseContextMenuPointerMac", MENU_PREPARE, "views::MenuRunner::RunMenuAt"],
    MENU_PREPARE: ["views::Widget::ReleaseCapture"],
    "tangent::TangentContextMenus::FinishTracking": ["base::ScopedClosureRunner::RunAndReset", MENU_CLOSE],
}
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
GetActiveTabModel GetForegroundTabs
GetBrowserWindowInterface FindBrowserWithTab FindBrowserWithWindow
GetActiveContentsWebView GetTopLevelNativeWindow GetActiveIndex WindowToAskIn
IsActivated GetActiveTabIndex GetActiveTabId GetBrowserForTabContents
IdForTab IdForWindowContainingTab SetAudioMuted GetMuteStatus
active_tab_changed RegisterWillBecomeHidden RegisterWillDeactivate
RegisterDidActivate RegisterDidBecomeVisible
""".split())
PHYSICAL_FIELDS = {
    "TabStripSelectionChange::old_contents",
    "TabStripSelectionChange::new_contents",
    "TabStripSelectionChange::old_tab",
    "TabStripSelectionChange::new_tab",
}
PHYSICAL_ENUMERATORS = {
    "BrowserCollection::ForEach",  # Inherited by both collections in Chromium 160.
    "GlobalBrowserCollection::ForEach",
    "ProfileBrowserCollection::ForEach",
}
DIALOG_LIFECYCLE = (
    "chrome/browser/ui/tabs/tab_dialog_manager.cc",
    "chrome/browser/ui/tabs/tab_model.cc",
    "components/web_modal/web_contents_modal_dialog_manager.cc",
)
DIALOG_LIFECYCLE_READS = set("""
IsActivated IsVisible GetBrowserWindowInterface GetActiveWebContents
GetActiveTab GetActiveTabInterface active_index
RegisterWillBecomeHidden RegisterWillDeactivate WillBecomeHidden
""".split())
HOST_BINDING_FILES = (
    "chrome/browser/ui/views/frame/browser_view.cc",
)
# Keep inspecting both files even if an upgrade drops the patch.
SESSION_RESTORE_INFOBAR_FILES = (
    "chrome/browser/ui/views/session_restore_infobar/session_restore_infobar_controller.cc",
    "chrome/browser/ui/views/session_restore_infobar/session_restore_infobar_manager.cc",
)
RESTORE_NOTICE = "session_restore_infobar::SessionRestoreInfoBarManager::"
HOST_BINDING_CALLS = {
    "ContentsWebView::SetWebContents",
    "infobars::InfoBarContainer::ChangeInfoBarManager",
    "InfoBarContainerView::ChangeInfoBarManager",
    "MultiContentsView::SetWebContents",
    "MultiContentsView::EnterSplitView",
    "MultiContentsView::ExitSplitView",
}
HIDDEN_HOST_HIDERS = {
    "tangent::TangentBrowserView::HideIfUndisplayedInternalContents",
    "tangent::TangentBrowserView::OnActiveContentsBindSuppressed",
}
TAB_DIALOG_CALLS = {
    "tabs::TabDialogManager::ShowDialog",
    "tabs::TabDialogManager::CreateAndShowDialog",
    "tabs::TabDialogManager::CreateTabScopedDialog",
}
UNOWNED_PRESENTATION_HOST_GUESS = {
    "tangent::DisplayContextRegistry::All",
    "tangent::DisplayContextRegistry::AllByFocusRecency",
    "tangent::DisplayContextRegistry::ForOwner",
}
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


def collect(rows, changed, *, require_menu=False):
    # Policy is keyed by the operation and its owning declaration. Reflow,
    # comments, unrelated methods of the same spelling and path moves are free.
    edges = defaultdict(dict)
    declarations = defaultdict(set)
    overrides = set()
    mutations = defaultdict(set)
    classified = set()
    failures = []
    menu_calls = defaultdict(list)
    menu_guards = set()
    host_bind_guards = set()
    host_bind_calls = []
    fallback_inputs = set()
    extension_permissions = defaultdict(set)
    profile_factories = {}
    registrations = set()
    factory_calls = defaultdict(set)
    for path, line, caller, kind, name, detail in rows:
        path = path.removeprefix("../../")
        caller = caller.replace("(anonymous namespace)::", "")
        name = name.replace("(anonymous namespace)::", "")
        symbol = name.rsplit("::", 1)[-1]
        owned = path.startswith("tangent/browser/")
        added = line in changed.get(path, ())
        location = f"{path}:{line}"
        # A refused key-system request identifies a document, never a player.
        if path == "tangent/browser/surfaces/tangent_protected_media.cc" and (
                (kind == "override" and name == "content::WebContentsObserver::MediaStartedPlaying")
                or (kind == "call" and name in {
                    "content::WebContents::GetCurrentlyPlayingVideoCount",
                    "content::WebContents::IsCurrentlyAudible"})):
            failures.append(f"{location}: tab playback cannot resolve a key-system refusal")
        # Chromium seals this list before the first profile. A lazy service
        # lookup is too late to construct its factory. Accept a direct call
        # or a module hook (for a factory private to its implementation).
        if (owned and kind == "override" and symbol in {
                "BuildServiceInstanceForBrowserContext", "BuildServiceInstanceFor"}):
            profile_factories[caller.rsplit("::", 1)[0]] = location
        if kind == "call":
            if caller == "ChromeBrowserMainExtraPartsProfiles::EnsureBrowserContextKeyedServiceFactoriesBuilt":
                registrations.add(name)
            if owned and symbol == "GetInstance":
                factory_calls[name].add(caller)
        # The legacy notice starts tracking tabs. The new framework shows
        # it globally. Neither should consume a profile impression.
        if kind == "call" and (
                name == "session_restore_infobar::IncrementInfoBarShownCount" or
                name == RESTORE_NOTICE + "InitTabStripTracker" or
                (caller == RESTORE_NOTICE + "ShowInfoBar" and
                 name == "infobars::BrowserInfoBarManager::ShowGlobally")):
            failures.append(f"{location}: do not show or count the session restore infobar")
        # The WAAP metric survives removal of the startup source. Check even
        # pristine Chromium lines so dropping the patch cannot drop the check.
        if (path == "chrome/browser/sessions/session_restore.cc" and
                caller == "SessionRestoreImpl::FinishedTabCreation"):
            if kind in ("field", "enum"):
                fallback_inputs.add(name)
            if name == "waap::NewWindowCreationSource::kSessionRestoreFallback":
                required = {"SessionRestoreImpl::synchronous_",
                            "BrowserWindowCreateParams::creation_source",
                            "BrowserWindowCreateParams::CreationSource::kStartupCreator"}
                if not required <= fallback_inputs:
                    failures.append(f"{location}: synchronous restore fallback needs the startup window source")
        if path == "tangent/browser/extensions/bundled_extensions.cc" and (
                kind in {"call", "reference"} and
                name == "ToolbarActionsModel::SetActionVisibility"):
            failures.append(f"{location}: bundled defaults cannot write toolbar pins")
        if (caller.startswith("tangent::TangentExtensionsController::") and
                kind == "call" and name.startswith("extensions::ManagementPolicy::")):
            extension_permissions[caller].add(symbol)
        if owned or added:
            if (kind == "call" and symbol == "CurrentNotice" and
                    path == "tangent/browser/update/tangent_updater_mac.mm" and
                    not caller.endswith("PublishNotice")):
                failures.append(f"{location}: the visible update phase is only for publication, "
                                "validate acknowledgement against the installed build")
            if kind == "sparkle-check" and not (
                    path == "tangent/browser/update/tangent_updater_mac.mm" and
                    (caller == "checkForUpdateIfAllowed" or
                     (caller in {"validateMenuItem:", "notice"} and name == "canCheckForUpdates"))):
                failures.append(f"{location}: use Sparkle checks only for checks and downloads, "
                                "keep the staged reply for restart")
            # Registration and shell replacement share the same private ID.
            # This still rejects a new friend that reaches past the passkeys.
            if kind == "field" and (
                    (name == "tangent::DisplayContextRegistry::entries_" and
                     path != "tangent/browser/tabs/display_context.cc") or
                    name == "tangent::TangentBrowserView::viewport_id_" or
                    (name == "tangent::ViewportRegistration::id_" and caller not in {
                        "tangent::ViewportRegistration::id",
                        "tangent::DisplayContextRegistry::RegisterViewport",
                        "tangent::DisplayContextRegistry::ExchangeViewportShells"})):
                failures.append(f"{location}: viewport identity belongs to DisplayContextRegistry")
            if (kind in ("call", "reference") and
                    name == "tangent::DisplayContextRegistry::ExchangeViewportShells" and
                    caller != "tangent::ProfileDeletionWindows::Exchange"):
                failures.append(f"{location}: exchange registrations only through the deletion batch")
            # The Library query and the live transfer stream have different
            # lifetimes. The latter also feeds windows with a closed Library.
            if (kind == "field" and name == DOWNLOADS + "library_open_" and
                    caller in {DOWNLOADS + "RunActivePush", DOWNLOADS + "PushActive"}):
                failures.append(f"{location}: live transfers must reach a closed Library")
            if (kind == "call" and caller in {DOWNLOADS + "PrepareFileMenu",
                                             "tangent::IsCompleteFile"} and
                    name in {"download::DownloadItem::GetMimeType",
                             "base::FilePath::MatchesExtension"}):
                failures.append(f"{location}: file menu eligibility must be independent of type")
            if kind == "native-menu":
                failures.append(f"{location}: route native menus through TangentContextMenus::RunContextMenu")
            if kind == "menu-guard":
                menu_guards.add((path, caller))
            # The pointer leaving moves and presses nothing under a menu.
            if (kind == "indirect" and name == MOUSE_ENTRY and detail != "TANGENT_MOUSE_EXITED" and
                    (path, caller) not in menu_guards):
                failures.append(f"{location}: check trackingContextMenu before forwarding pointer input")
            if kind == "call" and caller in MENU_STEPS and name in MENU_STEPS[caller]:
                menu_calls[caller].append(name)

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

        # These two calls are now stock lines in Chromium 160. Keep checking
        # the extension controller boundary even when a patch moves around it.
        controller_read = (
            (caller == "extensions::TabsCaptureVisibleTabFunction::GetWebContentsForID"
             and name == "extensions::WindowController::GetActiveTab") or
            (caller == "extensions::ChromeExtensionFunctionDetails::GetCurrentWindowController"
             and name == "extensions::WindowController::GetBrowserWindowInterface"))
        if kind in ("call", "reference") and (owned or added or controller_read):
            if (name == "tangent::SpaceRegistry::MoveWindowsForDeletion" and
                    caller != "tangent::SpaceRegistry::OnProfileDeletionTargetReady"):
                failures.append(f"{location}: replace shells only at the profile deletion gateway")
            if (name == "tangent::workspace::WorkspaceCoordinator::TryReplaceViewportShells" and
                    caller != "tangent::ProfileDeletionWindows::Move"):
                failures.append(f"{location}: replace shells only in the checked window batch")
            if (name == "tangent::RecordViewportSessionSpace" and caller not in {
                    "tangent::production::ProjectionSink::ProjectCommittedChange",
                    "tangent::RestoreViewportShell"}):
                failures.append(f"{location}: project shell space through the session writer")
            # The Mojo bindings exist in production, but invoking the recorder
            # requires EnableVizTestApis and terminates an ordinary browser.
            if name in {"viz::mojom::FrameSinkManager::CreateMetricsRecorderForTest",
                        "viz::HostFrameSinkManager::GetFrameSinksMetricsRecorderForTest"}:
                failures.append(f"{location}: Viz test recording is unavailable in production")
            if (caller.startswith("tangent::TangentDownloadsController::") and
                    name == "DownloadCoreService::GetDownloadHistory"):
                failures.append(f"{location}: use InitializeHistory to load deferred downloads")
            # PresentUnownedSurface must resolve the surface's own tab, never
            # infer a tab from whichever viewport currently presents the host.
            if (caller == "tangent::surfaces::PresentUnownedSurface" and
                    name in UNOWNED_PRESENTATION_HOST_GUESS):
                failures.append(
                    f"{location}: PresentUnownedSurface must resolve the surface's own tab, never guess from a host")
            # UpdateWebContentsVisibility(HIDDEN) is dropped before
            # did_first_set_visible_ on freshly created foreground contents;
            # hidden-host birth/activation hiders must use WasHidden().
            if (caller in HIDDEN_HOST_HIDERS and
                    symbol == "UpdateWebContentsVisibility"):
                failures.append(
                    f"{location}: use WasHidden() in hidden-host hiders; UpdateWebContentsVisibility(HIDDEN) drops before first show")
            # A capture-lost notification only clears Views bookkeeping.
            # The widget owns the native event monitor. Require the shared
            # handoff even through aliases, macros and added Chromium code.
            if name == "views::MenuRunner::RunMenuAt" and caller != MENU_RUN:
                failures.append(f"{location}: route native menus through TangentContextMenus::RunContextMenu")
            if (name in {"views::View::OnMouseCaptureLost",
                         "views::internal::RootView::OnMouseCaptureLost"} and
                    not caller.endswith("::OnMouseCaptureLost")):
                failures.append(f"{location}: use Widget::ReleaseCapture, never fake capture loss")
            if name.startswith("TabStripModel::") and symbol in WRITES:
                record("writers")
                if path.startswith("tangent/browser/sync/"):
                    failures.append(f"{location}: sync may report tabs but cannot mutate a local strip")
                if symbol == "AddToNewSplit" and (
                        caller != "tangent::production::SplitParticipants::Commit" or detail != "2"):
                    failures.append(f"{location}: split requires two explicit participants at Commit")
            if (symbol in READS or name in PHYSICAL_ENUMERATORS or
                    symbol.startswith(("FindLastActive", "GetLastActiveBrowser",
                                       "GetActiveBrowser"))):
                record("physical")
        if kind == "field" and (owned or added) and name in PHYSICAL_FIELDS:
            record("physical")
        if kind == "null-page":
            record("bubbles")
        if kind == "untyped-bubble":
            record("untyped-bubbles", detail.replace("(anonymous namespace)::", "") or name)
        if kind == "untyped-dialog":
            record("tab-dialogs", detail.replace("(anonymous namespace)::", "") or name)
        if kind == "anchor-id":
            record("tab-dialogs", name)
        if kind in ("call", "reference") and name in TAB_DIALOG_CALLS:
            record("tab-dialogs")
        if path in DIALOG_LIFECYCLE and kind in ("call", "reference") and symbol in DIALOG_LIFECYCLE_READS:
            record("dialog-lifecycle")
        if path in HOST_BINDING_FILES and kind in ("call", "reference"):
            if symbol == "ShouldBindActiveContentsToBrowserView":
                host_bind_guards.add(caller)
            elif name in HOST_BINDING_CALLS and not caller.endswith("::~BrowserView"):
                host_bind_calls.append((caller, name, location))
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
        if controller_read and kind == "call" and symbol == "GetActiveTab":
            record("hooks")
        if added and not owned:
            if kind == "indirect" and symbol in ("tangent_hook", "g_event_id_resolver"):
                record("hooks")
            if kind in ("call", "reference") and name.startswith("tangent::") and (
                    path.startswith(EXT) or name.startswith("tangent::ExternalLinkTarget::") or symbol in {
                        "FullscreenAccessForPage", "IsFullscreenForPage", "FullscreenPageForWindow",
                        "LetTwoFingersMoveDocumentPip", "BeginPinch", "IsInViewportWindow",
                        "PresentationWindowForTab", "PresentUnownedSurface",
                        "IsWindowlessTabOpen", "OpenUrlInLastUsedProfile", "OpenWindowlessTab",
                        "IsPagePopup", "OpenPagePopup",
                        "IsTangentLogicalBrowser", "MaybeOpenLinkInSplit", "VisibleWindowForContents",
                        "WindowShowingProfile", "IsNeverATabTarget", "MaybeOpenContextMenuLinkInSplit",
                        "MaybeOpenPeekForNewWindow", "MaybeAddPeekNavigationThrottle",
                        "WatchWebStorePresentation", "BrowserForUnhandledCommand",
                        "InspectedBrowserWindow", "ActivatePresentingViewport", "ResolveCreateTarget",
                        "PresentationBrowserForContents", "ForContents", "ShowRepostFormWarning",
                        "CreateJavaScriptDialog", "HandleQuitConfirmation"
                    } or "Windowless" in name or "Extension" in name):
                record("hooks")
            if (kind == "enum" and name.startswith(("WindowOpenDisposition::", "ui::mojom::WindowOpenDisposition::"))) or (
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
    for caller, reads in extension_permissions.items():
        if "UserMayModifySettings" in reads and "MustRemainInstalled" not in reads:
            failures.append(f"{caller}: extension cards need separate removal policy")
    for factory, location in profile_factories.items():
        getter = factory + "::GetInstance"
        if getter not in registrations and registrations.isdisjoint(factory_calls[getter]):
            failures.append(f"{location}: register {factory} before profile creation")
    for caller, target, location in host_bind_calls:
        if caller not in host_bind_guards:
            edges["host-binding"][f"{caller} -> {target}"] = location
    if require_menu:
        for caller, steps in MENU_STEPS.items():
            if menu_calls[caller] != steps:
                failures.append(f"{caller}: expected menu handoff in order: {', '.join(steps)}")
    for method, locations in declarations.items():
        if len(locations) > 1:
            failures.append(f"TabListInterface::{method}: ambiguous overloads at {sorted(locations)}")
    return edges, set(declarations), overrides, mutations, classified, failures


def check(rows, changed):
    edges, methods, overrides, mutations, classified, failures = collect(rows, changed, require_menu=True)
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
