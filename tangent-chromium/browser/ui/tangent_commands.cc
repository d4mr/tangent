// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/tangent_commands.h"

#include "base/functional/callback.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "build/build_config.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/sessions/core/session_id.h"
#include "tangent/browser/session/tangent_tab_restore_scope.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent_gpui.h"
#include "ui/views/view_utils.h"

namespace tangent {

namespace {

// These commands act on the physical window the user can see. Everything
// else acts on browser/profile/tab/page state and therefore follows the
// displayed WebContents to its owning Browser.
bool IsVisibleWindowCommand(int command_id) {
  switch (command_id) {
  // New Window is a window-level command with no tab/page context: it must
  // execute on the viewport shell even when the viewport has no committed
  // owner (Landing, empty space, profile still loading). Routing it through
  // the displayed-context seam would fail closed there and eat Cmd+N.
  case IDC_NEW_WINDOW:
  case IDC_CLOSE_WINDOW:
  case IDC_FULLSCREEN:
  case IDC_NAME_WINDOW:
  case IDC_MINIMIZE_WINDOW:
  case IDC_MAXIMIZE_WINDOW:
#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_WIN)
  case IDC_RESTORE_WINDOW:
#endif
  case IDC_TOGGLE_FULLSCREEN_TOOLBAR:
  case IDC_EXIT:
  // Pane cycling moves the keyboard between this window's own regions (GPUI
  // chrome, page, devtools dock); the hidden owner's window has none a
  // person can see.
  case IDC_FOCUS_NEXT_PANE:
  case IDC_FOCUS_PREVIOUS_PANE:
    return true;
  default:
    return false;
  }
}

// These commands act on the page the viewport shows, which is its attached Peek
// while one is up (peek.md, "Command routing"). Tab, window and profile
// commands never do: a Peek is not a tab. Neither do commands that open a tab,
// window or sheet on their Browser (View Source, Save Page, DevTools): a Peek
// host holds exactly one tab and has no visible window.
bool IsPeekPageCommand(int command_id) {
  switch (command_id) {
  case IDC_BACK:
  case IDC_FORWARD:
  case IDC_RELOAD:
  case IDC_RELOAD_BYPASSING_CACHE:
  case IDC_RELOAD_CLEARING_CACHE:
  case IDC_STOP:
  case IDC_FIND:
  case IDC_FIND_NEXT:
  case IDC_FIND_PREVIOUS:
  case IDC_ZOOM_PLUS:
  case IDC_ZOOM_NORMAL:
  case IDC_ZOOM_MINUS:
  case IDC_PRINT:
  case IDC_BASIC_PRINT:
    return true;
  default:
    return false;
  }
}

TangentBrowserView *TangentViewOf(Browser *browser) {
  BrowserView *view =
      browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

// The viewport Browser whose attached Peek `browser` hosts, or null
// (TangentBrowserView::ShowingPeekHost).
Browser *ViewportShowingPeekHost(Browser *browser) {
  TangentBrowserView *viewport_view =
      TangentBrowserView::ShowingPeekHost(browser);
  return viewport_view ? BrowserForInterface(viewport_view->browser())
                       : nullptr;
}

base::RepeatingCallback<void(Profile *)> &AppMenuProfileFollower() {
  static base::NoDestructor<base::RepeatingCallback<void(Profile *)>> follower;
  return *follower;
}

} // namespace

namespace {

base::RepeatingCallback<void(Browser *, int)> &BrowserCommandEntryObserver() {
  static base::NoDestructor<base::RepeatingCallback<void(Browser *, int)>>
      observer;
  return *observer;
}

// The TangentBrowserView that fields `browser`'s commands: its viewport's,
// including the viewport showing the attached Peek `browser` hosts.
TangentBrowserView *CommandViewFor(Browser *browser) {
  if (!browser) {
    return nullptr;
  }
  DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(browser);
  if (context.viewport_id.empty()) {
    context = DisplayContextRegistry::GetInstance()->ForOwner(browser);
  }
  Browser *viewport_browser = context.viewport_browser
                                  ? context.viewport_browser.get()
                                  : ViewportShowingPeekHost(browser);
  return TangentViewOf(viewport_browser ? viewport_browser : browser);
}

} // namespace

bool MaybeHandleBrowserCommand(Browser *browser, int command_id) {
  VLOG(1) << "Tangent: MaybeHandleBrowserCommand id=" << command_id;
  if (BrowserCommandEntryObserver()) {
    BrowserCommandEntryObserver().Run(browser, command_id);
  }
  TangentBrowserView *tangent_view = CommandViewFor(browser);
  return tangent_view && tangent_view->HandleBrowserCommand(command_id);
}

bool MaybeHandleBrowserCommand(BrowserWindowInterface *browser,
                               int command_id) {
  return MaybeHandleBrowserCommand(BrowserForInterface(browser), command_id);
}

bool MaybeHandleAppMenuCommand(int command_id) {
  // App-menu commands have no initiating tab. Use the focused viewport,
  // then its most recent live predecessor, including a Landing window.
  Browser *target = nullptr;
  for (const auto &context : DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    Browser *viewport = context.viewport_browser.get();
    if (!viewport || viewport->IsDeleteScheduled()) {
      continue;
    }
    auto *view = TangentViewOf(viewport);
    if (view && view->RunsTangentCommands()) {
      target = viewport;
      break;
    }
  }
  if (!target) {
    return false;
  }
  if (target->GetWindow()) {
    target->GetWindow()->Activate();
  }
  return MaybeHandleBrowserCommand(target, command_id);
}

bool RunsTangentCommands(Browser *browser) {
  TangentBrowserView *tangent_view = CommandViewFor(browser);
  return tangent_view && tangent_view->RunsTangentCommands();
}

bool CommandActs(Browser *browser, int command_id) {
  TangentBrowserView *tangent_view = CommandViewFor(browser);
  return !tangent_view || tangent_view->CommandActs(command_id);
}

bool CommandReachesPeek(int command_id) {
  // Close Tab dismisses it.
  return command_id == IDC_CLOSE_TAB || IsPeekPageCommand(command_id);
}

void SetBrowserCommandEntryObserverForTesting(
    base::RepeatingCallback<void(Browser *, int)> observer) {
  BrowserCommandEntryObserver() = std::move(observer);
}

bool IsTangentOwnCommand(int command_id) {
  return command_id >= TANGENT_COMMAND_TANGENT_FIRST &&
         command_id <= TANGENT_COMMAND_TANGENT_LAST;
}

Browser *BrowserForUnhandledCommand(Browser *browser, int command_id) {
  if (!browser) {
    return browser;
  }
  DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(browser);
  if (context.viewport_id.empty()) {
    context = DisplayContextRegistry::GetInstance()->ForOwner(browser);
  }
  if (context.viewport_id.empty()) {
    // An attached Peek's host belongs to the viewport showing it: route the
    // command as that viewport would, which hands page commands back to
    // this host (the controller re-enters here after the redirect below).
    if (Browser *viewport = ViewportShowingPeekHost(browser)) {
      return BrowserForUnhandledCommand(viewport, command_id);
    }
  }
  if (context.viewport_id.empty() && IsInternalBrowser(browser)) {
    // Parking/presenter Browsers are never autonomous command targets. A
    // missing viewport context means the command is stale or ownerless, not
    // that it may execute against the internal Browser itself.
    return nullptr;
  }
  if (IsVisibleWindowCommand(command_id)) {
    return context.viewport_browser ? context.viewport_browser.get() : browser;
  }
  // Every tab/page/profile command follows the displayed context. This is a
  // topology rule, not a shortcut allowlist, so commands introduced upstream
  // inherit correct cross-profile routing automatically.
  if (!context.viewport_id.empty()) {
    if (!DisplayContextRegistry::GetInstance()->IsCommitted(context)) {
      return nullptr;
    }
    // Page commands act on the viewport's attached Peek when one is up.
    if (IsPeekPageCommand(command_id)) {
      TangentBrowserView *viewport_view = TangentViewOf(
          context.viewport_browser ? context.viewport_browser.get() : browser);
      if (const std::optional<TangentBrowserView::AttachedPeek> peek =
              viewport_view ? viewport_view->AttachedPeekPage()
                            : std::nullopt) {
        return peek->host;
      }
    }
    // Tab/page commands act on the Browser whose TabStripModel physically holds
    // the displayed contents: the committed space host normally, the profile's
    // FAVORITES host for a displayed favorite — routing to the space host there
    // reaches its stale active tab (Cmd+R on a favorite).
    if (context.contents_host) {
      return context.contents_host;
    }
    if (TangentWorkspaceService::GetInstance()->DisplayedTabIsFavorite(
            context.viewport_id)) {
      // A committed favorite display with no physical host is an
      // inconsistency: fail closed rather than reach the space host.
      return nullptr;
    }
    // Landing/empty space: the committed space host still fields the
    // command (e.g. new tab into the empty space).
    return context.owner_browser;
  }
  // No display context on a non-internal Browser: fail closed. Executing on
  // `browser` here would run the command against the viewport shell profile
  // (tab-model.md, "falling back to the viewport shell profile").
  return nullptr;
}

bool ShouldExecuteWithoutSelectedTab(int command_id) {
  if (IsVisibleWindowCommand(command_id)) {
    return true;
  }
  // These run on the displayed space's host, which is empty in a space without
  // a page, and take only its profile. They open a window or a tab of their
  // own. A command left out of here that the menus offer in such a space does
  // nothing when it's pressed.
  switch (command_id) {
    case IDC_RESTORE_TAB:
    case IDC_NEW_INCOGNITO_WINDOW:
    case IDC_NEW_ISOLATED_WINDOW:
    case IDC_OPEN_FILE:
    case IDC_CLEAR_BROWSING_DATA:
    case IDC_MANAGE_EXTENSIONS:
    case IDC_HELP_PAGE_VIA_MENU:
    case IDC_TASK_MANAGER:
    case IDC_TASK_MANAGER_MAIN_MENU:
      return true;
    default:
      return false;
  }
}

bool ShouldUseCloseTabAccelerator(gfx::NativeWindow window) {
  BrowserWindowInterface *browser =
      GlobalBrowserCollection::GetInstance()->FindBrowserWithWindow(window);
  if (!browser || browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
      browser->IsDeleteScheduled()) {
    return false;
  }
  Browser *physical = tangent::BrowserForInterface(browser);
  BrowserView *view =
      physical ? BrowserView::GetBrowserViewForBrowser(physical) : nullptr;
  TangentBrowserView *tangent_view =
      view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
  return tangent_view && tangent_view->has_gpui_bridge();
}

bool ShouldKeepEmptyWindowOpen(Browser *browser) {
  if (browser_shutdown::IsTryingToQuit()) {
    // Permanent space hosts are long-lived only while the application is
    // running. Once Chromium has committed to an orderly process shutdown,
    // keeping an emptied host alive prevents BrowserList from reaching zero
    // and strands the process after the visible viewport has disappeared.
    return false;
  }
  if (IsInternalBrowser(browser)) {
    // Parking and presenter Browsers are ownership containers. Their strips
    // are allowed to be empty without destroying the container or surfacing a
    // profile picker on the next activation.
    return true;
  }
  BrowserView *view = BrowserView::GetBrowserViewForBrowser(browser);
  if (!view) {
    return false;
  }
  TangentBrowserView *tangent_view =
      views::AsViewClass<TangentBrowserView>(view);
  if (!tangent_view) {
    return false;
  }
  // Ghost mode (a donated last tab) always keeps the donor window. Under the no-NTP flag, ANY zero-tab window stays open in the empty state
  // instead of closing — but only with a live GPUI bridge (otherwise there is
  // no empty surface and the window would be an invisible zombie; mirrors the
  // !gpui_handle_ bail in SyncRemoteActiveOverlay).
  // Headless per-profile home browsers (cross-profile view transplant) carry
  // NO GPUI bridge by design (never created: AddedToWidget early-returns for
  // internal roles — the old MarkHeadlessHomeBrowser teardown is gone), but
  // a home whose strip empties must stay resident: the visible window may still
  // display one of its profile's spaces (settling into that space's empty
  // Landing), and the next tab open / transplant reuses the home instead of
  // recreating it. It is deliberately invisible, so the zombie concern above
  // does not apply.
  return tangent_view->ghost_active() ||
         tangent_view->is_headless_home_browser() ||
         tangent_view->has_gpui_bridge();
}

namespace {
int g_quit_before_unload_scans = 0;
}  // namespace

ScopedQuitBeforeUnloadScan::ScopedQuitBeforeUnloadScan() {
  ++g_quit_before_unload_scans;
}

ScopedQuitBeforeUnloadScan::~ScopedQuitBeforeUnloadScan() {
  --g_quit_before_unload_scans;
}

bool ShouldSkipUnloadEventsOnClose(const Browser *browser) {
  if (!browser || !IsInternalBrowser(browser)) {
    return false;
  }
  if (g_quit_before_unload_scans > 0) {
    const auto role = GetInternalBrowserRole(browser->GetSessionID().id());
    return (role != InternalBrowserRole::kSpace &&
            role != InternalBrowserRole::kFavoritesHost) ||
           !TangentWorkspaceService::GetInstance()->HasQuitPresentationWindow();
  }
  // Decision point: this internal Browser's tabs close without beforeunload/
  // unload. Its window can never show a confirmation dialog, and a queued
  // app-modal beforeunload dialog on a never-shown window stalls Quit forever
  // with no timeout (RunBeforeUnloadConfirm stops every beforeunload timer).
  VLOG(1) << "Tangent: skipping unload events on close for internal browser"
          << " session_id=" << browser->GetSessionID().id() << " role="
          << static_cast<int32_t>(
                 GetInternalBrowserRole(browser->GetSessionID().id()));
  return true;
}

bool DivertProfileDeletion(const base::FilePath &profile_dir,
                           base::OnceCallback<void(Profile *)> &callback,
                           ProfileMetrics::ProfileDelete deletion_source,
                           const base::RepeatingCallback<bool()>& authorize) {
  return SpaceRegistry::GetInstance()->DivertProfileDeletion(
      profile_dir, callback, deletion_source, authorize);
}

Profile *AppMenuProfileForWindow(BrowserWindowInterface *browser) {
  if (!browser) {
    return nullptr;
  }
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(
          tangent::BrowserForInterface(browser));
  return context.profile ? context.profile.get() : browser->GetProfile();
}

void SetAppMenuProfileFollower(
    base::RepeatingCallback<void(Profile *)> follower) {
  AppMenuProfileFollower() = std::move(follower);
}

void FollowDisplayedProfileForAppMenus(Profile *profile) {
  if (profile && AppMenuProfileFollower()) {
    AppMenuProfileFollower().Run(profile);
  }
}

bool RestoreClosedEntryForBrowser(BrowserWindowInterface *browser) {
  Browser *physical = tangent::BrowserForInterface(browser);
  if (!physical) {
    return false;
  }
  DisplayContextRegistry *registry = DisplayContextRegistry::GetInstance();
  DisplayContext context = registry->ForViewport(physical);
  if (context.viewport_id.empty()) {
    context = registry->ForOwner(physical);
  }
  if (!context.viewport_id.empty()) {
    RestoreMostRecentClosedEntryForSpace(context.viewport_id);
    return true;
  }
  RestoreClosedEntry(physical->GetProfile(), SessionID::InvalidValue());
  return true;
}

} // namespace tangent
