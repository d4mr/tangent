// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <cstdlib>
#include <optional>
#include <string>
#include <utility>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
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
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"

namespace tangent::production {
namespace {
// Production FavoriteBackend. All Browser/BookmarkModel knowledge is
// confined here; the coordinator sees only checked booleans and value ids.
// The one host holding `tab_id` live in `profile` (a space host or the
// profile's favorites host), from the workspace resolver.
Browser *LiveHostOf(Profile *profile, const TabId &tab_id) {
  return TangentWorkspaceService::GetInstance()
      ->Resolve(workspace::TabTarget{ProfileKey(ProfileRuntimeKey(profile)),
                                     tab_id})
      .host;
}

class ProductionFavoriteBackend : public workspace::FavoriteBackend {
public:
  FavoriteRowResolution ResolveRowAndLiveInstance(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const std::string &saved_id, const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id.value());
    if (!profile || !bridge || !bridge->ready() || !space_uuid.is_valid() ||
        !saved_uuid.is_valid() || !tab_uuid.is_valid()) {
      return {};
    }
    std::optional<TangentSavedTabBridge::Row> row =
        bridge->RowForSavedIdForMutation(space_uuid, saved_uuid);
    if (!row || row->is_folder || row->tab_id != tab_uuid) {
      return {};
    }

    // Identity cardinality is checked across both host classes before any
    // transaction decides whether the durable row is already at its desired
    // membership. This is what translates an externally moved bookmark row:
    // the row may already say Favorite while its one live instance still
    // resides in the space host.
    Browser *space_host =
        TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
            space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    content::WebContents *in_space = ResolveTabInHost(space_host, tab_id);
    content::WebContents *in_favorites =
        ResolveTabInHost(favorites_host, tab_id);
    return {true, row->is_favorite, in_space || in_favorites,
            in_space || in_favorites
                ? std::make_optional(in_favorites != nullptr)
                : std::nullopt};
  }

  workspace::FavoriteTargetPreparation
  PrepareTargetHost(const SpaceId &space_id, const ProfileKey &profile_key,
                    bool favorite) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return {};
    }
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    Browser *target =
        favorite ? hosts->GetOrCreateFavoritesBrowser(profile)
                 : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                       space_id.value());
    std::optional<TangentPresenterManager::RegisteredSpaceHost> created;
    if (!favorite && !target) {
      const std::optional<SpaceRecord> space =
          TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
      // A coordinator binding that currently fails physical resolution stays
      // failed closed until its teardown notification unbinds it. Never
      // create a second host behind an existing binding.
      if (!space || space->profile_key != profile_key || space->host) {
        return {};
      }
      created = hosts->CreateSpaceBrowser(space_id.value(), profile);
      target = created ? created->browser : nullptr;
    }
    if (!target || target->GetProfile() != profile) {
      return {};
    }
    const InternalBrowserRole expected =
        favorite ? InternalBrowserRole::kFavoritesHost
                 : InternalBrowserRole::kSpace;
    if (GetInternalBrowserRole(target->GetSessionID().id()) != expected) {
      return {};
    }
    if (favorite) {
      return {true, std::nullopt};
    }
    const std::optional<SpaceRecord> space =
        TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
    const std::optional<HostHandle> handle =
        created ? std::make_optional(created->handle)
                : (space ? space->host : std::nullopt);
    if (!handle) {
      return {};
    }
    return {true, PreparedHost{space_id, profile_key, *handle}};
  }

  bool BeginProjectionSuppression(const ProfileKey &profile_key) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || !bridge->BeginFavoriteTransactionProjectionSuppression()) {
      return false;
    }
    ExtensionTopology::GetInstance()->BeginEmitSuppression();
    return true;
  }

  void EndProjectionSuppression(const ProfileKey &profile_key) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    CHECK(bridge);
    bridge->EndFavoriteTransactionProjectionSuppression();
    // End extension suppression last: ending the Saved/GPUI barrier may
    // synchronously fan out observers. Their EmitDiffs calls remain dirty-only
    // until this outer barrier derives the completed transaction once.
    ExtensionTopology::GetInstance()->EndEmitSuppression();
  }

  std::optional<FavoriteLiveMoveReceipt>
  MoveLiveInstance(const SpaceId &space_id, const ProfileKey &profile_key,
                   const TabId &tab_id, bool favorite, bool activate_target,
                   std::optional<HostHandle> prepared_space_host) override {
    return Move(space_id, profile_key, tab_id, favorite, activate_target,
                prepared_space_host);
  }

  bool UndoLiveInstanceMove(const FavoriteLiveMoveReceipt &receipt) override {
    Profile *profile = LoadedProfileForKey(receipt.profile_key.value());
    if (!profile) {
      return false;
    }
    Browser *space_host =
        receipt.prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *receipt.prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  receipt.space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    Browser *original_source =
        receipt.moved_to_favorite ? space_host : favorites_host;
    Browser *original_target =
        receipt.moved_to_favorite ? favorites_host : space_host;
    return UndoTabModelBetweenHosts(original_source, original_target,
                                    receipt.host_move);
  }

  bool RecoverLiveInstanceToDurableState(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const TabId &tab_id, bool durable_favorite,
      std::optional<HostHandle> prepared_space_host) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    Browser *space_host =
        prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  space_id.value());
    if (!profile && space_host) {
      profile = space_host->GetProfile();
    }
    Browser *favorites_host =
        profile ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                      profile)
                : nullptr;
    if (!space_host || !favorites_host || !profile ||
        space_host->GetProfile() != profile ||
        favorites_host->GetProfile() != profile) {
      // Target retirement during a foreign observer callback makes exact
      // restoration impossible. Unload any surviving wrong-host instance;
      // the BookmarkModel row remains the complete durable recovery state.
      return DiscardTabFromHost(space_host, tab_id) &&
             DiscardTabFromHost(favorites_host, tab_id);
    }
    Browser *durable_host = durable_favorite ? favorites_host : space_host;
    Browser *wrong_host = durable_favorite ? space_host : favorites_host;
    content::WebContents *durable_contents =
        ResolveTabInHost(durable_host, tab_id);
    content::WebContents *wrong_contents = ResolveTabInHost(wrong_host, tab_id);
    if (durable_contents && wrong_contents) {
      return DiscardTabFromHost(wrong_host, tab_id);
    }
    if (durable_contents || !wrong_contents) {
      // Missing from both hosts is the valid unloaded-row state.
      return true;
    }
    const std::optional<FavoriteLiveMoveReceipt> recovered =
        MoveTabModelBetweenFavoriteHosts(
            wrong_host, durable_host, space_id, profile_key, tab_id,
            durable_favorite, /*activate_target=*/false, prepared_space_host);
    if (recovered && ResolveTabInHost(durable_host, tab_id) == wrong_contents &&
        !ResolveTabInHost(wrong_host, tab_id)) {
      return true;
    }
    // Identity/index churn can invalidate the exact receipt a second time.
    // Fail closed to the unloaded saved-row state instead of publishing
    // contradictory host kind.
    return DiscardTabFromHost(durable_host, tab_id) &&
           DiscardTabFromHost(wrong_host, tab_id);
  }

  bool MoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                       const std::string &saved_id, bool favorite,
                       std::optional<SavedRowPlacement> placement) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    if (!bridge || !space_uuid.is_valid() || !saved_uuid.is_valid()) {
      return false;
    }
    const std::optional<SpaceRecord> space =
        TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
    std::optional<TangentSavedTabBridge::InsertBefore> before;
    if (placement && placement->before_saved_id) {
      const auto parsed = base::Uuid::ParseLowercase(*placement->before_saved_id);
      if (!parsed.is_valid()) {
        return false;
      }
      before.emplace(parsed);
    }
    bool moved = false;
    if (placement && !favorite) {
      std::optional<base::Uuid> folder_uuid;
      if (!placement->folder_id.empty()) {
        base::Uuid parsed = base::Uuid::ParseLowercase(placement->folder_id);
        if (!parsed.is_valid()) {
          return false;
        }
        folder_uuid = parsed;
      }
      moved = bridge->MoveFavoriteToFolder(space_uuid, saved_uuid, folder_uuid,
                                           before);
    } else {
      moved = bridge->SetFavorite(space_uuid, space ? space->name : std::string(),
                                  saved_uuid, favorite, before);
    }
    // The bridge verifies its own effect against the model and replays it
    // when a synchronous observer disturbed it; `moved` is that receipt.
    return moved;
  }

  bool RemoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                         const std::string &saved_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    return bridge && space_uuid.is_valid() && saved_uuid.is_valid() &&
           bridge->RemoveRow(space_uuid, saved_uuid);
  }

  bool CanRemoveSpaceFolder(const SpaceId &space_id,
                            const ProfileKey &profile_key) override {
    TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(profile_key.value()));
    return bridge &&
           bridge->CanRemoveSpaceFolder(
               base::Uuid::ParseLowercase(space_id.value()));
  }

  std::string SpaceFolderUuid(const SpaceId &space_id,
                              const ProfileKey &profile_key) override {
    auto *bridge = TangentSavedTabBridge::IfLoaded(
        LoadedProfileForKey(profile_key.value()));
    auto folder = bridge ? bridge->SpaceFolderUuid(
                               base::Uuid::ParseLowercase(space_id.value()))
                         : std::nullopt;
    return folder ? folder->AsLowercaseString() : std::string();
  }

  bool RemoveSpaceFolder(const SpaceId &space_id,
                         const ProfileKey &profile_key) override {
    TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(profile_key.value()));
    return bridge && bridge->RemoveSpaceFolder(
                         base::Uuid::ParseLowercase(space_id.value()));
  }

  bool CanMoveSpaceFolder(const SpaceId &space_id,
                          const ProfileKey &source_profile_key,
                          const ProfileKey &target_profile_key) override {
    TangentSavedTabBridge *source = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(source_profile_key.value()));
    TangentSavedTabBridge *target = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(target_profile_key.value()));
    return source && target &&
           source->CanCopySpaceFolderTo(
               *target, base::Uuid::ParseLowercase(space_id.value()),
               TangentWorkspaceService::GetInstance()->state());
  }

  std::optional<workspace::SpaceFolderCopyReceipt>
  CopySpaceFolderToProfile(const SpaceId &space_id,
                           const ProfileKey &source_profile_key,
                           const ProfileKey &target_profile_key) override {
    TangentSavedTabBridge *source = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(source_profile_key.value()));
    TangentSavedTabBridge *target = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(target_profile_key.value()));
    if (!source || !target) {
      return std::nullopt;
    }
    const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
        source->CopySpaceFolderTo(
            *target, base::Uuid::ParseLowercase(space_id.value()),
            TangentWorkspaceService::GetInstance()->state(),
            *SpaceRegistry::GetInstance());
    if (!counts) {
      return std::nullopt;
    }
    return workspace::SpaceFolderCopyReceipt{
        space_id, source_profile_key, target_profile_key,
        counts->source_nodes, counts->copied_nodes,
        counts->folder_uuid};
  }

  void SaveSpaceFolderCopy(const SpaceId& id,
                           const std::optional<ProfileKey>& from,
                           const ProfileKey& to,
                           base::OnceCallback<void(bool, bool)> done) override {
    auto* target = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(to.value()));
    if (!target)
      return std::move(done).Run(false, false);
    const auto space = base::Uuid::ParseLowercase(id.value());
    if (!from)
      return target->CopyBases(space, nullptr, std::move(done));
    auto* source = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(from->value()));
    if (!source)
      return std::move(done).Run(false, false);
    source->SaveSpaceCopy(*target, space, std::move(done));
  }

  bool UndoSpaceFolderCopy(
      const workspace::SpaceFolderCopyReceipt &receipt) override {
    return RemoveSpaceFolder(receipt.space_id, receipt.target_profile_key);
  }

  SavedSpaceLiveResolution ResolveSavedSpaceLiveInstance(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    Browser *source = service->SpaceHostBrowser(source_space_id.value());
    Browser *target = service->SpaceHostBrowser(target_space_id.value());
    if (!profile || !source || !target || source == target ||
        source->GetProfile() != profile || target->GetProfile() != profile) {
      return {};
    }
    Browser *live_host = LiveHostOf(profile, tab_id);
    if (live_host && live_host != source && live_host != target) {
      return {};
    }
    return {true, live_host != nullptr, live_host == target};
  }

  FavoriteLiveResolution
  ResolveFavoriteLiveInstance(const ProfileKey &profile_key,
                              const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return {};
    }
    Browser *live_host = LiveHostOf(profile, tab_id);
    return {true, live_host != nullptr,
            live_host &&
                live_host == TangentPresenterManager::GetInstance()
                                 ->GetFavoritesBrowser(profile)};
  }

  std::optional<SavedSpaceLiveMoveReceipt> MoveSavedLiveInstanceBetweenSpaces(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id,
      std::optional<size_t> target_index) override {
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    return MoveTabModelBetweenSpaceHosts(
        service->SpaceHostBrowser(source_space_id.value()),
        service->SpaceHostBrowser(target_space_id.value()), source_space_id,
        target_space_id, profile_key, tab_id, target_index);
  }

  ExtensionTabMoveResolution ResolveExtensionTabMove(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id) override {
    const SavedSpaceLiveResolution live = ResolveSavedSpaceLiveInstance(
        source_space_id, target_space_id, profile_key, tab_id);
    if (!live.success || !live.has_live_instance || live.live_in_target) {
      return {};
    }
    return ResolveMoveBinding(source_space_id, profile_key, tab_id);
  }

  ExtensionTabMoveResolution ResolveMoveBinding(
      const SpaceId& source_space_id, const ProfileKey& profile_key,
      const TabId& tab_id) {
    Profile* profile = LoadedProfileForKey(profile_key.value());
    auto* bridge = profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
    const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id.value());
    if (!bridge || !bridge->ready() || !tab_uuid.is_valid()) {
      return {};
    }

    std::optional<std::string> saved_id;
    size_t matches = 0;
    for (const SpaceRecord &space :
         TangentWorkspaceService::GetInstance()->state().Snapshot().spaces) {
      if (space.profile_key != profile_key) {
        continue;
      }
      const base::Uuid space_uuid =
          base::Uuid::ParseLowercase(space.id.value());
      for (const TangentSavedTabBridge::Row &row :
           bridge->RowsForSpace(space_uuid)) {
        if (!row.is_folder && row.tab_id == tab_uuid) {
          ++matches;
          if (space.id == source_space_id) {
            saved_id = row.saved_id.AsLowercaseString();
          }
        }
      }
    }
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      if (row.tab_id == tab_uuid) {
        ++matches;
      }
    }
    if (matches > 1 || (matches == 1 && !saved_id)) {
      return {};
    }
    return {true, std::move(saved_id)};
  }

  std::optional<SavedRowSpaceMoveReceipt>
  MoveSavedRowBetweenSpaces(const SpaceId &source_space_id,
                            const SpaceId &target_space_id,
                            const ProfileKey &profile_key, const TabId &tab_id,
                            const std::string &saved_id,
                            std::optional<size_t> target_index) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return std::nullopt;
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const std::optional<SpaceRecord> target =
        TangentWorkspaceService::GetInstance()->FindSpace(
            target_space_id.value());
    const base::Uuid source_uuid =
        base::Uuid::ParseLowercase(source_space_id.value());
    const base::Uuid target_uuid =
        base::Uuid::ParseLowercase(target_space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    if (!bridge || !target || target->profile_key != profile_key ||
        !source_uuid.is_valid() || !target_uuid.is_valid() ||
        !saved_uuid.is_valid()) {
      return std::nullopt;
    }
    const std::optional<TangentSavedTabBridge::SpaceMoveReceipt> receipt =
        bridge->MoveRowBetweenSpaces(source_uuid, target_uuid, target->name,
                                     saved_uuid, target_index);
    if (!receipt) {
      return std::nullopt;
    }
    return SavedRowSpaceMoveReceipt{
        source_space_id,
        target_space_id,
        profile_key,
        tab_id,
        saved_id,
        receipt->source_parent_id.AsLowercaseString(),
        receipt->target_parent_id.AsLowercaseString(),
        receipt->source_index,
        receipt->target_index,
        receipt->target_folder_created};
  }

  std::optional<workspace::SelectionTabMoveResolution> ResolveSelectionTabMove(
      const SpaceId& source,
      const SpaceId& destination,
      const ProfileKey& profile,
      const workspace::SidebarTabTarget& row,
      const std::optional<std::string>& before) override {
    auto* service = TangentWorkspaceService::GetInstance();
    std::optional<std::string> saved_id;
    TabId tab_id;
    if (const auto* saved = std::get_if<workspace::SavedTarget>(&row)) {
      if (saved->space_id != source || saved->profile_key != profile) {
        return std::nullopt;
      }
      const auto resolved = service->Resolve(*saved);
      const auto space_uuid = base::Uuid::ParseLowercase(source.value());
      const auto saved_uuid =
          base::Uuid::ParseLowercase(saved->saved_id.value());
      const auto saved_row =
          resolved ? resolved.bridge->RowForSavedId(space_uuid, saved_uuid)
                   : std::nullopt;
      if (!saved_row || saved_row->is_favorite || saved_row->is_folder ||
          !saved_row->tab_id.is_valid() ||
          resolved.bridge->SavedSplitForTabId(space_uuid, saved_row->tab_id)) {
        return std::nullopt;
      }
      saved_id = saved->saved_id.value();
      tab_id = TabId(saved_row->tab_id.AsLowercaseString());
    } else {
      const auto& live = std::get<workspace::TabTarget>(row);
      if (live.profile_key != profile) {
        return std::nullopt;
      }
      tab_id = live.tab_id;
    }

    // The destination may be empty or in another profile. Only the
    // source authority can say whether this row currently owns a live tab.
    const auto live = service->Resolve(TabTarget{profile, tab_id});
    if (!live && !saved_id) {
      return std::nullopt;
    }
    if (live) {
      if (live.is_favorite || live.space_id != source) {
        return std::nullopt;
      }
      TabStripModel* model = live.host->tab_strip_model();
      const int index = model->GetIndexOfWebContents(live.contents);
      const auto binding = ResolveMoveBinding(source, profile, tab_id);
      if (!binding.success || binding.saved_id != saved_id ||
          index == TabStripModel::kNoTab || model->GetSplitForTab(index)) {
        return std::nullopt;
      }
    }
    workspace::SelectionTabMoveResolution plan{
        tab_id, saved_id, static_cast<bool>(live), std::nullopt, std::nullopt};
    if (!before) {
      return plan;
    }
    auto* to = service->SpaceHostBrowser(destination.value());
    if (!to) {
      return std::nullopt;
    }
    if (saved_id) {
      auto* bridge = TangentSavedTabBridge::GetForProfile(to->GetProfile());
      if (!bridge || !bridge->ready()) {
        return std::nullopt;
      }
      size_t index = 0;
      for (const auto& sibling : bridge->RowsForSpace(
               base::Uuid::ParseLowercase(destination.value()))) {
        if (sibling.depth == 0) {
          if (sibling.saved_id.AsLowercaseString() == *before) {
            plan.insertion = index;
            plan.before_saved = before;
            return plan;
          }
          ++index;
        }
      }
      return std::nullopt;
    }
    auto* sibling = ResolveTabInHost(to, TabId(*before));
    auto* model = to->tab_strip_model();
    const int index = sibling ? model->GetIndexOfWebContents(sibling)
                              : TabStripModel::kNoTab;
    if (!model->ContainsIndex(index) ||
        (index > 0 && model->GetSplitForTab(index) &&
         model->GetSplitForTab(index) == model->GetSplitForTab(index - 1))) {
      return std::nullopt;
    }
    plan.insertion = index;
    return plan;
  }

  std::optional<workspace::ProfileTabMoveReceipt> ReopenInProfile(
      const SpaceRecord& source, const SpaceRecord& destination,
      const workspace::SelectionTabMoveResolution& tab) override {
    auto* service = TangentWorkspaceService::GetInstance();
    auto* from = service->SpaceHostBrowser(source.id.value());
    auto* to = service->SpaceHostBrowser(destination.id.value());
    Profile* profile = LoadedProfileForKey(source.profile_key.value());
    if (!profile || !to || profile == to->GetProfile() ||
        ProfileRuntimeKey(to->GetProfile()) != destination.profile_key.value() ||
        (tab.live && (!from || from->GetProfile() != profile))) {
      return std::nullopt;
    }
    auto* old_bridge = TangentSavedTabBridge::GetForProfile(profile);
    auto* new_bridge = TangentSavedTabBridge::GetForProfile(to->GetProfile());
    const auto src = base::Uuid::ParseLowercase(source.id.value());
    const auto dst = base::Uuid::ParseLowercase(destination.id.value());
    const auto saved = tab.saved_id ? old_bridge->RowForSavedIdForMutation(
        src, base::Uuid::ParseLowercase(*tab.saved_id)) : std::nullopt;
    if (tab.saved_id && (!saved || saved->is_favorite || saved->is_folder ||
                         saved->tab_id.AsLowercaseString() != tab.tab_id.value())) {
      return std::nullopt;
    }

    // Only a URL crosses the profile boundary. No history, form data,
    // referrer, opener or session storage. Never discard an editing prompt.
    const auto portable = [](const GURL& url) {
      return url.is_valid() && (url.SchemeIsHTTPOrHTTPS() || url.SchemeIsFile()) &&
             !url.has_username() && !url.has_password();
    };
    auto* original = tab.live ? ResolveTabInHost(from, tab.tab_id) : nullptr;
    if ((saved && !portable(saved->url)) ||
        (tab.live && (!original || TangentContentEngine::IsCarrier(original) ||
                      !portable(original->GetLastCommittedURL())))) {
      return std::nullopt;
    }
    if (original) {
      bool needs_confirmation = false;
      original->GetPrimaryMainFrame()->ForEachRenderFrameHost(
          [&](content::RenderFrameHost* frame) {
            needs_confirmation |= frame->CouldDisplayBeforeUnloadDialog();
          });
      if (needs_confirmation) {
        return std::nullopt;
      }
    }
    auto* target = to->tab_strip_model();
    const auto selection = CaptureSelection(target);
    const int count = target->count();
    base::Uuid id;
    if (original) {
      const GURL url = original->GetLastCommittedURL();
      const int index = !saved && tab.insertion
                            ? static_cast<int>(*tab.insertion) : count;
      // Inserting before the active tab shifts its index without changing
      // its identity. Keep the unmodified selection as the undo receipt.
      auto expected = selection;
      for (auto& selected : expected.selected_indices) {
        selected += selected >= static_cast<size_t>(index);
      }
      for (auto* position : {&expected.active_index, &expected.anchor_index}) {
        if (*position && **position >= static_cast<size_t>(index)) {
          ++**position;
        }
      }
      auto* opened = chrome::AddAndReturnTabAt(to, url, index, /*foreground=*/false);
      if (!opened) {
        return std::nullopt;
      }
      id = TangentTabId::GetOrCreate(opened);
      const TabId new_id(id.AsLowercaseString());
      if (ResolveTabInHost(to, new_id) != opened ||
          opened->GetBrowserContext() != to->GetProfile() ||
          target->count() != count + 1 ||
          target->GetIndexOfWebContents(opened) != index ||
          (count && CaptureSelection(target) != expected) ||
          ResolveTabInHost(from, tab.tab_id) != original ||
          original->GetLastCommittedURL() != url) {
        DiscardTabFromHost(to, new_id);
        RestoreSelection(target, selection);
        return std::nullopt;
      }
    } else {
      id = base::Uuid::GenerateRandomV4();
    }

    // Preserve pinning independently of whether the saved tab was loaded.
    const bool had_folder = new_bridge->SpaceFolderUuid(dst).has_value();
    std::optional<base::Uuid> added;
    const auto remove_copy = [=]() {
      bool ok = true;
      if (tab.live) {
        ok = DiscardTabFromHost(to, TabId(id.AsLowercaseString()));
        ok = RestoreSelection(target, selection) && ok;
      }
      return ok;
    };
    const auto rollback = [=](std::optional<base::Uuid> row) {
      bool ok = remove_copy();
      if (row) {
        ok = new_bridge->RemoveRow(dst, *row) && ok;
      }
      if (saved && !had_folder && new_bridge->RowsForSpace(dst).empty()) {
        ok = new_bridge->RemoveSpaceFolder(dst) && ok;
      }
      return ok;
    };
    workspace::ProfileTabMoveReceipt receipt;
    if (saved) {
      std::optional<TangentSavedTabBridge::InsertBefore> before;
      if (tab.before_saved) {
        before.emplace(base::Uuid::ParseLowercase(*tab.before_saved));
      }
      added = new_bridge->AddRow(dst, destination.name, saved->url,
                                 saved->title, before, id);
      const auto copy = added ? new_bridge->RowForSavedIdForMutation(dst, *added)
                              : std::nullopt;
      if (!copy || copy->tab_id != id || copy->url != saved->url ||
          (!saved->icon.empty() &&
           !new_bridge->SetNodeIcon(dst, *added, saved->icon))) {
        rollback(added);
        return std::nullopt;
      }
      receipt.remove_original_row = base::BindOnce(
          [](TangentSavedTabBridge* old_bridge, base::Uuid src,
             std::optional<TangentSavedTabBridge::Row> saved) {
            const auto now = old_bridge->RowForSavedIdForMutation(src, saved->saved_id);
            return now && !now->is_favorite && now->tab_id == saved->tab_id &&
                   now->url == saved->url &&
                   old_bridge->RemoveRow(src, saved->saved_id);
          }, base::Unretained(old_bridge), src, saved);
    }
    if (!original) {
      receipt.undo = base::BindOnce(
          [](decltype(rollback) undo, std::optional<base::Uuid> row) {
            return undo(row);
          }, rollback, added);
      return receipt;
    }

    auto* model = from->tab_strip_model();
    const auto prior = CaptureSelection(model);
    const int index = model->GetIndexOfWebContents(original);
    if (!model->ContainsIndex(index) || model->GetSplitForTab(index) ||
        model->GetTabGroupForTab(index) || model->IsTabPinned(index)) {
      rollback(added);
      return std::nullopt;
    }
    auto detached = model->DetachTabAtForInsertion(index);
    if (!detached) {
      rollback(added);
      return std::nullopt;
    }
    receipt.undo = base::BindOnce(
        [](decltype(rollback) undo, std::optional<base::Uuid> added,
           TabStripModel* model, int index, FavoriteHostSelectionReceipt prior,
           std::unique_ptr<tabs::TabModel> held) {
          auto* original = held->GetContents();
          const bool removed = undo(added);
          model->InsertDetachedTabAt(index, std::move(held), AddTabTypes::ADD_NONE);
          return RestoreSelection(model, prior) && removed &&
                 model->GetWebContentsAt(index) == original;
        }, rollback, added, base::Unretained(model), index, prior, std::move(detached));
    if (ResolveTabInHost(from, tab.tab_id) ||
        !ResolveTabInHost(to, TabId(id.AsLowercaseString()))) {
      std::move(receipt.undo).Run();
      return std::nullopt;
    }
    return receipt;
  }

  bool UndoSavedSpaceLiveMove(
      const SavedSpaceLiveMoveReceipt& receipt) override {
    auto* service = TangentWorkspaceService::GetInstance();
    return receipt.host_move &&
           UndoTabModelBetweenHosts(
               service->SpaceHostBrowser(receipt.source_space_id.value()),
               service->SpaceHostBrowser(receipt.target_space_id.value()),
               *receipt.host_move);
  }

  bool UndoSavedRowMove(const SavedRowSpaceMoveReceipt &receipt) override {
    Profile *profile = LoadedProfileForKey(receipt.profile_key.value());
    if (!profile) {
      return false;
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid saved_id = base::Uuid::ParseLowercase(receipt.saved_id);
    const base::Uuid source_parent_id =
        base::Uuid::ParseLowercase(receipt.source_parent_id);
    const base::Uuid target_parent_id =
        base::Uuid::ParseLowercase(receipt.target_parent_id);
    if (!bridge || !saved_id.is_valid() || !source_parent_id.is_valid() ||
        !target_parent_id.is_valid()) {
      return false;
    }
    return bridge->UndoRowBetweenSpaces(TangentSavedTabBridge::SpaceMoveReceipt{
        saved_id, source_parent_id, target_parent_id, receipt.source_index,
        receipt.target_index, receipt.target_folder_created});
  }

  void SyncSavedTabs(const ProfileKey &profile_key) override {
    SyncSavedTabsToViewportViews();
  }

private:
  std::optional<FavoriteLiveMoveReceipt>
  Move(const SpaceId &space_id, const ProfileKey &profile_key,
       const TabId &tab_id, bool favorite, bool activate_target,
       std::optional<HostHandle> prepared_space_host) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return std::nullopt;
    }
    Browser *space_host =
        prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    Browser *source = favorite ? space_host : favorites_host;
    Browser *target = favorite ? favorites_host : space_host;
    return MoveTabModelBetweenFavoriteHosts(
        source, target, space_id, profile_key, tab_id, favorite,
        activate_target, prepared_space_host);
  }
};
}  // namespace

std::unique_ptr<workspace::FavoriteBackend> MakeFavoriteBackend() {
  return std::make_unique<ProductionFavoriteBackend>();
}

}  // namespace tangent::production
