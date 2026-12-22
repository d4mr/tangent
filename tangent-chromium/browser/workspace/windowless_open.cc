// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/windowless_open.h"

#include <algorithm>
#include <memory>
#include <optional>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/ref_counted.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/navigator/browser_navigator.h"
#include "chrome/browser/ui/navigator/browser_navigator_params.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/profile_key.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/base/base_window.h"
#include "ui/base/window_open_disposition.h"

namespace tangent {

namespace {

// Where an open lands: the window that shows it and that window's space.
struct OpenTarget {
  std::string viewport_id;
  std::string space_id;
  std::string profile_key;
  // The favorite a page's pop-up goes back to; empty for any other open.
  std::string popup_opener_tab_id;
};

// The decision point (docs/tab-model.md "Opens that name no window"). An
// open that names a window with a committed space lands in that space: a
// window acts for the profile it shows, as its menus do. Otherwise the most
// recently focused committed context showing `profile`, matched by the
// profile the window SHOWS (its committed space's), never by the shell's own
// Browser profile; with `include_related`, a profile with the same original
// profile matches too. Null when none does.
std::optional<DisplayContext> ContextShowing(
    Profile* profile,
    bool include_related,
    const BrowserWindowInterface* named = nullptr) {
  std::optional<DisplayContext> chosen;
  for (DisplayContext& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    if (!context.viewport_browser || context.space_id.empty()) {
      continue;
    }
    if (named && context.viewport_browser.get() == named) {
      return std::move(context);
    }
    if (!chosen && profile &&
        (ProfileOwnsRuntimeKey(profile, context.profile_key) ||
         (include_related && context.profile &&
          context.profile->GetOriginalProfile() ==
              profile->GetOriginalProfile()))) {
      chosen = std::move(context);
    }
  }
  return chosen;
}

// The space's host, alive and in the space's profile, or null. A write: a
// host that is attempting to close takes no new tab.
Browser* LiveHostFor(const OpenTarget& target) {
  Browser* host =
      TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
          target.space_id);
  if (!host || host->IsDeleteScheduled() ||
      host->capabilities()->IsAttemptingToCloseBrowser() ||
      !ProfileOwnsRuntimeKey(host->GetProfile(), target.profile_key)) {
    return nullptr;
  }
  return host;
}

// Modified link clicks arrive through OpenURLFromTab, bypassing the
// CanCreateWindow hook for Peek. The favorite's host owns the source page
// but has no space of its own for the new tab.
bool IsFavoriteBackgroundOpen(const NavigateParams& params) {
  return params.disposition ==
             ui::mojom::WindowOpenDisposition::kNewBackgroundTab &&
         params.browser && params.source_contents &&
         GetInternalBrowserRole(params.browser->GetSessionID().id()) ==
             InternalBrowserRole::kFavoritesHost;
}

bool IsTabDisposition(WindowOpenDisposition disposition) {
  switch (disposition) {
    case ui::mojom::WindowOpenDisposition::kCurrentTab:
    case ui::mojom::WindowOpenDisposition::kSingletonTab:
    case ui::mojom::WindowOpenDisposition::kSwitchToTab:
    case ui::mojom::WindowOpenDisposition::kNewForegroundTab:
    case ui::mojom::WindowOpenDisposition::kNewBackgroundTab:
    case ui::mojom::WindowOpenDisposition::kNewSplitView:
      return true;
    default:
      return false;
  }
}

// Opens waiting for a window to show their space: a window opened for them,
// or a window that was still committing its first space when an open named
// it. Later opens of the same profile join the same wait, so a burst of links
// opens one window. Each open is already in the space's host; the window
// displays the last foreground one once it commits.
struct WaitingWindow {
  std::string viewport_id;
  std::string profile_key;
  std::string space_id;
  std::string present_tab_id;
  bool show_window = false;
};

std::vector<WaitingWindow>& WaitingWindows() {
  static base::NoDestructor<std::vector<WaitingWindow>> waiting;
  return *waiting;
}

WaitingWindow* WaitingFor(const std::string& viewport_id) {
  std::vector<WaitingWindow>& waiting = WaitingWindows();
  const auto it =
      std::ranges::find(waiting, viewport_id, &WaitingWindow::viewport_id);
  return it == waiting.end() ? nullptr : &*it;
}

void PresentInViewport(const OpenTarget& target,
                       const std::string& tab_id,
                       bool show_window) {
  workspace::TabTarget tab{workspace::ProfileKey(target.profile_key),
                           workspace::TabId(tab_id)};
  TangentWorkspaceService::GetInstance()->SelectTab(
      target.viewport_id, std::move(tab),
      base::BindOnce(
          [](std::string viewport_id, bool show_window,
             workspace::TabSelectionOutcome outcome) {
            if (outcome != workspace::TabSelectionOutcome::kSelected) {
              LOG(WARNING) << "tangent-diag: windowless open stays in its "
                              "space host; selecting it failed outcome="
                           << static_cast<int>(outcome);
              return;
            }
            Browser* viewport =
                show_window ? DisplayContextRegistry::GetInstance()
                                  ->ViewportBrowserById(viewport_id)
                            : nullptr;
            if (viewport && viewport->GetWindow()) {
              viewport->GetWindow()->Show();
            }
          },
          target.viewport_id, show_window));
}

// Displays a tab the open put in the target space's host: now when the
// window shows that space, or once it commits it when the window waits to.
// A window that moved on keeps its space, and the tab stays in its own.
void PresentWhenShown(const OpenTarget& target,
                      const std::string& tab_id,
                      bool show_window) {
  if (TangentWorkspaceService::GetInstance()->CommittedSpaceId(
          target.viewport_id) == target.space_id) {
    PresentInViewport(target, tab_id, show_window);
  } else if (WaitingWindow* window = WaitingFor(target.viewport_id)) {
    window->present_tab_id = tab_id;
    window->show_window = show_window;
  }
}

// Inserts into `host` (the target space's) in the background and presents.
base::WeakPtr<content::NavigationHandle> OpenInHost(NavigateParams* params,
                                                    const OpenTarget& target,
                                                    Browser* host) {
  const bool foreground =
      params->disposition != ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  const bool show_window =
      params->window_action == NavigateParams::WindowAction::kShowWindow;
  params->browser = host;
  params->initiating_profile = host->GetProfile();
  if (params->disposition == ui::mojom::WindowOpenDisposition::kSwitchToTab) {
    params->disposition = ui::mojom::WindowOpenDisposition::kSingletonTab;
  }
  if (params->disposition != ui::mojom::WindowOpenDisposition::kSingletonTab) {
    // A new tab, whatever was asked (a split is opened from the window).
    params->disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
    params->tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;
  }
  // The host's window is never shown; the viewport is, below.
  params->window_action = NavigateParams::WindowAction::kNoAction;
  base::WeakPtr<content::NavigationHandle> handle = Navigate(params);
  content::WebContents* contents = params->navigated_or_inserted_contents;
  if (contents && foreground && !target.popup_opener_tab_id.empty()) {
    // A favorite is never a pane, so this shows as a tab.
    TangentWorkspaceService::GetInstance()->PresentPagePopup(
        target.viewport_id,
        {workspace::ProfileKey(target.profile_key),
         workspace::TabId(target.popup_opener_tab_id)},
        workspace::TabId(
            TangentTabId::GetOrCreate(contents).AsLowercaseString()),
        /*may_split=*/false);
  } else if (contents && foreground) {
    PresentWhenShown(
        target, TangentTabId::GetOrCreate(contents).AsLowercaseString(),
        show_window);
  }
  return handle;
}

// The open's space host was prepared on a later task, after the
// coordinator's receipt (never inside its reducer). The target is
// re-checked: a window that neither shows nor awaits the space drops it.
void OpenAfterHostPrepared(std::unique_ptr<NavigateParams> params,
                           OpenTarget target,
                           workspace::Status status) {
  Browser* host = status == workspace::Status::kOk ? LiveHostFor(target)
                                                   : nullptr;
  if (!host || (TangentWorkspaceService::GetInstance()->CommittedSpaceId(
                    target.viewport_id) != target.space_id &&
                !WaitingFor(target.viewport_id))) {
    LOG(WARNING) << "tangent-diag: windowless open dropped; space "
                 << target.space_id << " has no live host or left its window";
    return;
  }
  // Raw pointers captured before the host was prepared are not trusted
  // across tasks.
  params->source_contents = nullptr;
  params->opener = nullptr;
  OpenInHost(params.get(), target, host);
}

// An open whose space host EnsureSpaceHost prepares. `answered_now` is the
// receipt when it came before EnsureSpaceHost returned.
struct HostPreparation : base::RefCounted<HostPreparation> {
  OpenTarget target;
  bool returned = false;
  std::optional<workspace::Status> answered_now;
  std::unique_ptr<NavigateParams> params;

 private:
  friend class base::RefCounted<HostPreparation>;
  ~HostPreparation() = default;
};

// Lands the open in the target space's host, preparing the host when the
// space has none. For a loaded profile whose session restore has run, the
// coordinator prepares it on this task, so the open lands now and a caller
// that reads the new contents (CDP Target.createTarget, an extension's
// tabs.create) gets it. Otherwise it lands on a later task and this
// returns null.
base::WeakPtr<content::NavigationHandle> OpenInSpace(NavigateParams* params,
                                                     const OpenTarget& target) {
  if (Browser* host = LiveHostFor(target)) {
    return OpenInHost(params, target, host);
  }
  auto preparation = base::MakeRefCounted<HostPreparation>();
  preparation->target = target;
  TangentWorkspaceService::GetInstance()->EnsureSpaceHost(
      target.space_id,
      base::BindOnce(
          [](scoped_refptr<HostPreparation> preparation,
             workspace::Status status) {
            if (!preparation->returned) {
              preparation->answered_now = status;
              return;
            }
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(&OpenAfterHostPrepared,
                               std::move(preparation->params),
                               preparation->target, status));
          },
          preparation));
  preparation->returned = true;
  if (!preparation->answered_now) {
    preparation->params = std::make_unique<NavigateParams>(std::move(*params));
    return nullptr;
  }
  Browser* host = *preparation->answered_now == workspace::Status::kOk
                      ? LiveHostFor(target)
                      : nullptr;
  if (!host) {
    LOG(WARNING) << "tangent-diag: windowless open dropped; space "
                 << target.space_id << " has no live host";
    return nullptr;
  }
  return OpenInHost(params, target, host);
}

// The viewport `browser` is, registered or still committing its first
// space; empty for any other Browser.
std::string ViewportIdOf(const BrowserWindowInterface* browser) {
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    if (browser && context.viewport_browser.get() == browser) {
      return context.viewport_id;
    }
  }
  return std::string();
}

// The waiting window committed (or failed to commit) its space, and displays
// the open it waited for.
void ShowInWaitingWindow(std::string viewport_id,
                         workspace::SelectionOutcome outcome) {
  std::vector<WaitingWindow>& waiting = WaitingWindows();
  const auto it =
      std::ranges::find(waiting, viewport_id, &WaitingWindow::viewport_id);
  if (it == waiting.end()) {
    return;
  }
  WaitingWindow window = std::move(*it);
  waiting.erase(it);
  if (outcome != workspace::SelectionOutcome::kCommitted ||
      TangentWorkspaceService::GetInstance()->CommittedSpaceId(viewport_id) !=
          window.space_id) {
    LOG(WARNING) << "tangent-diag: windowless opens stay in space "
                 << window.space_id << "; their window did not show it "
                 << "outcome=" << static_cast<int>(outcome);
    return;
  }
  if (!window.present_tab_id.empty()) {
    PresentInViewport({viewport_id, window.space_id, window.profile_key},
                      window.present_tab_id, window.show_window);
  }
}

// No window shows the profile, so a window shows its last-used space and the
// open lands there. An Incognito profile gets a new Incognito window, which is
// its own space's host.
base::WeakPtr<content::NavigationHandle> OpenWhenAWindowShows(
    NavigateParams* params,
    const BrowserWindowInterface* named,
    bool force_new_window) {
  Profile* profile = params->initiating_profile;
  if (profile->IsOffTheRecord()) {
    params->browser = chrome::OpenEmptyWindow(
        profile, /*should_trigger_session_restore=*/false);
    if (!params->browser) {
      LOG(ERROR) << "tangent-diag: windowless open dropped; no Incognito "
                    "window could be opened";
      return nullptr;
    }
    return Navigate(params);
  }
  const std::string profile_key = ProfileRuntimeKey(profile);
  std::vector<WaitingWindow>& waiting = WaitingWindows();
  if (!force_new_window) {
    const auto joined =
        std::ranges::find(waiting, profile_key, &WaitingWindow::profile_key);
    if (joined != waiting.end()) {
      return OpenInSpace(params,
                         {joined->viewport_id, joined->space_id, profile_key});
    }
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string space_id = service->LastUsedSpaceId(profile_key);
  // A named window still committing its first space (a link that launched
  // Tangent) shows the open instead of a second window.
  std::string viewport_id = force_new_window ? std::string() : ViewportIdOf(named);
  VLOG(1) << "tangent-diag: windowless open waits for space " << space_id
          << " in " << (viewport_id.empty() ? "a new window" : viewport_id);
  BrowserWindowInterface* new_viewport = nullptr;
  if (viewport_id.empty() && !space_id.empty()) {
    new_viewport = chrome::OpenEmptyWindow(
        profile, /*should_trigger_session_restore=*/false);
    viewport_id = ViewportIdOf(new_viewport);
  }
  if (space_id.empty() || viewport_id.empty()) {
    LOG(ERROR) << "tangent-diag: windowless open dropped; profile "
               << profile_key << " has no space, or no window could open";
    return nullptr;
  }
  waiting.push_back({viewport_id, profile_key, space_id});
  service->SelectSpace(
      viewport_id, space_id,
      base::BindOnce(
          [](std::string viewport_id, workspace::SelectionOutcome outcome) {
            if (!WaitingFor(viewport_id)) {
              return;
            }
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE, base::BindOnce(&ShowInWaitingWindow,
                                          std::move(viewport_id), outcome));
          },
          viewport_id));
  if (service->CommittedSpaceId(viewport_id) == space_id) {
    std::erase_if(waiting, [&](const WaitingWindow& w) {
      return w.viewport_id == viewport_id;
    });
  }
  auto handle = OpenInSpace(params, {viewport_id, space_id, profile_key});
  if (force_new_window && new_viewport) {
    params->browser = new_viewport;
  }
  return handle;
}

// The Tangent host a page's tab lives in, when its pop-ups open as tabs.
Browser* PopupOpenerHost(content::WebContents* source) {
  tabs::TabInterface* tab =
      source && !source->IsBeingDestroyed()
          ? tabs::TabInterface::MaybeGetFromContents(source)
          : nullptr;
  BrowserWindowInterface* window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  return window &&
                 (IsInternalBrowser(window) || IsEphemeralViewportBrowser(window))
             ? BrowserForInterface(window)
             : nullptr;
}

// A saved split's panes are its rows, so nothing else may join it.
bool IsSavedSplitPane(const workspace::TabTarget& pane) {
  const auto live = TangentWorkspaceService::GetInstance()->Resolve(pane);
  if (!live || !live.space_id) {
    return false;
  }
  TangentSavedTabBridge* bridge =
      TangentSavedTabBridge::GetForProfile(live.host->GetProfile());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(live.space_id->value());
  const base::Uuid tab_id = base::Uuid::ParseLowercase(pane.tab_id.value());
  return bridge && bridge->ready() && space_id.is_valid() &&
         tab_id.is_valid() && bridge->SavedSplitForTabId(space_id, tab_id);
}

// Stock keeps a page fullscreen while its pop-up opens on another screen. The
// pop-up is a tab of the same window here, so the page always leaves it.
void LeaveFullscreen(base::WeakPtr<content::WebContents> page) {
  if (page && !page->IsBeingDestroyed() && page->IsFullscreen()) {
    page->ExitFullscreen(/*will_cause_resize=*/true);
  }
}

// A pop-up of a page in a favorite or a Peek. Their hosts hold no other tabs,
// so it goes to the space of the window that shows them, and back to the
// favorite when it closes (which places its Peek again).
base::WeakPtr<content::NavigationHandle> OpenFavoritePopup(
    NavigateParams* params,
    const InternalBrowserInfo& opener_host,
    const workspace::TabTarget& opener) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string favorite =
      opener_host.role == InternalBrowserRole::kPeek
          ? opener_host.peek_anchor_tab_id
          : opener.tab_id.value();
  const std::string viewport_id =
      service->DisplayingViewportId(opener.profile_key.value(), favorite);
  const std::string space_id =
      viewport_id.empty() ? std::string()
                          : service->CommittedSpaceId(viewport_id);
  if (params->window_action ==
      NavigateParams::WindowAction::kShowWindowInactive) {
    params->disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  }
  if (!space_id.empty()) {
    return OpenInSpace(params, {viewport_id, space_id,
                                opener.profile_key.value(), favorite});
  }
  // No window shows the opener, so nobody waits for its pop-up in front. It
  // takes the way of any background open that names no window.
  params->browser = nullptr;
  params->disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  return RouteWindowlessOpen(params);
}

}  // namespace

bool IsViewportShell(const BrowserWindowInterface* browser) {
  return browser && !IsEphemeralViewportBrowser(browser) &&
         DisplayContextRegistry::GetInstance()->IsViewport(browser);
}

bool IsNeverATabTarget(const BrowserWindowInterface* browser) {
  return IsInternalBrowser(browser) || IsViewportShell(browser);
}

ExternalLinkTarget ExternalLinkTarget::MostRecent() {
  ExternalLinkTarget starting;
  for (const auto& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    Browser* window = context.viewport_browser.get();
    if (!window || IsCloseCommitted(window) ||
        IsEphemeralViewportBrowser(window)) {
      continue;
    }
    if (context.space_id.empty()) {
      // The welcome panel can already be up before the first commitment.
      // This shell is only a candidate for the normal startup fallback.
      if (starting.viewport_id.empty()) {
        starting.viewport_id = context.viewport_id;
      }
      continue;
    }
    // A committed Landing can have no host (and hence no loaded Profile).
    const auto key =
        workspace::DurableProfileKey::CreateExact(context.profile_key);
    if (key) {
      return {key->basename().path(), context.viewport_id, context.space_id};
    }
  }
  return starting;
}

BrowserWindowInterface* ExternalLinkTarget::ResolveWindow(
    Profile* profile) const {
  Browser* window =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  if (!window || IsCloseCommitted(window) || !IsViewportShell(window)) {
    return nullptr;
  }
  const auto context =
      DisplayContextRegistry::GetInstance()->ForViewport(window);
  if (space_id.empty() && context.space_id.empty()) {
    // Navigate takes the initiating profile from a named Browser. Reuse
    // this shell only if that preserves the startup profile decision.
    return window->GetProfile() == profile ? window : nullptr;
  }
  if ((!space_id.empty() && context.space_id != space_id) ||
      !ProfileOwnsRuntimeKey(profile, context.profile_key)) {
    return nullptr;
  }
  return window;
}

BrowserWindowInterface* WindowShowingProfile(Profile* profile,
                                             bool include_related) {
  std::optional<DisplayContext> context =
      ContextShowing(profile, include_related);
  return context ? context->viewport_browser.get() : nullptr;
}

content::WebContents* DisplayedContentsForProfile(Profile* profile) {
  std::optional<DisplayContext> context =
      ContextShowing(profile, /*include_related=*/false);
  return context ? context->contents.get() : nullptr;
}

BrowserWindowInterface* VisibleWindowForContents(
    content::WebContents* contents,
    BrowserWindowInterface* fallback) {
  if (!fallback || !IsInternalBrowser(fallback)) {
    return fallback;
  }
  Profile* profile = fallback->GetProfile();
  if (contents && profile) {
    if (const base::Uuid* uuid = TangentTabId::Get(contents)) {
      const std::string viewport_id =
          TangentWorkspaceService::GetInstance()->DisplayingViewportId(
              ProfileRuntimeKey(profile), uuid->AsLowercaseString());
      if (Browser* viewport =
              viewport_id.empty()
                  ? nullptr
                  : DisplayContextRegistry::GetInstance()->ViewportBrowserById(
                        viewport_id)) {
        return viewport;
      }
    }
  }
  if (BrowserWindowInterface* viewport =
          WindowShowingProfile(profile, /*include_related=*/false)) {
    return viewport;
  }
  return fallback;
}

base::WeakPtr<content::NavigationHandle> RouteWindowlessOpen(
    NavigateParams* params) {
  CHECK(params);
  const bool new_window =
      params->disposition == ui::mojom::WindowOpenDisposition::kNewWindow;
  CHECK(new_window || IsTabDisposition(params->disposition));
  Profile* profile = params->initiating_profile;
  const BrowserWindowInterface* named = params->browser;
  const bool from_favorite = IsFavoriteBackgroundOpen(*params);
  params->browser = nullptr;
  params->navigated_or_inserted_contents = nullptr;
  if (from_favorite) {
    // A profile can have several windows. Only the one actually displaying
    // this favorite can supply the destination, even if another has focus.
    const DisplayContext shown = DisplayContextRegistry::GetInstance()->ForContents(
        params->source_contents);
    if (shown.contents_host.get() != named || shown.space_id.empty()) {
      return nullptr;
    }
    return OpenInSpace(params,
                       {shown.viewport_id, shown.space_id, shown.profile_key});
  }
  if (new_window) {
    if (params->window_action == NavigateParams::WindowAction::kNoAction) {
      params->window_action = NavigateParams::WindowAction::kShowWindow;
    }
    return OpenWhenAWindowShows(params, /*named=*/nullptr,
                                /*force_new_window=*/true);
  }
  const std::optional<DisplayContext> shown =
      ContextShowing(profile, /*include_related=*/false, named);
  if (!shown) {
    return OpenWhenAWindowShows(params, named, /*force_new_window=*/false);
  }
  return OpenInSpace(
      params, {shown->viewport_id, shown->space_id, shown->profile_key});
}

bool IsPagePopup(content::WebContents* source,
                 WindowOpenDisposition disposition) {
  return disposition == ui::mojom::WindowOpenDisposition::kNewPopup &&
         PopupOpenerHost(source);
}

base::WeakPtr<content::NavigationHandle> OpenPagePopup(NavigateParams* params) {
  CHECK(params);
  content::WebContents* source = params->source_contents;
  Browser* host = PopupOpenerHost(source);
  CHECK(host);
  const base::WeakPtr<content::WebContents> opener_page = source->GetWeakPtr();
  const workspace::TabTarget opener{
      workspace::ProfileKey(ProfileRuntimeKey(host->GetProfile())),
      workspace::TabId(TangentTabId::GetOrCreate(source).AsLowercaseString())};
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(host->GetSessionID().id());
  if (info && (info->role == InternalBrowserRole::kFavoritesHost ||
               info->role == InternalBrowserRole::kPeek)) {
    auto handle = OpenFavoritePopup(params, *info, opener);
    params->disposition = ui::mojom::WindowOpenDisposition::kNewPopup;
    LeaveFullscreen(opener_page);
    return handle;
  }

  // A page an agent works in behind the person's back opens its pop-up
  // without showing it.
  const bool foreground = params->window_action !=
                          NavigateParams::WindowAction::kShowWindowInactive;
  TabStripModel* model = host->tab_strip_model();
  const int opener_index = model->GetIndexOfWebContents(source);
  int after = opener_index;
  if (const auto split = model->GetSplitForTab(opener_index)) {
    for (const tabs::TabInterface* pane :
         model->GetSplitData(*split)->ListTabs()) {
      after = std::max(after, model->GetIndexOfTab(pane));
    }
  }
  params->browser = host;
  params->initiating_profile = host->GetProfile();
  params->tabstrip_index = after + 1;
  params->tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;
  params->tabstrip_add_types |= AddTabTypes::ADD_INHERIT_OPENER;
  params->disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  params->window_action = NavigateParams::WindowAction::kNoAction;
  base::WeakPtr<content::NavigationHandle> handle = Navigate(params);
  params->disposition = ui::mojom::WindowOpenDisposition::kNewPopup;
  content::WebContents* popup = params->navigated_or_inserted_contents;
  if (popup && foreground) {
    TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
    service->PresentPagePopup(
        service->DisplayingViewportId(opener.profile_key.value(),
                                      opener.tab_id.value()),
        opener,
        workspace::TabId(TangentTabId::GetOrCreate(popup).AsLowercaseString()),
        /*may_split=*/!IsSavedSplitPane(opener));
  }
  LeaveFullscreen(opener_page);
  return handle;
}

bool IsWindowlessTabOpen(const NavigateParams& params,
                         bool window_can_open_tabs) {
  if (params.disposition == ui::mojom::WindowOpenDisposition::kNewWindow) {
    return params.initiating_profile &&
           !params.initiating_profile->IsOffTheRecord();
  }
  if (!IsTabDisposition(params.disposition)) {
    return false;
  }
  if (!params.browser || IsViewportShell(params.browser) ||
      IsFavoriteBackgroundOpen(params)) {
    return true;
  }
  // Stock navigates the named Browser's own tab for these, even in a window
  // that holds no tab strip (a popup); only a new tab needs a tabbed window.
  return params.disposition != ui::mojom::WindowOpenDisposition::kCurrentTab &&
         params.disposition != ui::mojom::WindowOpenDisposition::kSwitchToTab &&
         !window_can_open_tabs;
}

}  // namespace tangent
