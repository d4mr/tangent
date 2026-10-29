// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/windowless_open.h"

#include <memory>
#include <optional>
#include <utility>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/navigator/browser_navigator.h"
#include "chrome/browser/ui/navigator/browser_navigator_params.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/base/window_open_disposition.h"

namespace tangent {

namespace {

// Where an open lands: the window that shows it and that window's space.
struct OpenTarget {
  std::string viewport_id;
  std::string space_id;
  std::string profile_key;
};

// The decision point (docs/tab-model.md "Opens that name no window"). An
// open that names a window with a committed space lands in that space: a
// window acts for the profile it shows, as its menus do. Otherwise the most
// recently focused window that shows `profile`, matched by the profile the
// window SHOWS (its committed space's), never by the shell's own Browser
// profile. Null when no window shows it.
std::optional<OpenTarget> ChooseTarget(Profile* profile,
                                       const BrowserWindowInterface* named) {
  std::optional<OpenTarget> chosen;
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    if (!context.viewport_browser || context.space_id.empty()) {
      continue;
    }
    OpenTarget target{context.viewport_id, context.space_id,
                      context.profile_key};
    if (named && context.viewport_browser.get() == named) {
      return target;
    }
    if (!chosen && ProfileOwnsRuntimeKey(profile, context.profile_key)) {
      chosen = std::move(target);
    }
  }
  return chosen;
}

// The most recently focused committed context showing `profile` (or, with
// `include_related`, a profile with the same original profile).
std::optional<DisplayContext> ContextShowing(Profile* profile,
                                             bool include_related) {
  if (!profile) {
    return std::nullopt;
  }
  for (DisplayContext& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    if (!context.viewport_browser || context.space_id.empty()) {
      continue;
    }
    if (ProfileOwnsRuntimeKey(profile, context.profile_key) ||
        (include_related && context.profile &&
         context.profile->GetOriginalProfile() ==
             profile->GetOriginalProfile())) {
      return std::move(context);
    }
  }
  return std::nullopt;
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

bool IsTabDisposition(WindowOpenDisposition disposition) {
  switch (disposition) {
    case WindowOpenDisposition::CURRENT_TAB:
    case WindowOpenDisposition::SINGLETON_TAB:
    case WindowOpenDisposition::SWITCH_TO_TAB:
    case WindowOpenDisposition::NEW_FOREGROUND_TAB:
    case WindowOpenDisposition::NEW_BACKGROUND_TAB:
    case WindowOpenDisposition::NEW_SPLIT_VIEW:
      return true;
    default:
      return false;
  }
}

void ReportRefusal(OpenRefusalFact fact) {
  LOG(WARNING) << "Tangent refused an open: no window shows profile "
               << fact.profile_key;
  // Never inside the caller's Navigate(): GPUI hears about it on a later
  // task, as every other refusal fact.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentBrowserView::ReportOpenRefusal,
                                std::move(fact)));
}

void PresentInViewport(const OpenTarget& target,
                       content::WebContents* contents,
                       bool show_window) {
  workspace::TabTarget tab{
      workspace::ProfileKey(target.profile_key),
      workspace::TabId(TangentTabId::GetOrCreate(contents).AsLowercaseString())};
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

// Inserts into `host` (the target space's) in the background and presents.
base::WeakPtr<content::NavigationHandle> OpenInHost(NavigateParams* params,
                                                    const OpenTarget& target,
                                                    Browser* host) {
  const bool foreground =
      params->disposition != WindowOpenDisposition::NEW_BACKGROUND_TAB;
  const bool show_window =
      params->window_action == NavigateParams::WindowAction::kShowWindow;
  params->browser = host;
  params->initiating_profile = host->GetProfile();
  if (params->disposition == WindowOpenDisposition::SWITCH_TO_TAB) {
    params->disposition = WindowOpenDisposition::SINGLETON_TAB;
  }
  if (params->disposition != WindowOpenDisposition::SINGLETON_TAB) {
    // A new tab, whatever was asked (a split is opened from the window).
    params->disposition = WindowOpenDisposition::NEW_BACKGROUND_TAB;
    params->tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;
  }
  // The host's window is never shown; the viewport is, below.
  params->window_action = NavigateParams::WindowAction::kNoAction;
  base::WeakPtr<content::NavigationHandle> handle = Navigate(params);
  content::WebContents* contents = params->navigated_or_inserted_contents;
  if (contents && foreground) {
    PresentInViewport(target, contents, show_window);
  }
  return handle;
}

// The open's space had no host: its host is prepared, and this runs on the
// task after the coordinator's receipt (never inside its reducer). The
// target is re-checked; anything that moved on drops the open.
void OpenAfterHostPrepared(std::unique_ptr<NavigateParams> params,
                           OpenTarget target,
                           workspace::Status status) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* host = status == workspace::Status::kOk ? LiveHostFor(target)
                                                   : nullptr;
  if (!host || service->CommittedSpaceId(target.viewport_id) !=
                   target.space_id) {
    LOG(WARNING) << "tangent-diag: windowless open dropped; space "
                 << target.space_id << " has no live host or left its window";
    return;
  }
  // Raw pointers captured before the host was prepared are not trusted
  // across tasks.
  params->source_contents = nullptr;
  OpenInHost(params.get(), target, host);
}

}  // namespace

bool IsViewportShell(const BrowserWindowInterface* browser) {
  return browser && !IsEphemeralViewportBrowser(browser) &&
         DisplayContextRegistry::GetInstance()->IsViewport(browser);
}

bool IsNeverATabTarget(const BrowserWindowInterface* browser) {
  return IsInternalBrowser(browser) || IsViewportShell(browser);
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

base::WeakPtr<content::NavigationHandle> RouteWindowlessOpen(
    NavigateParams* params) {
  CHECK(params);
  CHECK(IsTabDisposition(params->disposition));
  Profile* profile = params->initiating_profile;
  const BrowserWindowInterface* named = params->browser;
  params->browser = nullptr;
  params->navigated_or_inserted_contents = nullptr;
  const std::optional<OpenTarget> target = ChooseTarget(profile, named);
  if (!target) {
    // An inserted page (an extension page's window.open) carries its own URL.
    const GURL& url = params->url.is_empty() && params->contents_to_insert
                          ? params->contents_to_insert->GetVisibleURL()
                          : params->url;
    ReportRefusal(OpenRefusalFact{OpenRefusal::kNoWindowShowsProfile,
                                  ProfileRuntimeKey(profile), url});
    return nullptr;
  }
  if (Browser* host = LiveHostFor(*target)) {
    return OpenInHost(params, *target, host);
  }
  // A shown space with no host yet: prepare it, then open.
  auto owned = std::make_unique<NavigateParams>(std::move(*params));
  TangentWorkspaceService::GetInstance()->EnsureSpaceHost(
      target->space_id,
      base::BindOnce(
          [](std::unique_ptr<NavigateParams> params, OpenTarget target,
             workspace::Status status) {
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(&OpenAfterHostPrepared, std::move(params),
                               std::move(target), status));
          },
          std::move(owned), *target));
  return nullptr;
}

bool IsWindowlessTabOpen(const NavigateParams& params,
                         bool window_can_open_tabs) {
  if (!IsTabDisposition(params.disposition)) {
    return false;
  }
  if (!params.browser || IsViewportShell(params.browser)) {
    return true;
  }
  // Stock navigates the named Browser's own tab for these, even in a window
  // that holds no tab strip (a popup); only a new tab needs a tabbed window.
  return params.disposition != WindowOpenDisposition::CURRENT_TAB &&
         params.disposition != WindowOpenDisposition::SWITCH_TO_TAB &&
         !window_can_open_tabs;
}

}  // namespace tangent
