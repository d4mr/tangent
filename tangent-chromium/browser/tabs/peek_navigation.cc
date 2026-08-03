// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/peek_navigation.h"

#include <memory>
#include <optional>

#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/peek_trigger.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/base/page_transition_types.h"

namespace tangent {
namespace {

struct QualifiedAnchor {
  workspace::PeekOpenIntent intent;
};

bool HandleNavigationFromPeek(content::WebContents *source,
                              const GURL &destination,
                              WindowOpenDisposition disposition,
                              bool has_transient_user_activation,
                              bool is_form_submission,
                              bool was_initiated_by_link_click) {
  tabs::TabInterface *tab =
      source ? tabs::TabInterface::MaybeGetFromContents(source) : nullptr;
  BrowserWindowInterface *owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *browser = owner ? owner->GetBrowserForMigrationOnly() : nullptr;
  const InternalBrowserInfo *role =
      browser ? GetInternalBrowserInfo(browser->session_id().id()) : nullptr;
  if (!role || role->role != InternalBrowserRole::kPeek) {
    return false;
  }

  // A kPeek host is structurally forbidden from accepting a second tab. Once
  // its renderer asks Chromium to create one, this gateway consumes the
  // request even if its complete generational target has gone stale.
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      TangentPresenterManager::GetInstance()->PeekHostFor(browser);
  if (!binding || !source || source->IsBeingDestroyed()) {
    return true;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::PeekRecord *record =
      service->state().FindPeek(binding->anchor);
  const std::optional<workspace::PeekPlacement> placement =
      record ? service->state().PlacementForPeek(record->anchor) : std::nullopt;
  const base::Uuid *peek_id = TangentTabId::Get(source);
  if (!record || record->phase != workspace::PeekPhase::kLive || !placement ||
      record->generation != binding->generation ||
      record->peek_host_incarnation != binding->handle || !peek_id ||
      !peek_id->is_valid() ||
      record->peek_tab_id.value() != peek_id->AsLowercaseString()) {
    return true;
  }
  const workspace::ViewportRecord *viewport =
      service->state().FindViewport(placement->viewport_id);
  const workspace::SpaceRecord *space =
      viewport ? service->state().CommittedSpace(placement->viewport_id)
               : nullptr;
  const bool ordinary_primary_target_blank =
      disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB &&
      was_initiated_by_link_click && has_transient_user_activation &&
      !is_form_submission;
  workspace::PeekNavigationRequest request;
  request.target = workspace::PeekCommandTarget{
      placement->viewport_id, record->anchor.profile_key,
      record->anchor.anchor_tab_id, record->generation, record->peek_tab_id};
  request.destination = destination;
  request.route_to_committed_space = !ordinary_primary_target_blank;
  request.foreground = disposition != WindowOpenDisposition::NEW_BACKGROUND_TAB;
  if (request.route_to_committed_space && space && space->host) {
    request.destination_space_id = space->id;
    request.destination_host = space->host;
  }
  service->TryNavigatePeekNow(std::move(request));
  return true;
}

std::optional<QualifiedAnchor>
QualifyAnchor(content::WebContents *source, const GURL &destination,
              WindowOpenDisposition disposition, bool primary_main_frame,
              bool renderer_initiated, bool initiated_by_link_click,
              bool transient_activation, bool from_context_menu,
              bool is_form_submission, bool declarative_target_blank,
              PeekTriggerDecision required_decision) {
  if (!source || source->IsBeingDestroyed()) {
    return std::nullopt;
  }
  Profile *profile = Profile::FromBrowserContext(source->GetBrowserContext());
  const base::Uuid *anchor_uuid = TangentTabId::Get(source);
  tabs::TabInterface *tab = tabs::TabInterface::MaybeGetFromContents(source);
  BrowserWindowInterface *owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *host = owner ? owner->GetBrowserForMigrationOnly() : nullptr;
  const InternalBrowserInfo *host_info =
      host ? GetInternalBrowserInfo(host->session_id().id()) : nullptr;
  if (!profile || !profile->IsRegularProfile() || !anchor_uuid ||
      !anchor_uuid->is_valid() || !host || !host_info ||
      host_info->role != InternalBrowserRole::kFavoritesHost) {
    return std::nullopt;
  }
  const workspace::ProfileKey profile_key(ProfileRuntimeKey(profile));
  const workspace::TabId anchor_tab_id(anchor_uuid->AsLowercaseString());
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  if (!bridge || !bridge->ready()) {
    return std::nullopt;
  }
  std::optional<TangentSavedTabBridge::Row> exact_row;
  for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
    if (row.tab_id != *anchor_uuid) {
      continue;
    }
    if (exact_row) {
      return std::nullopt;
    }
    exact_row = row;
  }
  if (!exact_row || !exact_row->saved_id.is_valid()) {
    return std::nullopt;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ProfileScopedAnchor anchor{profile_key, anchor_tab_id};
  const std::optional<workspace::PeekPlacement> placement =
      service->state().PlacementForPeek(anchor);
  if (!placement ||
      service->DisplayedContents(placement->viewport_id.value()) != source) {
    return std::nullopt;
  }

  PeekTriggerEvidence evidence;
  evidence.favorite_row_url = exact_row->url;
  evidence.source_last_committed_url = source->GetLastCommittedURL();
  evidence.destination_url = destination;
  evidence.disposition = disposition;
  evidence.source_is_primary_main_frame = primary_main_frame;
  evidence.source_is_exact_displayed_favorite = true;
  const workspace::PeekRecord *existing = service->state().FindPeek(anchor);
  evidence.anchor_has_live_peek =
      existing && existing->phase == workspace::PeekPhase::kLive;
  evidence.renderer_initiated = renderer_initiated;
  evidence.initiated_by_link_click = initiated_by_link_click;
  evidence.has_transient_user_activation = transient_activation;
  evidence.from_context_menu = from_context_menu;
  evidence.is_form_submission = is_form_submission;
  evidence.declarative_target_blank = declarative_target_blank;
  evidence.script_created_popup =
      declarative_target_blank && !initiated_by_link_click;
  if (ClassifyPeekTrigger(evidence) != required_decision) {
    return std::nullopt;
  }
  return QualifiedAnchor{workspace::PeekOpenIntent{
      placement->viewport_id, profile_key,
      workspace::SavedId(exact_row->saved_id.AsLowercaseString()),
      anchor_tab_id, std::move(evidence)}};
}

class PeekNavigationThrottle final : public content::NavigationThrottle {
public:
  explicit PeekNavigationThrottle(content::NavigationThrottleRegistry &registry)
      : content::NavigationThrottle(registry) {}

  ThrottleCheckResult WillStartRequest() override {
    content::NavigationHandle *handle = navigation_handle();
    if (!handle || !handle->IsInPrimaryMainFrame()) {
      return PROCEED;
    }
    const GURL original_destination = handle->GetURL();
    std::optional<QualifiedAnchor> qualified = QualifyAnchor(
        handle->GetWebContents(), original_destination,
        WindowOpenDisposition::CURRENT_TAB,
        /*primary_main_frame=*/true, handle->IsRendererInitiated(),
        handle->WasInitiatedByLinkClick(),
        handle->StartedWithTransientActivation(),
        handle->WasStartedFromContextMenu(), handle->IsFormSubmission(),
        /*declarative_target_blank=*/false, PeekTriggerDecision::kOpenPeek);
    if (qualified && TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
                         std::move(qualified->intent))) {
      return CANCEL_AND_IGNORE;
    }

    // Same-site renderer link clicks install an immutable redirect guard.
    std::optional<QualifiedAnchor> same_site = BuildRedirectGuard(handle);
    if (same_site) {
      redirect_guard_ = std::move(same_site->intent);
    }
    return PROCEED;
  }

  ThrottleCheckResult WillRedirectRequest() override {
    if (!redirect_guard_) {
      return PROCEED;
    }
    workspace::PeekOpenIntent redirected = *redirect_guard_;
    redirected.trigger.destination_url = navigation_handle()->GetURL();
    if (ClassifyPeekTrigger(redirected.trigger) !=
        PeekTriggerDecision::kOpenPeek) {
      return PROCEED;
    }
    if (TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
            std::move(redirected))) {
      redirect_guard_.reset();
      return CANCEL_AND_IGNORE;
    }
    return PROCEED;
  }

  const char *GetNameForLogging() override {
    return "TangentPeekNavigationThrottle";
  }

private:
  std::optional<QualifiedAnchor>
  BuildRedirectGuard(content::NavigationHandle *handle) {
    return QualifyAnchor(
        handle->GetWebContents(), handle->GetURL(),
        WindowOpenDisposition::CURRENT_TAB,
        /*primary_main_frame=*/true, handle->IsRendererInitiated(),
        handle->WasInitiatedByLinkClick(),
        handle->StartedWithTransientActivation(),
        handle->WasStartedFromContextMenu(), handle->IsFormSubmission(),
        /*declarative_target_blank=*/false,
        PeekTriggerDecision::kNavigateFavoriteWithRedirectGuard);
  }

  std::optional<workspace::PeekOpenIntent> redirect_guard_;
};

} // namespace

void MaybeAddPeekNavigationThrottle(
    content::NavigationThrottleRegistry &registry) {
  registry.AddThrottle(std::make_unique<PeekNavigationThrottle>(registry));
}

bool MaybeOpenPeekForNewWindow(content::RenderFrameHost *opener,
                               const GURL &destination,
                               WindowOpenDisposition disposition,
                               bool has_transient_user_activation,
                               bool is_form_submission,
                               bool was_initiated_by_link_click) {
  content::WebContents *source =
      opener ? content::WebContents::FromRenderFrameHost(opener) : nullptr;
  if (HandleNavigationFromPeek(
          source, destination, disposition, has_transient_user_activation,
          is_form_submission, was_initiated_by_link_click)) {
    return true;
  }
  std::optional<QualifiedAnchor> qualified =
      QualifyAnchor(source, destination, disposition,
                    opener && opener->IsInPrimaryMainFrame(),
                    /*renderer_initiated=*/true, was_initiated_by_link_click,
                    has_transient_user_activation, /*from_context_menu=*/false,
                    is_form_submission, /*declarative_target_blank=*/true,
                    PeekTriggerDecision::kOpenPeek);
  return qualified && TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
                          std::move(qualified->intent));
}

} // namespace tangent
