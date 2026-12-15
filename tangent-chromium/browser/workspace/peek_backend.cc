// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <array>
#include <cstdlib>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/browser/render_process_host.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "net/http/http_response_headers.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/base/page_transition_types.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"
#include "ui/views/widget/widget.h"

namespace tangent::production {
namespace {
struct PeekPromotionEndpoints {
  raw_ptr<Browser> source;
  raw_ptr<Browser> destination;
  raw_ptr<Profile> profile;
  raw_ptr<content::WebContents> contents;
};

std::optional<PeekPromotionEndpoints>
ResolvePeekPromotionEndpoints(const workspace::PeekPromotionRequest &request,
                              const workspace::PeekRecord &record) {
  const workspace::PeekTarget target = request.target.resource_target();
  if (target != record.target() ||
      request.target.profile_key != record.anchor.profile_key) {
    return std::nullopt;
  }
  Browser *source =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(record.peek_host_incarnation);
  Browser *destination =
      TangentPresenterManager::GetInstance()->ResolveHostBrowser(
          request.destination_host);
  Profile *profile = LoadedProfileForKey(request.target.profile_key.value());
  content::WebContents *contents = ResolveTabInHost(source, target.peek_tab_id);
  const InternalBrowserInfo *source_info =
      source ? GetInternalBrowserInfo(source->GetSessionID().id()) : nullptr;
  const InternalBrowserInfo *destination_info =
      destination ? GetInternalBrowserInfo(destination->GetSessionID().id())
                  : nullptr;
  if (!profile || !source || !destination || source == destination ||
      source->GetProfile() != profile || destination->GetProfile() != profile ||
      !source_info || source_info->role != InternalBrowserRole::kPeek ||
      !destination_info ||
      destination_info->role != InternalBrowserRole::kSpace || !contents ||
      source->tab_strip_model()->count() != 1 ||
      source->tab_strip_model()->GetIndexOfWebContents(contents) != 0 ||
      ResolveTabInHost(destination, target.peek_tab_id)) {
    return std::nullopt;
  }
  return PeekPromotionEndpoints{source, destination, profile, contents};
}

bool IsUniqueProvisionalPeekIdentity(
    const workspace::PeekPromotionRequest &request,
    const workspace::PeekTarget &target,
    const PeekPromotionEndpoints &endpoints, TangentWorkspaceService *service) {
  size_t live_matches = 1;
  for (const auto &[space_id, host] : service->LiveSpaceHosts()) {
    if (host != endpoints.destination &&
        host->GetProfile() == endpoints.profile &&
        ResolveTabInHost(host, target.peek_tab_id)) {
      ++live_matches;
    }
  }
  Browser *favorites =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          endpoints.profile);
  if (ResolveTabInHost(favorites, target.peek_tab_id)) {
    ++live_matches;
  }
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(endpoints.profile);
  if (!bridge || !bridge->ready()) {
    return false;
  }
  size_t durable_matches = 0;
  for (const workspace::SpaceRecord &space :
       service->state().Snapshot().spaces) {
    const base::Uuid space_id = base::Uuid::ParseLowercase(space.id.value());
    if (!space_id.is_valid() ||
        space.profile_key != request.target.profile_key) {
      continue;
    }
    for (const TangentSavedTabBridge::Row &row :
         bridge->RowsForSpace(space_id)) {
      durable_matches +=
          row.tab_id.AsLowercaseString() == target.peek_tab_id.value();
    }
  }
  for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
    durable_matches +=
        row.tab_id.AsLowercaseString() == target.peek_tab_id.value();
  }
  return live_matches == 1 && durable_matches == 0;
}

std::vector<workspace::PeekPlacementEffect>
PromotionParkEffects(TangentWorkspaceService *service,
                     const workspace::ViewportId &source_viewport_id) {
  std::vector<workspace::PeekPlacementEffect> effects;
  for (const workspace::PeekRecord &peek : service->state().Snapshot().peeks) {
    if (peek.phase != workspace::PeekPhase::kLive) {
      continue;
    }
    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(peek.anchor);
    if (!placement || placement->viewport_id != source_viewport_id) {
      continue;
    }
    effects.push_back(workspace::PeekPlacementEffect{
        peek.target(),
        placement, std::nullopt});
  }
  return effects;
}

// Physical Peek adapter. Logical existence and placement remain exclusively
// in WorkspaceState; every operation below resolves the complete immutable
// target supplied by the coordinator.
class ProductionPeekBackend : public workspace::PeekBackend {
public:
  ProductionPeekBackend() = default;
  ~ProductionPeekBackend() override = default;

  bool ValidateAnchor(const workspace::PeekOpenIntent &intent) override {
    Profile *profile = LoadedProfileForKey(intent.profile_key.value());
    TangentSavedTabBridge *bridge =
        profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
    const base::Uuid saved_id =
        base::Uuid::ParseLowercase(intent.anchor_saved_id.value());
    const base::Uuid anchor_id =
        base::Uuid::ParseLowercase(intent.anchor_tab_id.value());
    if (!profile || !bridge || !bridge->ready() || !saved_id.is_valid() ||
        !anchor_id.is_valid()) {
      return false;
    }
    size_t exact_rows = 0;
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      exact_rows += row.saved_id == saved_id && row.tab_id == anchor_id;
    }
    Browser *favorites =
        TangentWorkspaceService::GetInstance()->FavoritesHostBrowser(
            intent.source_viewport_id.value());
    content::WebContents *anchor =
        ResolveTabInHost(favorites, intent.anchor_tab_id);
    const workspace::PeekPlacement expected{intent.source_viewport_id};
    const std::optional<workspace::PeekPlacement> placement =
        TangentWorkspaceService::GetInstance()->state().PlacementForPeek(
            workspace::ProfileScopedAnchor{intent.profile_key,
                                           intent.anchor_tab_id});
    return exact_rows == 1 && anchor && placement == expected &&
           anchor->GetLastCommittedURL() ==
               intent.trigger.source_last_committed_url;
  }

  std::optional<workspace::PeekCreationReceipt>
  Create(const workspace::PeekOpenIntent &intent,
         uint64_t generation) override {
    Profile *profile = LoadedProfileForKey(intent.profile_key.value());
    const workspace::ProfileScopedAnchor anchor{intent.profile_key,
                                                intent.anchor_tab_id};
    const base::TimeTicks create_started = base::TimeTicks::Now();
    std::optional<TangentPresenterManager::RegisteredPeekHost> created =
        TangentPresenterManager::GetInstance()->CreatePeekBrowser(profile, anchor,
                                                    generation);
    if (!created) {
      return std::nullopt;
    }
    VLOG(1) << "tangent-diag: peek host ready in "
            << (base::TimeTicks::Now() - create_started).InMillisecondsF()
            << "ms (generation " << generation << ")";
    // The registry built the complete host (Browser + its one tab,
    // docs/peek.md); the backend only verifies the tab resolves.
    const base::Uuid peek_uuid = created->peek_tab_id;
    content::WebContents *inserted = TangentTabId::FindInModel(
        created->browser->tab_strip_model(), peek_uuid);
    if (!inserted || created->browser->tab_strip_model()->count() != 1) {
      TangentPresenterManager::GetInstance()->RetirePeekHost(created->handle);
      return std::nullopt;
    }
    SetPeekGrowthOrigin(inserted, intent.origin_in_screen);
    SetPeekAutoDiscardable(inserted, false);
    workspace::PeekCreationReceipt receipt{
        anchor, generation, intent.anchor_saved_id,
        workspace::TabId(peek_uuid.AsLowercaseString()), created->handle};
    observers_.emplace(created->handle, std::make_unique<ContentsObserver>(
                                            inserted, receipt.target()));
    return receipt;
  }

  bool BeginNavigation(const workspace::PeekCreationReceipt &receipt,
                       const GURL &destination) override {
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.host);
    content::WebContents *contents =
        ResolveTabInHost(host, receipt.peek_tab_id);
    if (!contents || !destination.is_valid()) {
      return false;
    }
    content::NavigationController::LoadURLParams params(destination);
    params.transition_type = ui::PAGE_TRANSITION_LINK;
    const base::TimeTicks load_started = base::TimeTicks::Now();
    contents->GetController().LoadURLWithParams(params);
    const base::TimeTicks loaded = base::TimeTicks::Now();
    // Early visibility: a HIDDEN contents loads in a background-priority
    // renderer that submits no frames, so its first paint would start cold at
    // attach. Visible-but-unattached is legal during Opening (only a parked
    // Live Peek must be hidden); PlaceExact re-hides on a Parked completion.
    contents->UpdateWebContentsVisibility(content::Visibility::VISIBLE);
    VLOG(1) << "tangent-diag: peek navigation began: LoadURL "
            << (loaded - load_started).InMillisecondsF() << "ms, visible "
            << (base::TimeTicks::Now() - loaded).InMillisecondsF() << "ms";
    return true;
  }

  bool ValidateOpening(const workspace::PeekRecord &record) override {
    Profile *profile = LoadedProfileForKey(record.anchor.profile_key.value());
    TangentSavedTabBridge *bridge =
        profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
    Browser *host =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(record.peek_host_incarnation);
    const InternalBrowserInfo *role =
        host ? GetInternalBrowserInfo(host->GetSessionID().id()) : nullptr;
    const base::Uuid anchor_id =
        base::Uuid::ParseLowercase(record.anchor.anchor_tab_id.value());
    const base::Uuid saved_id =
        base::Uuid::ParseLowercase(record.anchor_saved_id.value());
    if (!profile || !bridge || !bridge->ready() || !host || !role ||
        role->role != InternalBrowserRole::kPeek ||
        role->peek_anchor_tab_id != record.anchor.anchor_tab_id.value() ||
        role->peek_generation != record.generation || !anchor_id.is_valid() ||
        !saved_id.is_valid() || host->GetProfile() != profile ||
        host->tab_strip_model()->count() != 1 ||
        !ResolveTabInHost(host, record.peek_tab_id)) {
      return false;
    }
    size_t exact_rows = 0;
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      exact_rows += row.saved_id == saved_id && row.tab_id == anchor_id;
    }
    return exact_rows == 1;
  }

  bool Navigate(const workspace::PeekNavigationRequest &request) override {
    const workspace::PeekTarget target = request.target.resource_target();
    Browser *peek_host = nullptr;
    size_t host_matches = 0;
    for (const auto &entry :
         TangentPresenterManager::GetInstance()->PeekHostBindings()) {
      if (entry.anchor.profile_key == target.profile_key &&
          entry.anchor.anchor_tab_id == target.anchor_tab_id &&
          entry.generation == target.generation) {
        peek_host = entry.browser;
        ++host_matches;
      }
    }
    content::WebContents *peek_contents =
        host_matches == 1 ? ResolveTabInHost(peek_host, target.peek_tab_id)
                          : nullptr;
    Profile *profile = LoadedProfileForKey(target.profile_key.value());
    if (!peek_contents || !profile || peek_host->GetProfile() != profile ||
        peek_host->tab_strip_model()->count() != 1 ||
        !request.destination.is_valid()) {
      return false;
    }
    if (!request.route_to_committed_space) {
      content::NavigationController::LoadURLParams params(request.destination);
      params.transition_type = ui::PAGE_TRANSITION_LINK;
      peek_contents->GetController().LoadURLWithParams(params);
      return true;
    }
    if (!request.destination_host ||
        request.destination_space_id.value().empty()) {
      return false;
    }
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            *request.destination_host);
    const InternalBrowserInfo *role =
        destination ? GetInternalBrowserInfo(destination->GetSessionID().id())
                    : nullptr;
    if (!destination || destination->GetProfile() != profile || !role ||
        role->role != InternalBrowserRole::kSpace ||
        role->space_id != request.destination_space_id.value()) {
      return false;
    }
    return OpenTabInSpaceHost(*request.destination_host,
                              request.target.profile_key, request.destination,
                              request.foreground).has_value();
  }

  std::optional<TabId> OpenTabInSpaceHost(const workspace::HostHandle &host_handle,
                          const workspace::ProfileKey &profile_key,
                          const GURL &destination, bool foreground) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    Browser *destination_browser =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(host_handle);
    const InternalBrowserInfo *role =
        destination_browser
            ? GetInternalBrowserInfo(destination_browser->GetSessionID().id())
            : nullptr;
    if (!profile || !destination_browser ||
        destination_browser->GetProfile() != profile || !role ||
        role->role != InternalBrowserRole::kSpace || !destination.is_valid()) {
      return std::nullopt;
    }
    std::unique_ptr<content::WebContents> contents =
        content::WebContents::Create(
            content::WebContents::CreateParams(profile));
    content::WebContents *inserted = contents.get();
    const base::Uuid tab_id = TangentTabId::GetOrCreate(inserted);
    content::NavigationController::LoadURLParams params(destination);
    params.transition_type = ui::PAGE_TRANSITION_LINK;
    inserted->GetController().LoadURLWithParams(params);
    TabStripModel *model = destination_browser->tab_strip_model();
    const int old_count = model->count();
    model->AppendWebContents(std::move(contents), foreground);
    if (model->count() != old_count + 1 ||
        TangentTabId::FindInModel(model, tab_id) != inserted) {
      return std::nullopt;
    }
    return TabId(tab_id.AsLowercaseString());
  }

  GURL PeekRecoveryURL(const workspace::PeekRecord &record) override {
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
        record.peek_host_incarnation);
    content::WebContents *contents =
        host ? ResolveTabInHost(host, record.peek_tab_id) : nullptr;
    return contents ? contents->GetVisibleURL() : GURL();
  }

  void Retire(const workspace::PeekCreationReceipt &receipt) override {
    RetireExact(receipt.host, receipt.peek_tab_id);
  }

  bool Retire(const workspace::PeekRecord &record) override {
    return RetireExact(record.peek_host_incarnation, record.peek_tab_id);
  }

  std::optional<std::vector<workspace::PeekPlacementEffectReceipt>>
  ApplyPlacements(
      const std::vector<workspace::PeekPlacementEffect> &effects) override {
    std::vector<workspace::PeekPlacementEffectReceipt> receipts;
    receipts.reserve(effects.size());
    for (const auto &effect : effects) {
      if (!ValidateOldPlacement(effect.target, effect.old_placement)) {
        LOG(ERROR) << "tangent: peek placement effect refused -- old "
                      "placement unverified for generation "
                   << effect.target.generation;
        return std::nullopt;
      }
      workspace::PeekPlacementEffectReceipt receipt;
      receipt.effect = effect;
      receipt.old_verified = true;
      if (effect.old_placement) {
        PeekOverlayPresenter *presenter = PresenterFor(*effect.old_placement);
        if (!presenter || !presenter->is_attached()) {
          return std::nullopt;
        }
        receipt.old_bounds = presenter->bounds();
        receipt.old_corner_radius = presenter->corner_radius();
      }
      receipts.push_back(std::move(receipt));
    }
    for (const auto &effect : effects) {
      if (!PlaceExact(effect.target, std::nullopt)) {
        RestorePlacements(receipts);
        return std::nullopt;
      }
    }
    for (const auto &effect : effects) {
      if (!PlaceExact(effect.target, effect.new_placement)) {
        RestorePlacements(receipts);
        return std::nullopt;
      }
    }
    for (auto &receipt : receipts) {
      receipt.new_verified = true;
      if (receipt.effect.new_placement) {
        PeekOverlayPresenter *presenter =
            PresenterFor(*receipt.effect.new_placement);
        if (!presenter || !presenter->is_attached()) {
          RestorePlacements(receipts);
          return std::nullopt;
        }
      }
    }
    return receipts;
  }

  bool RestorePlacements(
      const std::vector<workspace::PeekPlacementEffectReceipt> &receipts)
      override {
    bool restored = true;
    for (const auto &receipt : receipts) {
      restored = PlaceExact(receipt.effect.target, std::nullopt) && restored;
    }
    for (const auto &receipt : receipts) {
      restored = PlaceExact(receipt.effect.target, receipt.effect.old_placement,
                            receipt.old_bounds, receipt.old_corner_radius) &&
                 restored;
    }
    return restored;
  }

  std::optional<workspace::PeekPromotionReceipt>
  Promote(const workspace::PeekPromotionRequest &request,
          const workspace::PeekRecord &record) override {
    const workspace::PeekTarget target = request.target.resource_target();
    const std::optional<PeekPromotionEndpoints> endpoints =
        ResolvePeekPromotionEndpoints(request, record);
    if (!endpoints) {
      return std::nullopt;
    }
    Browser *source = endpoints->source;
    Browser *destination = endpoints->destination;
    content::WebContents *contents = endpoints->contents;
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();

    // A provisional Peek id must be unique across every live host class and
    // must have no durable row before it can cross into the ordinary model.
    if (!IsUniqueProvisionalPeekIdentity(request, target, *endpoints,
                                         service)) {
      return std::nullopt;
    }

    workspace::PeekPromotionReceipt receipt;
    receipt.target = target;
    receipt.source_viewport_id = request.target.source_viewport_id;
    receipt.destination_space_id = request.destination_space_id;
    receipt.profile_key = request.target.profile_key;
    receipt.source_host = record.peek_host_incarnation;
    receipt.destination_host = request.destination_host;
    receipt.destination_host_was_prepared =
        request.destination_host_was_prepared;
    receipt.prior_presentation = request.prior_presentation;

    std::vector<workspace::PeekPlacementEffect> park_effects =
        PromotionParkEffects(service, request.target.source_viewport_id);
    std::optional<std::vector<workspace::PeekPlacementEffectReceipt>> parked =
        ApplyPlacements(park_effects);
    if (!parked || parked->size() != park_effects.size() ||
        std::ranges::any_of(*parked, [](const auto &item) {
          return !item.old_verified || !item.new_verified;
        })) {
      return std::nullopt;
    }
    receipt.parked_overlays = std::move(*parked);
    receipt.overlays_parked_verified = true;

    std::optional<HostTabMoveAttempt> movement = MoveTabModelBetweenHosts(
        source, destination, request.target.profile_key, target.peek_tab_id,
        static_cast<size_t>(destination->tab_strip_model()->count()),
        /*activate_target=*/false,
        /*require_target_selection_unchanged=*/true);
    if (!movement) {
      RestorePromotionOverlays(receipt);
      return std::nullopt;
    }
    receipt.host_move = movement->receipt;
    receipt.movement_verified = movement->movement_verified;
    if (receipt.movement_verified) {
      // An ordinary tab again: Memory Saver may reclaim it. Undo re-arms this
      // in RestorePromotionMovement.
      SetPeekAutoDiscardable(contents, true);
    }
    if (!receipt.movement_verified) {
      const bool movement_restored =
          UndoTabModelBetweenHosts(source, destination, movement->receipt);
      const bool overlays_restored = RestorePromotionOverlays(receipt);
      if (movement_restored && overlays_restored) {
        return std::nullopt;
      }
      return receipt;
    }

    TangentBrowserView *view =
        ResolveViewportView(request.target.source_viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    bool previous_restored = true;
    receipt.native_verified = transplant &&
                              transplant->ReplaceAttached(contents, destination,
                                                          &previous_restored) &&
                              !transplant->peek_presenter()->is_attached();
    return receipt;
  }

  bool UndoPromotion(const workspace::PeekPromotionReceipt &receipt) override {
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            receipt.destination_host);
    TangentBrowserView *view =
        ResolveViewportView(receipt.source_viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!source || !destination || !transplant) {
      return false;
    }
    return workspace::RunPeekPromotionRollbackStages(
        base::BindOnce(&ProductionPeekBackend::RestoreOrdinaryPresentation,
                       std::cref(receipt), destination, transplant),
        base::BindOnce(&ProductionPeekBackend::RestorePromotionMovement,
                       std::cref(receipt), source, destination),
        base::BindOnce(&ProductionPeekBackend::RestorePromotionOverlays,
                       base::Unretained(this), std::cref(receipt)));
  }

  workspace::PeekPromotionRecovery
  RecoverPromotion(const workspace::PeekPromotionReceipt &receipt) override {
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            receipt.destination_host);
    content::WebContents *in_source =
        ResolveTabInHost(source, receipt.target.peek_tab_id);
    content::WebContents *in_destination =
        ResolveTabInHost(destination, receipt.target.peek_tab_id);
    if (in_source && in_destination) {
      return workspace::PeekPromotionRecovery::kFailed;
    }
    if (in_source) {
      SetPeekAutoDiscardable(in_source, false);
      return PlaceExact(receipt.target, std::nullopt)
                 ? workspace::PeekPromotionRecovery::kPeekParked
                 : workspace::PeekPromotionRecovery::kFailed;
    }
    if (in_destination) {
      TangentBrowserView *view =
          ResolveViewportView(receipt.source_viewport_id.value());
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      bool previous_restored = true;
      if (transplant &&
          transplant->ReplaceAttached(in_destination, destination,
                                      &previous_restored) &&
          !transplant->peek_presenter()->is_attached()) {
        return workspace::PeekPromotionRecovery::kPromoted;
      }
      return workspace::PeekPromotionRecovery::kFailed;
    }
    return workspace::PeekPromotionRecovery::kCleared;
  }

  void
  RetirePromotedHost(const workspace::PeekPromotionReceipt &receipt) override {
    auto observer = observers_.find(receipt.source_host);
    if (observer != observers_.end()) {
      observer->second->Stop();
      observers_.erase(observer);
    }
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    CHECK(source);
    CHECK_EQ(source->tab_strip_model()->count(), 0);
    TangentPresenterManager::GetInstance()->RetirePeekHost(receipt.source_host);
  }

private:
  bool
  RestorePromotionOverlays(const workspace::PeekPromotionReceipt &receipt) {
    return RestorePlacements(receipt.parked_overlays);
  }

  static bool
  RestorePromotionMovement(const workspace::PeekPromotionReceipt &receipt,
                           Browser *source, Browser *destination) {
    if (!receipt.host_move ||
        !UndoTabModelBetweenHosts(source, destination, *receipt.host_move)) {
      return false;
    }
    SetPeekAutoDiscardable(ResolveTabInHost(source, receipt.target.peek_tab_id),
                           false);
    return true;
  }

  static bool
  RestoreOrdinaryPresentation(const workspace::PeekPromotionReceipt &receipt,
                              Browser *destination,
                              TransplantController *transplant) {
    if (!destination || !transplant ||
        transplant->peek_presenter()->is_attached()) {
      return false;
    }
    if (!receipt.prior_presentation) {
      return transplant->Detach();
    }
    if (const auto *single = std::get_if<workspace::DisplayedTab>(
            &*receipt.prior_presentation)) {
      if (!single->is_favorite) {
        return false;
      }
      Browser *home =
          TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
              destination->GetProfile());
      content::WebContents *contents = ResolveTabInHost(home, single->tab_id);
      bool previous_restored = true;
      return contents &&
             transplant->ReplaceAttached(contents, home, &previous_restored);
    }
    return false;
  }

  class ContentsObserver : public content::WebContentsObserver {
  public:
    ContentsObserver(content::WebContents *contents,
                     workspace::PeekTarget target)
        : content::WebContentsObserver(contents), target_(std::move(target)) {
      // An Opening whose navigation is cancelled before commit never posts a
      // completion; without a deadline it leaked a hidden kPeek Browser and a
      // permanent loading badge. The reducer's kOpening phase guard makes a
      // late deadline a no-op for a Peek that went Live.
      base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target) {
                TangentWorkspaceService::GetInstance()->CompletePeekOpening(
                    std::move(target),
                    PeekResponseDecision::kRetireOpeningForNoContent);
              },
              target_),
          base::Seconds(30));
    }

    void Stop() { Observe(nullptr); }

    void DidFinishNavigation(content::NavigationHandle *handle) override {
      if (!handle || !handle->IsInPrimaryMainFrame()) {
        return;
      }
      std::optional<int> response_code;
      if (handle->GetResponseHeaders()) {
        response_code = handle->GetResponseHeaders()->response_code();
      }
      const PeekResponseDecision decision =
          ClassifyPeekResponse(handle->IsDownload(), response_code);
      if (decision == PeekResponseDecision::kCommitLive &&
          !handle->HasCommitted()) {
        return;
      }
      PostCompletion(decision);
    }

    void DidStartLoading() override { ScheduleProjection(); }
    void DidStopLoading() override { ScheduleProjection(); }
    void TitleWasSet(content::NavigationEntry *) override {
      ScheduleProjection();
    }
    void DidUpdateFaviconURL(
        content::RenderFrameHost *,
        const std::vector<blink::mojom::FaviconURLPtr> &,
        blink::mojom::FaviconUpdateReason) override {
      ScheduleProjection();
    }
    void OnAudioStateChanged(bool) override { ScheduleProjection(); }
    void DidUpdateAudioMutingState(bool) override { ScheduleProjection(); }

    // A discard replaces the page under a Peek that stays logically alive, so
    // follow the replacement: only a real destruction loses the resource. An
    // in-place discard names this same contents.
    void AboutToBeDiscarded(content::WebContents *new_contents) override {
      if (new_contents && new_contents != web_contents()) {
        Observe(new_contents);
      }
    }

    void WebContentsDestroyed() override {
      Observe(nullptr);
      workspace::PeekTarget target = target_;
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target) {
                TangentWorkspaceService::GetInstance()->OnPeekResourceLost(
                    std::move(target));
              },
              std::move(target)));
    }

  private:
    void ScheduleProjection() {
      // The callback carries no projection state. The deferred fan-out
      // re-resolves this observer's immutable generation through
      // WorkspaceState and ignores it after dismissal/promotion.
      TangentBrowserView::SyncPeekProjectionsToAllWindows();
    }

    void PostCompletion(PeekResponseDecision decision) {
      workspace::PeekTarget target = target_;
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target, PeekResponseDecision decision) {
                TangentWorkspaceService::GetInstance()->CompletePeekOpening(
                    std::move(target), decision);
              },
              std::move(target), decision));
    }

    workspace::PeekTarget target_;
  };

  // A Peek is a transient preview the user is looking at or just parked;
  // Memory Saver must not reclaim it. Null-safe: a tab can lack a lifecycle
  // unit in a test without the full tab helpers.
  static void SetPeekAutoDiscardable(content::WebContents *contents,
                                     bool auto_discardable) {
    if (auto *unit =
            contents ? resource_coordinator::TabLifecycleUnitExternal::
                           FromWebContents(contents)
                     : nullptr) {
      unit->SetAutoDiscardable(auto_discardable);
    }
  }

  static PeekOverlayPresenter *
  PresenterFor(const workspace::PeekPlacement &placement) {
    TangentBrowserView *view =
        ResolveViewportView(placement.viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    return transplant ? transplant->peek_presenter() : nullptr;
  }

  static PeekAttachmentTarget
  AttachmentTarget(const workspace::PeekTarget &target, Browser *home,
                   content::WebContents *contents) {
    PeekAttachmentTarget attachment;
    attachment.generation = target.generation;
    attachment.anchor_tab_id = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.anchor_tab_id.value()));
    attachment.peek_tab_id = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.peek_tab_id.value()));
    attachment.home = home;
    attachment.contents = contents;
    return attachment;
  }

  static bool SameTarget(const PeekAttachmentTarget &left,
                         const PeekAttachmentTarget &right) {
    return left.generation == right.generation &&
           left.anchor_tab_id == right.anchor_tab_id &&
           left.peek_tab_id == right.peek_tab_id &&
           left.contents == right.contents && left.home == right.home;
  }

  bool ResolveResource(const workspace::PeekTarget &target, Browser **host,
                       content::WebContents **contents) const {
    const workspace::PeekRecord *record =
        TangentWorkspaceService::GetInstance()->state().FindPeek(target);
    *host = record ? TangentPresenterManager::GetInstance()->ResolvePeekHost(
                         record->peek_host_incarnation)
                   : nullptr;
    *contents = *host ? ResolveTabInHost(*host, target.peek_tab_id) : nullptr;
    return record && *host && *contents;
  }

  static bool PresenterHoldsTargetSomewhere(
      const workspace::PeekTarget &target) {
    const std::array<uint8_t, 16> anchor_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.anchor_tab_id.value()));
    const std::array<uint8_t, 16> peek_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.peek_tab_id.value()));
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      Browser *browser =
          window ? tangent::BrowserForInterface(window) : nullptr;
      BrowserView *browser_view =
          browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
      TangentBrowserView *view =
          browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                       : nullptr;
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      PeekOverlayPresenter *presenter =
          transplant ? transplant->peek_presenter() : nullptr;
      if (!presenter || !presenter->is_attached()) {
        continue;
      }
      const PeekAttachmentTarget &attached = presenter->target();
      if (attached.generation == target.generation &&
          attached.anchor_tab_id == anchor_bytes &&
          attached.peek_tab_id == peek_bytes) {
        return true;
      }
    }
    return false;
  }

  bool ValidateOldPlacement(
      const workspace::PeekTarget &target,
      const std::optional<workspace::PeekPlacement> &placement) const {
    Browser *host = nullptr;
    content::WebContents *contents = nullptr;
    if (!ResolveResource(target, &host, &contents)) {
      return false;
    }
    if (!placement) {
      // The fact being validated is attachment absence, and its authority is
      // the presenters, not visibility: an Opening contents runs VISIBLE for
      // renderer priority, and even a hidden one always has a top-level window
      // (the kPeek host's own), so neither visibility nor window-parentage can
      // prove the negative.
      return !PresenterHoldsTargetSomewhere(target);
    }
    TangentBrowserView *view =
        ResolveViewportView(placement->viewport_id.value());
    PeekOverlayPresenter *presenter =
        view && view->transplant_controller()
            ? view->transplant_controller()->peek_presenter()
            : nullptr;
    const PeekAttachmentTarget expected =
        AttachmentTarget(target, host, contents);
    return presenter && presenter->is_attached() &&
           SameTarget(presenter->target(), expected) &&
           presenter
               ->SetBounds(expected, presenter->bounds(),
                           presenter->corner_radius())
               .verified();
  }

  bool PlaceExact(const workspace::PeekTarget &target,
                  const std::optional<workspace::PeekPlacement> &placement,
                  std::optional<gfx::Rect> forced_bounds = std::nullopt,
                  int forced_corner_radius = 0) {
    Browser *host = nullptr;
    content::WebContents *contents = nullptr;
    if (!ResolveResource(target, &host, &contents)) {
      return false;
    }
    // First remove this exact target from any former viewport. The immutable
    // target comparison prevents touching a replacement generation.
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      Browser *browser =
          window ? tangent::BrowserForInterface(window) : nullptr;
      BrowserView *browser_view =
          browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
      TangentBrowserView *view =
          browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                       : nullptr;
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      if (transplant) {
        PeekOverlayPresenter *presenter = transplant->peek_presenter();
        if (!presenter || !presenter->is_attached()) {
          continue;
        }
        const PeekAttachmentTarget &attached = presenter->target();
        if (attached.generation == target.generation &&
            attached.anchor_tab_id ==
                TangentTabId::ToBytes(
                    base::Uuid::ParseLowercase(target.anchor_tab_id.value())) &&
            attached.peek_tab_id ==
                TangentTabId::ToBytes(
                    base::Uuid::ParseLowercase(target.peek_tab_id.value()))) {
          const PeekAttachmentReceipt parked = presenter->Park(attached);
          if (!parked.verified()) {
            LOG(ERROR) << "tangent: peek park unverified for generation "
                       << attached.generation
                       << " parent_verified=" << parked.parent_verified
                       << " visibility_verified="
                       << parked.visibility_verified;
            return false;
          }
        }
      }
    }
    if (!placement) {
      // Parked is HIDDEN by invariant. Opening ran the contents visible for
      // renderer priority (early visibility), so a Parked completion APPLIES
      // the hidden state rather than merely verifying it.
      contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
      return contents->GetVisibility() == content::Visibility::HIDDEN;
    }
    TangentBrowserView *view =
        ResolveViewportView(placement->viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!view || !transplant || !view->GetWidget()) {
      return false;
    }
    view->GetWidget()->LayoutRootViewIfNecessary();
    const std::optional<TangentPeekPresentation::GeometryReceipt> geometry =
        forced_bounds ? std::nullopt : view->peek_presentation().bounds();
    PeekOverlayPresenter *presenter = transplant->peek_presenter();
    if ((!forced_bounds && !geometry) || !presenter) {
      return false;
    }
    const gfx::Rect bounds = forced_bounds ? *forced_bounds : geometry->bounds;
    const int corner_radius =
        forced_bounds ? forced_corner_radius : geometry->corner_radius;
    PeekAttachmentReceipt receipt = presenter->Attach(
        AttachmentTarget(target, host, contents), bounds, corner_radius);
    if (!receipt.attached) {
      return false;
    }
    // NativeViewHost positions the NSView during layout, which Attach only
    // schedules; force it and re-take the receipt so frame verification
    // reads the settled frame (the old check compared the presenter's claim
    // to itself and could not fail).
    view->GetWidget()->LayoutRootViewIfNecessary();
    receipt = presenter->VerifyAttached();
    return receipt.attached && receipt.verified() && receipt.bounds == bounds;
  }

  bool RetireExact(workspace::PeekHostHandle handle,
                   const workspace::TabId &tab_id) {
    auto observer = observers_.find(handle);
    if (observer != observers_.end()) {
      observer->second->Stop();
      observers_.erase(observer);
    }
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(handle);
    bool retired = true;
    if (host) {
      retired = DiscardTabFromHost(host, tab_id) &&
                host->tab_strip_model()->count() == 0;
    }
    TangentPresenterManager::GetInstance()->RetirePeekHost(handle);
    return retired && !TangentPresenterManager::GetInstance()->ResolvePeekHost(handle);
  }

  std::map<workspace::PeekHostHandle, std::unique_ptr<ContentsObserver>>
      observers_;
};
}  // namespace

std::unique_ptr<workspace::PeekBackend> MakePeekBackend() {
  return std::make_unique<ProductionPeekBackend>();
}

}  // namespace tangent::production
