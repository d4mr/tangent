// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"

#include <algorithm>

#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"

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
    std::optional<TangentSavedTabBridge::InsertBefore> before,
    std::optional<base::Uuid> folder_id) {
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
  const bool into_subfolder = folder_id && folder_id->is_valid();
  // `before` names a row of the space folder (or of `folder_id` when saving
  // directly into a subfolder); create in root then move into the subfolder so
  // the anchor resolves against the target folder.
  std::optional<base::Uuid> added = bridge->AddRow(
      space_uuid, space->name, url, title,
      into_subfolder ? std::nullopt : before,
      TangentTabId::GetOrCreate(contents));
  if (!added) {
    LOG(ERROR) << "Saved row add rejected by authoritative bridge";
    return;
  }
  if (into_subfolder && bridge->MoveRow(space_uuid, *added, folder_id, before)) {
    bridge->ChangeFolderDisclosure(space_uuid, *folder_id,
                                   TangentSavedTabBridge::Disclosure::kReveal);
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
  // A saved split is shown whole: its tile (the folder) shows the split as
  // it stands, or with pane 0 active when unloaded; a row
  // shows it with that pane active.
  if (resolved.node->is_folder()) {
    if (const std::optional<TangentSavedTabBridge::SavedSplit> split =
            resolved.bridge->GetSavedSplit(space_id, guid)) {
      content::WebContents* shown =
          service->DisplayedContents(view_->viewport_id());
      const base::Uuid* shown_id = shown ? TangentTabId::Get(shown) : nullptr;
      const auto active =
          shown_id ? std::ranges::find(split->panes, *shown_id,
                                       &TangentSavedTabBridge::Row::tab_id)
                   : split->panes.end();
      PresentSplit(target, *split,
                   active == split->panes.end()
                       ? 0
                       : static_cast<int>(active - split->panes.begin()));
    }
    return;
  }
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (row && row->tab_id.is_valid()) {
    if (const std::optional<TangentSavedTabBridge::SavedSplit> split =
            resolved.bridge->SavedSplitForTabId(space_id, row->tab_id)) {
      const workspace::SavedTarget folder{
          target.profile_key, target.space_id,
          workspace::SavedId(split->folder_id.AsLowercaseString())};
      const auto active = std::ranges::find(
          split->panes, guid, &TangentSavedTabBridge::Row::saved_id);
      if (active != split->panes.end()) {
        PresentSplit(folder, *split,
                     static_cast<int>(active - split->panes.begin()));
      }
      return;
    }
  }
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

void TangentSavedTabsController::Remove(workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid saved_guid =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  // A saved split's tile removes the split: its folder and all rows.
  if (resolved.node->is_folder()) {
    RemoveSplit(std::move(target));
    return;
  }
  const std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, saved_guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  // Favorite rows use demote-then-remove inside the serialized coordinator
  // transaction. Ordinary rows use the same durable-removal path without a
  // live move, so deletion cannot race a favorite toggle.
  TangentWorkspaceService::GetInstance()->RemoveSavedRow(
      std::move(target), row->tab_id.AsLowercaseString());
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
  // A saved split's tile unloads all panes; HandleTabClosed closes a saved
  // split's panes together, so the first loaded pane is enough.
  if (resolved.node->is_folder()) {
    if (const std::optional<TangentSavedTabBridge::SavedSplit> split =
            resolved.bridge->GetSavedSplit(space_id, guid)) {
      for (const TangentSavedTabBridge::Row& pane : split->panes) {
        const workspace::TabTarget live{
            target.profile_key,
            workspace::TabId(pane.tab_id.AsLowercaseString())};
        if (pane.tab_id.is_valid() && service->Resolve(live)) {
          view_->HandleTabClosed(live);
          return;
        }
      }
    }
    return;
  }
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
    const workspace::TabTarget instance{
        target.profile_key, workspace::TabId(tab_id.AsLowercaseString())};
    if (service->Resolve(instance).is_favorite) {
      service->CloseTab(instance);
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

void TangentSavedTabsController::SetFavorite(
    workspace::SavedTarget target, bool favorite,
    std::optional<workspace::SavedId> before) {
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
      std::move(target), row->tab_id.AsLowercaseString(), favorite,
      /*callback=*/{}, std::move(before));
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
  BeginNewFolderRename(*bridge, profile_key, space_id, *folder_id);
}

void TangentSavedTabsController::GroupTabsInNewFolder(
    const workspace::ProfileKey& profile_key,
    const std::string& space_id,
    const std::vector<TangentSavedTabBridge::FolderTab>& items) {
  auto* service = TangentWorkspaceService::GetInstance();
  const auto space = service->FindSpace(space_id);
  if (!space || space->profile_key != profile_key || space->ephemeral_owner ||
      view_->ActiveSpaceIdString() != space_id) {
    return;
  }
  Profile* profile = FindLoadedSpaceProfile(
      LoadedSpaceProfiles(view_->browser()->GetProfile()), profile_key.value());
  auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
  if (!bridge) {
    return;
  }
  const auto folder = bridge->GroupTabsInNewFolder(
      base::Uuid::ParseLowercase(space_id), space->name, items);
  if (folder) {
    BeginNewFolderRename(*bridge, profile_key, space_id, *folder);
  }
}

void TangentSavedTabsController::BeginNewFolderRename(
    TangentSavedTabBridge& bridge,
    const workspace::ProfileKey& profile_key,
    const std::string& space_id,
    const base::Uuid& folder_id) {
  bridge.ChangeFolderDisclosure(base::Uuid::ParseLowercase(space_id), folder_id,
                                TangentSavedTabBridge::Disclosure::kReveal);
  if (view_->gpui_handle_ && space_id == view_->ActiveSpaceIdString()) {
    // All-window updates coalesce on a later task. The editor needs the
    // new row and its open ancestors in this window before it can start.
    view_->tabs_projection().SyncSavedTabs();
    BeginSavedFolderRenameGpuiMac(view_->gpui_handle_,
                                  folder_id.AsLowercaseString(),
                                  profile_key.value(), space_id);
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
    if (folder) {
      bridge->ChangeFolderDisclosure(space_id, *folder,
                                     TangentSavedTabBridge::Disclosure::kReveal);
    }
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
  Browser* host = service->CommittedSpaceBrowser(view_->viewport_id());
  TabStripModel* model = host ? host->tab_strip_model() : nullptr;
  int active_index =
      model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  if (active_index == TabStripModel::kNoTab &&
      service->DisplayedTabIsFavorite(view_->viewport_id())) {
    // A displayed FAVORITE lives in the profile's favorites host; Cmd+W on it
    // unloads the row like any persistent tab.
    Browser* favorites_host =
        service->FavoritesHostBrowser(view_->viewport_id());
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

namespace {

// What the saved-split commands resolve a target to: its space, profile
// and bridge, ready to write.
struct SplitScope {
  raw_ptr<TangentSavedTabBridge> bridge = nullptr;
  base::Uuid space_id;
  base::Uuid saved_id;

  explicit operator bool() const { return bridge && space_id.is_valid(); }
};

SplitScope ScopeOf(const workspace::SavedTarget& target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  SplitScope scope;
  if (!resolved || !resolved.bridge->ready()) {
    return scope;
  }
  scope.bridge = resolved.bridge;
  scope.space_id = base::Uuid::ParseLowercase(target.space_id.value());
  scope.saved_id = base::Uuid::ParseLowercase(target.saved_id.value());
  return scope;
}

SavedSplitLayout BridgeLayout(split_tabs::SplitTabLayout layout) {
  return layout == split_tabs::SplitTabLayout::kStacked
             ? SavedSplitLayout::kStacked
             : SavedSplitLayout::kSideBySide;
}

// The live split `contents` is a pane of, in its host model.
split_tabs::SplitTabData* LiveSplitOf(Browser* host,
                                      content::WebContents* contents) {
  tabs::TabInterface* tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  const std::optional<split_tabs::SplitTabId> split =
      tab ? tab->GetSplit() : std::nullopt;
  split_tabs::SplitTabData* data =
      split && host ? host->tab_strip_model()->GetSplitData(*split) : nullptr;
  return data && workspace::IsValidSplitPaneCount(data->ListTabs().size())
             ? data
             : nullptr;
}

// A pane's row: what it is called and where it points, as SaveTab names a
// row it saves.
TangentSavedTabBridge::SavedSplitPane PaneRow(content::WebContents* contents) {
  std::u16string title = contents->GetTitle();
  if (title.empty() || title == u"about:blank" || title == u"New Tab") {
    const std::string url_host(contents->GetVisibleURL().host());
    title = base::UTF8ToUTF16(url_host.empty() ? "Untitled" : url_host);
  }
  return TangentSavedTabBridge::SavedSplitPane{
      contents->GetVisibleURL(), std::move(title),
      TangentTabId::GetOrCreate(contents)};
}

}  // namespace

void TangentSavedTabsController::PresentSplit(
    const workspace::SavedTarget& folder,
    const TangentSavedTabBridge::SavedSplit& split,
    int active_pane,
    base::OnceClosure on_shown) {
  if (folder.space_id.value() != view_->ActiveSpaceIdString()) {
    return;
  }
  workspace::SavedSplitPresentation presentation;
  for (const auto& row : split.panes) {
    presentation.panes.push_back(
        {workspace::TabId(row.tab_id.AsLowercaseString()), row.url.spec()});
  }
  presentation.layout = split.layout == SavedSplitLayout::kStacked
                            ? workspace::SplitLayout::kStacked
                            : workspace::SplitLayout::kSideBySide;
  presentation.ratio = split.ratio;
  presentation.active_pane = active_pane;
  TangentWorkspaceService::GetInstance()->PresentSavedSplit(
      view_->viewport_id(), folder.profile_key, std::move(presentation),
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, base::OnceClosure shown,
             workspace::TabSelectionOutcome outcome) {
            if (!view) {
              return;
            }
            if (outcome != workspace::TabSelectionOutcome::kSelected) {
              VLOG(1) << "Tangent: saved split refused ("
                      << static_cast<int>(outcome) << ")";
            } else if (shown) {
              std::move(shown).Run();
            }
            view->SyncTabsToAllWindows();
            view->SyncSavedTabsToAllWindows();
          },
          view_->weak_factory_.GetWeakPtr(), std::move(on_shown)));
}

bool TangentSavedTabsController::SaveSplit(
    workspace::TabTarget pane,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(pane);
  split_tabs::SplitTabData* split =
      resolved ? LiveSplitOf(resolved.host, resolved.contents) : nullptr;
  if (!split) {
    return false;
  }
  if (!resolved.space_id || resolved.is_favorite) {
    return true;
  }
  const std::optional<workspace::SpaceRecord> space =
      service->FindSpace(resolved.space_id->value());
  Profile* profile = resolved.host->GetProfile();
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid =
      base::Uuid::ParseLowercase(resolved.space_id->value());
  if (!space || space->profile_key != pane.profile_key || !bridge ||
      !bridge->ready() || !space_uuid.is_valid()) {
    return true;
  }
  std::vector<TangentSavedTabBridge::SavedSplitPane> rows;
  for (auto* tab : split->ListTabs()) {
    rows.push_back(PaneRow(tab->GetContents()));
  }
  const split_tabs::SplitTabVisualData* shape = split->visual_data();
  const auto folder = bridge->CreateSavedSplit(
      space_uuid, space->name, rows, BridgeLayout(shape->split_layout()),
      shape->split_ratio(), before);
  if (!folder) {
    LOG(ERROR) << "Saved split add rejected by authoritative bridge";
    return true;
  }
  bridge->ChangeFolderDisclosure(space_uuid, *folder,
                                 TangentSavedTabBridge::Disclosure::kReveal);
  view_->SyncTabsToAllWindows();
  view_->SyncSavedTabsToAllWindows();
  return true;
}

void TangentSavedTabsController::UnsaveSplit(workspace::SavedTarget folder) {
  const SplitScope scope = ScopeOf(folder);
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      scope ? scope.bridge->GetSavedSplit(scope.space_id, scope.saved_id)
            : std::nullopt;
  if (!split) {
    return;
  }
  // Resolve the whole group before deleting its bookmarks. A stale folder
  // must not delete rows added while presentation was pending.
  auto remove = base::BindOnce(
      [](base::WeakPtr<TangentBrowserView> view, workspace::SavedTarget folder,
         std::vector<base::Uuid> expected) {
        if (!view) {
          return;
        }
        const auto current = view->saved_tabs_->SavedSplitOf(folder);
        const SplitScope scope = ScopeOf(folder);
        if (scope && current && current->TabIds() == expected &&
            scope.bridge->RemoveSavedSplit(scope.space_id, scope.saved_id)) {
          view->SyncTabsToAllWindows();
          view->SyncSavedTabsToAllWindows();
        }
      },
      view_->weak_factory_.GetWeakPtr(), folder, split->TabIds());
  const workspace::TabTarget first{
      folder.profile_key,
      workspace::TabId(split->panes.front().tab_id.AsLowercaseString())};
  const auto live = TangentWorkspaceService::GetInstance()->Resolve(first);
  const auto* data = live ? LiveSplitOf(live.host, live.contents) : nullptr;
  if (data && live.space_id == folder.space_id &&
      std::ranges::equal(data->ListTabs(), split->panes,
                         [](auto* tab, const auto& row) {
                           const auto* id = TangentTabId::Get(tab->GetContents());
                           return id && *id == row.tab_id;
                         })) {
    std::move(remove).Run();
    return;
  }
  PresentSplit(folder, *split, /*active_pane=*/0, std::move(remove));
}

void TangentSavedTabsController::SeparateSplit(
    workspace::SavedTarget folder,
    std::optional<workspace::TabTarget> shown) {
  const auto split = SavedSplitOf(folder);
  if (!split) {
    return;
  }
  auto dissolve = base::BindOnce(
      [](base::WeakPtr<TangentBrowserView> view, workspace::SavedTarget folder,
         std::vector<base::Uuid> expected, workspace::TabSelectionOutcome result) {
        if (!view || result != workspace::TabSelectionOutcome::kSelected) {
          return;
        }
        const auto current = view->saved_tabs_->SavedSplitOf(folder);
        const SplitScope scope = ScopeOf(folder);
        if (scope && current && current->TabIds() == expected &&
            scope.bridge->DissolveSavedSplit(scope.space_id, scope.saved_id)) {
          view->SyncTabsToAllWindows();
          view->SyncSavedTabsToAllWindows();
        }
      },
      view_->weak_factory_.GetWeakPtr(), folder, split->TabIds());
  const workspace::TabTarget first{
      folder.profile_key,
      workspace::TabId(split->panes.front().tab_id.AsLowercaseString())};
  if (LoadedSavedSplitPanes(first).empty()) {
    std::move(dissolve).Run(workspace::TabSelectionOutcome::kSelected);
    return;
  }
  // A background split has to be presented before the coordinator can
  // separate it. Keep the saved folder intact on either refusal.
  const auto kept = shown.value_or(first);
  const auto ids = split->TabIds();
  const auto active = std::ranges::find(
      ids, base::Uuid::ParseLowercase(kept.tab_id.value()));
  if (kept.profile_key != folder.profile_key || active == ids.end()) {
    return;
  }
  PresentSplit(folder, *split, static_cast<int>(active - ids.begin()),
               base::BindOnce(&TangentWorkspaceService::CloseSplit,
                              base::Unretained(TangentWorkspaceService::GetInstance()),
                              view_->viewport_id(), kept, std::move(dissolve)));
}

void TangentSavedTabsController::DropSplitPane(
    workspace::SavedTarget folder, base::Uuid pane, base::Uuid peer, bool swap,
    std::string destination,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  const SplitScope scope = ScopeOf(folder);
  const auto split = scope ? scope.bridge->GetSavedSplit(scope.space_id,
                                                        scope.saved_id)
                           : std::nullopt;
  if (!split || split->panes.size() != 2 || pane == peer ||
      !((split->panes[0].saved_id == pane && split->panes[1].saved_id == peer) ||
        (split->panes[1].saved_id == pane && split->panes[0].saved_id == peer))) {
    return;
  }
  const auto finish = [](base::WeakPtr<TangentBrowserView> view,
                         workspace::SavedTarget folder, base::Uuid pane,
                         TangentSavedTabBridge::SavedSplit original, bool swap,
                         std::string destination,
                         std::optional<TangentSavedTabBridge::InsertBefore> before,
                         workspace::TabSelectionOutcome outcome) {
    if (!view || outcome != workspace::TabSelectionOutcome::kSelected) {
      return;
    }
    const SplitScope scope = ScopeOf(folder);
    const auto current = scope ? scope.bridge->GetSavedSplit(scope.space_id,
                                                              scope.saved_id)
                               : std::nullopt;
    if (!current || current->panes.size() != 2 ||
        current->panes[0].saved_id != original.panes[0].saved_id ||
        current->panes[1].saved_id != original.panes[1].saved_id) {
      return;
    }
    if (swap) {
      scope.bridge->SetSavedSplitShape(
          scope.space_id, scope.saved_id, current->layout, 1. - current->ratio,
          {current->panes[1].tab_id, current->panes[0].tab_id});
    } else if (scope.bridge->DissolveSavedSplit(scope.space_id, scope.saved_id)) {
      folder.saved_id = workspace::SavedId(pane.AsLowercaseString());
      view->saved_tabs_->MoveToFolder(folder, destination, before);
    }
    view->SyncSavedTabsToAllWindows();
    view->SyncTabsToAllWindows();
  };
  auto done = base::BindOnce(finish, view_->weak_factory_.GetWeakPtr(), folder,
                             pane, *split, swap, std::move(destination), before);
  const auto tab = [&](int i) {
    return workspace::TabTarget{
        folder.profile_key,
        workspace::TabId(split->panes[i].tab_id.AsLowercaseString())};
  };
  auto* service = TangentWorkspaceService::GetInstance();
  const auto first = service->Resolve(tab(0));
  const auto second = service->Resolve(tab(1));
  if ((first && LiveSplitOf(first.host, first.contents)) ||
      (second && LiveSplitOf(second.host, second.contents))) {
    service->EditSplitPair(view_->viewport_id(), tab(0), tab(1), swap,
                           std::move(done));
  } else {
    // An unloaded pair can be rearranged without opening its URLs.
    std::move(done).Run(workspace::TabSelectionOutcome::kSelected);
  }
}

void TangentSavedTabsController::CreateSplitFromRow(
    workspace::SavedTarget row,
    workspace::TabTarget tab,
    workspace::SplitSide side) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const SplitScope scope = ScopeOf(row);
  const auto live = service->Resolve(tab);
  if (!scope || !live || live.is_favorite || !live.space_id ||
      live.space_id->value() != row.space_id.value() ||
      tab.profile_key != row.profile_key ||
      LiveSplitOf(live.host, live.contents)) {
    return;
  }
  const int joining_pane = side == workspace::SplitSide::kLeft ? 0 : 1;
  const std::optional<base::Uuid> folder_id =
      scope.bridge->CreateSavedSplitFromRow(
          scope.space_id, scope.saved_id, PaneRow(live.contents), joining_pane,
          SavedSplitLayout::kSideBySide, /*ratio=*/0.5);
  if (!folder_id) {
    LOG(ERROR) << "Saved split from row rejected by authoritative bridge";
    return;
  }
  scope.bridge->ChangeFolderDisclosure(
      scope.space_id, *folder_id, TangentSavedTabBridge::Disclosure::kReveal);
  view_->SyncTabsToAllWindows();
  view_->SyncSavedTabsToAllWindows();
  if (const std::optional<TangentSavedTabBridge::SavedSplit> split =
          scope.bridge->GetSavedSplit(scope.space_id, *folder_id)) {
    PresentSplit(workspace::SavedTarget{row.profile_key, row.space_id,
                                        workspace::SavedId(
                                            folder_id->AsLowercaseString())},
                 *split, joining_pane);
  }
}

void TangentSavedTabsController::RemoveSplit(workspace::SavedTarget folder) {
  const SplitScope scope = ScopeOf(folder);
  if (scope && scope.bridge->GetSavedSplit(scope.space_id, scope.saved_id) &&
      scope.bridge->RemoveSavedSplit(scope.space_id, scope.saved_id)) {
    view_->SyncTabsToAllWindows();
    view_->SyncSavedTabsToAllWindows();
  }
}

void TangentSavedTabsController::SetSplitLayout(
    workspace::SavedTarget folder,
    workspace::SplitLayout layout) {
  const SplitScope scope = ScopeOf(folder);
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      scope ? scope.bridge->GetSavedSplit(scope.space_id, scope.saved_id)
            : std::nullopt;
  if (!split) {
    return;
  }
  const workspace::TabTarget first{
      folder.profile_key,
      workspace::TabId(split->panes[0].tab_id.AsLowercaseString())};
  if (!LoadedSavedSplitPanes(first).empty()) {
    // Loaded: the live split's transaction, written back once it commits.
    view_->HandleSplitSetLayout(first, layout);
    return;
  }
  if (scope.bridge->SetSavedSplitShape(
          scope.space_id, scope.saved_id,
          layout == workspace::SplitLayout::kStacked
              ? SavedSplitLayout::kStacked
              : SavedSplitLayout::kSideBySide,
          split->ratio, split->TabIds())) {
    view_->SyncSavedTabsToAllWindows();
  }
}

void TangentSavedTabsController::ResetSplitNameAndIcon(
    workspace::SavedTarget folder) {
  const SplitScope scope = ScopeOf(folder);
  if (scope &&
      scope.bridge->ResetSavedSplitNameAndIcon(scope.space_id,
                                               scope.saved_id)) {
    view_->SyncSavedTabsToAllWindows();
  }
}

std::optional<TangentSavedTabBridge::SavedSplit>
TangentSavedTabsController::SavedSplitOf(
    const workspace::SavedTarget& folder) const {
  const SplitScope scope = ScopeOf(folder);
  return scope ? scope.bridge->GetSavedSplit(scope.space_id, scope.saved_id)
               : std::nullopt;
}

std::optional<workspace::SavedTarget>
TangentSavedTabsController::SavedSplitFolderOf(
    const workspace::TabTarget& pane) const {
  const auto live = TangentWorkspaceService::GetInstance()->Resolve(pane);
  if (!live || !live.space_id || live.is_favorite) {
    return std::nullopt;
  }
  TangentSavedTabBridge* bridge =
      TangentSavedTabBridge::GetForProfile(live.host->GetProfile());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(live.space_id->value());
  const base::Uuid tab_id = base::Uuid::ParseLowercase(pane.tab_id.value());
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      bridge && bridge->ready() && space_id.is_valid() && tab_id.is_valid()
          ? bridge->SavedSplitForTabId(space_id, tab_id)
          : std::nullopt;
  if (!split) {
    return std::nullopt;
  }
  return workspace::SavedTarget{
      pane.profile_key, *live.space_id,
      workspace::SavedId(split->folder_id.AsLowercaseString())};
}

std::vector<workspace::TabTarget>
TangentSavedTabsController::LoadedSavedSplitPanes(
    const workspace::TabTarget& pane) const {
  std::vector<workspace::TabTarget> panes;
  const std::optional<workspace::SavedTarget> folder = SavedSplitFolderOf(pane);
  const SplitScope scope = folder ? ScopeOf(*folder) : SplitScope();
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      scope ? scope.bridge->GetSavedSplit(scope.space_id, scope.saved_id)
            : std::nullopt;
  if (!split) {
    return panes;
  }
  for (const TangentSavedTabBridge::Row& row : split->panes) {
    const workspace::TabTarget target{
        pane.profile_key, workspace::TabId(row.tab_id.AsLowercaseString())};
    if (row.tab_id.is_valid() &&
        TangentWorkspaceService::GetInstance()->Resolve(target)) {
      panes.push_back(target);
    }
  }
  return panes;
}

void TangentSavedTabsController::PersistSplitShape(
    const workspace::TabTarget& pane) {
  const std::optional<workspace::SavedTarget> folder = SavedSplitFolderOf(pane);
  const SplitScope scope = folder ? ScopeOf(*folder) : SplitScope();
  const auto live = TangentWorkspaceService::GetInstance()->Resolve(pane);
  split_tabs::SplitTabData* split =
      scope && live ? LiveSplitOf(live.host, live.contents) : nullptr;
  if (!split) {
    return;
  }
  std::vector<base::Uuid> ids;
  for (auto* tab : split->ListTabs()) {
    const auto* id = TangentTabId::Get(tab->GetContents());
    if (!id) {
      return;
    }
    ids.push_back(*id);
  }
  const auto* shape = split->visual_data();
  if (!scope.bridge->SetSavedSplitShape(
          scope.space_id, scope.saved_id, BridgeLayout(shape->split_layout()),
          shape->split_ratio(), ids)) {
    VLOG(1) << "Tangent: saved split shape not written";
    return;
  }
  view_->SyncSavedTabsToAllWindows();
}

}  // namespace tangent
