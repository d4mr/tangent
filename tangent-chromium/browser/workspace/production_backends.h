// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_PRODUCTION_BACKENDS_H_
#define TANGENT_BROWSER_WORKSPACE_PRODUCTION_BACKENDS_H_

#include "base/memory/raw_ref.h"
#include "base/uuid.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

class TabStripModel;
namespace ui {
class ListSelectionModel;
}

namespace tangent {
class TangentBrowserView;

namespace production {
using workspace::DisplayedPresentation;
using workspace::DisplayedSplit;
using workspace::DisplayedTab;
using workspace::ExtensionTabMoveResolution;
using workspace::FavoriteHostSelectionReceipt;
using workspace::FavoriteLiveMoveReceipt;
using workspace::FavoriteLiveResolution;
using workspace::FavoriteRowResolution;
using workspace::HostHandle;
using workspace::HostPreparationResult;
using workspace::NativePresentationVerification;
using workspace::PreparedHost;
using workspace::PresentationReplaceResult;
using workspace::ProfileKey;
using workspace::SavedRowPlacement;
using workspace::SavedRowSpaceMoveReceipt;
using workspace::SavedSpaceLiveMoveReceipt;
using workspace::SavedSpaceLiveResolution;
using workspace::SavedTarget;
using workspace::SpaceId;
using workspace::SpaceRecord;
using workspace::SpaceSeed;
using workspace::SplitSide;
using workspace::Status;
using workspace::TabId;
using workspace::TabTarget;
using workspace::ViewportId;
using workspace::ViewportRecord;
using workspace::WorkspaceSnapshot;

// A split always names both pages. Resolve their current indices together at
// the commit boundary, after any move and activation callbacks.
class SplitParticipants {
 public:
  SplitParticipants(content::WebContents& first, content::WebContents& second)
      : first_(first), second_(second) {}
  split_tabs::SplitTabId Commit(TabStripModel& model,
                                split_tabs::SplitTabVisualData visual,
                                split_tabs::SplitTabCreatedSource source) const;

 private:
  raw_ref<content::WebContents> first_;
  raw_ref<content::WebContents> second_;
};

// WorkspaceProjectionSink: diffs committed presentation per viewport and runs
// the ordered projection fan-out: Present (derived extension diff) ->
// UpdateSpaceEmptyState -> SyncSpaces -> SyncTabs -> SyncSaved ->
// RebindExtensionActionsToDisplayedProfile.
class ProjectionSink final : public workspace::WorkspaceProjectionSink {
 public:
  ProjectionSink();
  ~ProjectionSink() override;

  // The one startup-space fact: the space a new window opens on, and the space
  // persisted for the next launch. The focused durable viewport's space; with
  // none focused (every window closed, or only an Incognito window), the last
  // such space. Sealed viewports and ephemeral spaces never reach it.
  std::optional<SpaceId>
  StartupSpaceId(const WorkspaceSnapshot &snapshot) const;

  // A profile's last-used space, where a window opens for a page no window
  // shows (docs/tab-model.md "Opens that name no window"): the durable space
  // of that profile the most recently focused viewport committed this run;
  // else the startup space when it is that profile's; else its first space.
  std::optional<SpaceId> LastUsedSpaceId(const WorkspaceSnapshot &snapshot,
                                         const ProfileKey &profile_key) const;

  // Catalog initialization's validated hint, before the first publication.
  void SeedStartupSpaceId(std::optional<SpaceId> space_id);

  workspace::CatalogPersistOutcome PersistCatalogMutation(
      const WorkspaceSnapshot& snapshot,
      const workspace::CatalogEdit& edit) override;

  void Publish(const WorkspaceSnapshot &snapshot) override;

 private:

  static const ViewportRecord *FindViewport(const WorkspaceSnapshot &snapshot,
                                            const ViewportId &viewport_id);

  friend class tangent::ProfileDeletionWindows;
  void ProjectCommittedChange(const ViewportRecord &viewport);

  WorkspaceSnapshot last_snapshot_;
  workspace::DurableCatalogSnapshot last_durable_snapshot_;
  std::map<ProfileKey, SpaceId> last_space_by_profile_;
};

struct HostTabMoveAttempt {
  workspace::HostTabMoveReceipt receipt;
  bool movement_verified = false;
};

extern bool g_fail_next_host_tab_move_after_insert_for_testing;
extern bool g_fail_next_rebind_tab_carry_for_testing;

Profile *LoadedProfileForKey(const std::string &profile_key);
TangentBrowserView *ResolveViewportView(const std::string &viewport_id);
bool IsPresentableContents(content::WebContents *contents);
content::WebContents *ResolveTabInHost(Browser *host, const TabId &tab_id);
Browser *ResolveHostOwnedBy(HostHandle handle, const ProfileKey &profile_key);
std::vector<TabId> HostTabIds(Browser *host);
std::vector<std::vector<TabId>> HostSplits(Browser *host);
void SyncSavedTabsToViewportViews();
FavoriteHostSelectionReceipt CaptureSelection(TabStripModel *model);
bool RestoreSelection(TabStripModel *model,
                      const ui::ListSelectionModel &receipt);
bool RestoreSelection(TabStripModel *model,
                      const FavoriteHostSelectionReceipt &receipt);
bool UndoTabModelBetweenHosts(Browser *original_source,
                              Browser *original_target,
                              const workspace::HostTabMoveReceipt &receipt);
std::optional<HostTabMoveAttempt> MoveTabModelBetweenHosts(
    Browser *source, Browser *target, const ProfileKey &profile_key,
    const TabId &tab_id, std::optional<size_t> requested_target_index,
    bool activate_target, bool require_target_selection_unchanged);
bool DiscardTabFromHost(Browser *host, const TabId &tab_id);
std::optional<FavoriteLiveMoveReceipt> MoveTabModelBetweenFavoriteHosts(
    Browser *source, Browser *target, const SpaceId &space_id,
    const ProfileKey &profile_key, const TabId &tab_id, bool favorite,
    bool activate_target, std::optional<HostHandle> prepared_space_host);
std::optional<SavedSpaceLiveMoveReceipt> MoveTabModelBetweenSpaceHosts(
    Browser *source, Browser *target, const SpaceId &source_space_id,
    const SpaceId &target_space_id, const ProfileKey &profile_key,
    const TabId &tab_id, std::optional<size_t> requested_target_index);
workspace::ContentEngineEffectResult RunContentEngineEffect(
    const std::string &viewport_id, const std::string &profile_key,
    const base::Uuid &tab_uuid, webkit::PageEngine engine);

std::unique_ptr<workspace::ProfileLoader> MakeProfileLoader();

std::unique_ptr<workspace::SpaceHostBackend> MakeSpaceHostBackend();

std::unique_ptr<workspace::FavoriteBackend> MakeFavoriteBackend();

std::unique_ptr<workspace::PresentationBackend> MakePresentationBackend();

std::unique_ptr<workspace::PeekBackend> MakePeekBackend();

}  // namespace production
}  // namespace tangent

#endif  // TANGENT_BROWSER_WORKSPACE_PRODUCTION_BACKENDS_H_
