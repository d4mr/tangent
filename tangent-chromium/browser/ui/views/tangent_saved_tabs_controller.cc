// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::FindProfileLiveTab;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::SavedTargetForRow;
using browser_view_internal::TabTargetForContents;

TangentSavedTabsController::TangentSavedTabsController(TangentBrowserView& view)
    : view_(view) {}

TangentSavedTabsController::~TangentSavedTabsController() = default;

void TangentSavedTabsController::SaveTab(
    workspace::TabTarget target,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.space_id || resolved.is_favorite) {
    return;
  }
  const std::string space_id = resolved.space_id->value();
  Profile* profile = resolved.host->GetProfile();
  std::optional<workspace::SpaceRecord> space = service->FindSpace(space_id);
  content::WebContents* contents = resolved.contents;
  if (!space || space->profile_key != target.profile_key || !profile ||
      !contents) {
    return;
  }
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  std::u16string title = contents->GetTitle();
  if (title.empty() || title == u"about:blank" || title == u"New Tab") {
    const std::string url_host(contents->GetVisibleURL().host());
    title = base::UTF8ToUTF16(url_host.empty() ? "Untitled" : url_host);
  }
  const GURL url = contents->GetVisibleURL();
  // `before` names a row of the space folder itself; the bridge resolves it
  // against the model now and refuses an anchor that is gone.
  if (!bridge->AddRow(space_uuid, space->name, url, title, before,
                      TangentTabId::GetOrCreate(contents))) {
    LOG(ERROR) << "Saved row add rejected by authoritative bridge";
    return;
  }
  view_->SyncTabsToAllWindows();
  view_->SyncSavedTabsToAllWindows();
}

void TangentSavedTabsController::Activate(workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || view_->ActiveSpaceIdString() != target.space_id.value()) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  if (row->is_favorite) {
    // Favorites are per-profile shared live instances backed by the profile's
    // FAVORITES host — never by the committed space's host, so cross-space
    // activation cannot leak any space host's active tab.
    MaterializeOrActivateFavorite(*row, resolved.profile);
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  // The row's own space host, named by the command target. The
  // ActiveSpaceIdString() comparison above only authorizes the command; it is
  // never where the tab is looked up or born.
  Browser* host = service->SpaceHostBrowser(target.space_id.value());
  if (host && TangentTabId::FindInModel(host->tab_strip_model(), tab_id)) {
    // Already loaded: activate here (own-model activate, or move it here when
    // another window of this space owns it). Resolve by the durable tab UUID; a
    // former runtime session id may have been reused after unload.
    view_->HandleTabSelected(workspace::TabTarget{
        target.profile_key, workspace::TabId(tab_id.AsLowercaseString())});
    return;
  }
  // The saved row (already resolved above for the durable tab id) is the sole
  // URL authority for materialization.
  const GURL url = row->url;
  if (!url.is_valid()) {
    return;
  }
  // Materialization writes the saved GUID into the explicit space entry before
  // mounting, so it can never flash in Today or be attributed by a shell
  // Browser's active space. It goes straight to the target's host: the
  // address-bar router (OpenGpuiUrl) re-derived the space from the window
  // and dropped the birth whenever the transplant disagreed with the
  // displayed tab.
  if (!host) {
    LOG(ERROR) << "Cannot materialize saved row: its space has no host "
               << target.space_id.value();
    return;
  }
  view_->MaterializeGpuiUrlInSpace(host, target.space_id.value(), url, guid);
}

void TangentSavedTabsController::MaterializeOrActivateFavorite(
    const TangentSavedTabBridge::Row& row,
    Profile* profile) {
  const base::Uuid tab_id = row.tab_id;
  const TangentWorkspaceService::ResolvedTabTarget live =
      FindProfileLiveTab(profile, tab_id);
  if (live) {
    if (live.is_favorite) {
      view_->HandleTabSelected(TabTargetForContents(live.contents));
      return;
    }
    const base::Uuid source_space = base::Uuid::ParseLowercase(
        live.space_id ? live.space_id->value() : std::string());
    if (!source_space.is_valid()) {
      return;
    }
    TangentWorkspaceService::GetInstance()->SetFavorite(
        SavedTargetForRow(profile, source_space, row),
        tab_id.AsLowercaseString(), /*favorite=*/true,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> view,
               workspace::TabTarget resolved_tab,
               workspace::FavoriteMutationOutcome outcome) {
              if (view &&
                  outcome == workspace::FavoriteMutationOutcome::kCommitted) {
                view->HandleTabSelected(std::move(resolved_tab));
                view->SyncTabsToAllWindows();
                view->SyncSavedTabsToAllWindows();
              }
            },
            view_->weak_factory_.GetWeakPtr(),
            TabTargetForContents(live.contents)));
    return;
  }
  TangentPresenterManager* hosts = TangentPresenterManager::GetInstance();
  // Lazy per-profile favorites host, created with kFavoritesHost identity in
  // CreateParams on the profile's first favorite materialization.
  Browser* favorites_host = hosts->GetOrCreateFavoritesBrowser(profile);
  if (!favorites_host) {
    LOG(ERROR) << "Tangent: cannot create favorites host for favorite "
               << row.saved_id;
    return;
  }
  TabStripModel* favorites_model = favorites_host->tab_strip_model();
  // Row-scoped resolution: a favorite materialization resolves ONLY in the
  // favorites host.
  content::WebContents* instance =
      TangentTabId::FindInModel(favorites_model, tab_id);
  if (!instance) {
    // Not live anywhere: materialize into the FAVORITES host from the row's
    // durable identity + URL (the row is the sole URL authority). Mirrors
    // MaterializeGpuiUrlInSpace's restored-tab path, minus space
    // attribution.
    if (!row.url.is_valid()) {
      return;
    }
    VLOG(1) << "Tangent: materializing favorite " << tab_id
            << " fresh in the FAVORITES host (not live anywhere)";
    sessions::SerializedNavigationEntry navigation;
    navigation.set_index(0);
    navigation.set_virtual_url(row.url);
    navigation.set_transition_type(ui::PAGE_TRANSITION_AUTO_BOOKMARK);
    navigation.set_is_restored(true);
    std::vector<sessions::SerializedNavigationEntry> navigations;
    navigations.push_back(std::move(navigation));
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab_id.AsLowercaseString());
    instance = chrome::AddRestoredTab(
        favorites_host, navigations, favorites_model->count(),
        /*selected_navigation=*/0, /*extension_app_id=*/std::string(),
        /*group=*/std::nullopt, /*select=*/true,
        /*pin=*/false, base::TimeTicks(), base::Time(),
        /*session_storage_namespace=*/nullptr,
        sessions::SerializedUserAgentOverride(), extra_data,
        /*from_session_restore=*/false,
        /*is_active_browser=*/std::nullopt);
    const base::Uuid* restored_id =
        instance ? TangentTabId::Get(instance) : nullptr;
    if (!restored_id || *restored_id != tab_id) {
      if (instance) {
        favorites_model->CloseWebContentsAt(
            favorites_model->GetIndexOfWebContents(instance),
            TabCloseTypes::CLOSE_NONE);
      }
      LOG(ERROR) << "Tangent: failed to restore favorite stable identity";
      return;
    }
  }
  // Present the shared instance through the workspace SelectTab op: checked
  // native attach from the favorites host, displayed-tab commit, NO
  // ActivateTabAt on any space host — a focused viewport's favorite display
  // activates in the FAVORITES host instead (active-follows-focus, via the
  // coordinator's ActivateFavorite seam).
  view_->HandleTabSelected(TabTargetForContents(instance));
  view_->SyncTabsToAllWindows();
  view_->SyncSavedTabsToAllWindows();
}

void TangentSavedTabsController::Unload(workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  if (row->is_favorite) {
    // A favorite's live instance lives in the profile's FAVORITES host; unload
    // closes it there. The displayed-tab record (if this or another viewport
    // presents it) resolves to nothing after the removal and the deferred
    // refresh falls back per the resolution chain. Favorite resolution is
    // favorites-host only; there is no space-host fallback.
    Browser* favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
            resolved.profile);
    TabStripModel* favorites_model =
        favorites_host ? favorites_host->tab_strip_model() : nullptr;
    content::WebContents* instance =
        favorites_model ? TangentTabId::FindInModel(favorites_model, tab_id)
                        : nullptr;
    const int index = favorites_model
                          ? favorites_model->GetIndexOfWebContents(instance)
                          : TabStripModel::kNoTab;
    if (instance && index != TabStripModel::kNoTab) {
      favorites_model->CloseWebContentsAt(
          index, TabCloseTypes::CLOSE_USER_GESTURE |
                     TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
    }
    return;
  }
  Browser* host = nullptr;
  const auto hosts = service->LiveSpaceHosts();
  for (const auto& [host_space_id, candidate] : hosts) {
    if (host_space_id == target.space_id.value()) {
      host = candidate;
      break;
    }
  }
  content::WebContents* contents =
      host ? TangentTabId::FindInModel(host->tab_strip_model(), tab_id)
           : nullptr;
  if (!host || !contents ||
      host->tab_strip_model()->GetIndexOfWebContents(contents) ==
          TabStripModel::kNoTab) {
    return;
  }
  // The unload is the TabStripModel removal itself: the row persists in its
  // folder either way, and "unloaded" is just the absence of a live tab with
  // its identity, so there is no unload state to record. A canceled
  // beforeunload leaves the tab, and therefore the projection, as it was.
  // (A write-only pending-unload map stood here; nothing ever read it.)
  view_->HandleTabClosed(workspace::TabTarget{
      target.profile_key, workspace::TabId(tab_id.AsLowercaseString())});
}

void TangentSavedTabsController::SetFavorite(workspace::SavedTarget target,
                                             bool favorite) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  // Thin UI adapter: resolve the durable tab binding, then enqueue the one
  // coordinator transaction. All host movement, durable commit, display
  // re-record, publication, and failure snap-back live behind that op.
  const std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || row->is_folder || !row->tab_id.is_valid()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->SetFavorite(
      std::move(target), row->tab_id.AsLowercaseString(), favorite);
}

void TangentSavedTabsController::CreateFolder(workspace::ProfileKey profile_key,
                                              const std::string& space_id) {
  // The space menu can target any space in the rail, not just the displayed
  // one — resolve the space's own (loaded) profile, as the saved sync does.
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space || space->profile_key != profile_key) {
    return;
  }
  Profile* profile = FindLoadedSpaceProfile(
      LoadedSpaceProfiles(view_->browser()->GetProfile()),
      space->profile_key.value());
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  const std::optional<base::Uuid> folder_id =
      bridge->CreateFolder(space_uuid, space->name, u"New Folder");
  if (!folder_id) {
    return;
  }
  // Push the new folder row to every window FIRST so the rename editor's
  // seed (the row title) exists in this window's projection, then open the
  // inline rename for it — only when the folder is in THIS window's
  // displayed space (the editor renders in that space's column).
  view_->SyncSavedTabsToAllWindows();
  if (view_->gpui_handle_ && space_id == view_->ActiveSpaceIdString()) {
    BeginSavedFolderRenameGpuiMac(view_->gpui_handle_,
                                  folder_id->AsLowercaseString(),
                                  ProfileRuntimeKey(profile), space_id);
  }
}

void TangentSavedTabsController::Rename(workspace::SavedTarget target,
                                        const std::string& name,
                                        bool expect_folder) {
  // An editor belongs to the presented space that opened it. A switch cancels
  // that authority to commit; this comparison is only an authorization check.
  // Object lookup still uses the complete command target below, never ambient
  // DisplayedProfile() state.
  if (target.space_id.value() != view_->ActiveSpaceIdString()) {
    return;
  }
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || name.empty() ||
      resolved.node->is_folder() != expect_folder ||
      (!expect_folder && !resolved.node->is_url())) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  if (resolved.bridge->RenameNode(space_id, guid, base::UTF8ToUTF16(name),
                                  expect_folder)) {
    view_->SyncSavedTabsToAllWindows();
  }
}

void TangentSavedTabsController::MoveToFolder(
    workspace::SavedTarget target,
    const std::string& folder_id,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  TangentSavedTabBridge* bridge = resolved.bridge;
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  // Empty folder_id targets the space folder root; the bridge fails closed
  // on anything outside the space tree (favorites move via SetFavorite).
  std::optional<base::Uuid> folder;
  if (!folder_id.empty()) {
    const base::Uuid parsed = base::Uuid::ParseLowercase(folder_id);
    if (!parsed.is_valid()) {
      return;
    }
    folder = parsed;
  }
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForSavedId(space_id, guid);
  if (row && row->is_favorite && !row->is_folder && row->tab_id.is_valid()) {
    // One durable intent crosses the UI boundary. The coordinator holds it
    // behind any profile rebind, moves the live instance with an exact receipt,
    // then moves the BookmarkModel row directly into this placement. The
    // placement stays identities until that commit resolves it.
    TangentWorkspaceService::GetInstance()->MoveFavoriteToFolder(
        std::move(target), row->tab_id.AsLowercaseString(),
        workspace::SavedRowPlacement{
            folder_id,
            before ? std::make_optional(before->value().AsLowercaseString())
                   : std::nullopt});
    return;
  }
  if (bridge->MoveRow(space_id, guid, folder, before)) {
    view_->SyncSavedTabsToAllWindows();
  }
}

bool TangentSavedTabsController::MaybeUnloadOnClose() {
  // Cmd+W routing (see HandleBrowserCommand):
  //   saved/favorite materialization -> unload (the row survives, unbound,
  //                                     in its folder)
  //   plain tab                      -> false (HandleBrowserCommand closes
  //                                     it through the transplant-aware
  //                                     HandleTabClosed path)
  // The old pinned-favorite fallback is gone with the unloaded-favorite
  // bit: a favorite always IS a row in the profile's Favorites folder, so
  // RowForTabId (which searches that folder too) already routes it here.
  content::WebContents* active = view_->EffectiveActiveWebContents();
  if (!active) {
    return false;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* host = service->CommittedSpaceBrowser(view_->viewport_id_);
  TabStripModel* model = host ? host->tab_strip_model() : nullptr;
  int active_index =
      model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  if (active_index == TabStripModel::kNoTab &&
      service->DisplayedTabIsFavorite(view_->viewport_id_)) {
    // A displayed FAVORITE lives in the profile's favorites host; Cmd+W on it
    // unloads the row like any persistent tab.
    Browser* favorites_host =
        service->FavoritesHostBrowser(view_->viewport_id_);
    model = favorites_host ? favorites_host->tab_strip_model() : nullptr;
    active_index =
        model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  }
  if (active_index == TabStripModel::kNoTab) {
    return false;
  }
  const base::Uuid tab_uuid = TangentTabId::GetOrCreate(active);
  Profile* profile = view_->DisplayedProfile();
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(view_->ActiveSpaceIdString());
  std::optional<TangentSavedTabBridge::Row> saved =
      bridge ? bridge->RowForTabId(space_id, tab_uuid) : std::nullopt;
  if (!saved) {
    return false;
  }
  // Saved materialization: close the contents, keep the row (unloaded).
  Unload(SavedTargetForRow(profile, space_id, *saved));
  return true;
}

}  // namespace tangent
