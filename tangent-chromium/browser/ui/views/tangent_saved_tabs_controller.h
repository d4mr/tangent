// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_

#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ref.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/workspace/workspace_coordinator.h"
#include "tangent/browser/workspace/workspace_state.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// A viewport's saved-row commands: saving a tab, activating, unloading and
// favoriting rows, and the folder create / rename / move edits. Each command
// resolves its complete target through the workspace service, writes through
// the profile's TangentSavedTabBridge (or the coordinator's favorite ops),
// and leaves projection to the existing fan-out. Owned by the
// TangentBrowserView it serves, which it reads as a friend; holds no state of
// its own.
class TangentSavedTabsController {
 public:
  explicit TangentSavedTabsController(TangentBrowserView& view);
  TangentSavedTabsController(const TangentSavedTabsController&) = delete;
  TangentSavedTabsController& operator=(const TangentSavedTabsController&) =
      delete;
  ~TangentSavedTabsController();

  // Saves the target tab as a row of its own space's folder (or inside
  // `folder_id` when given). `before` (optional) names the sibling row the new
  // row lands in front of; nullopt appends.
  void SaveTab(workspace::TabTarget target,
               std::optional<TangentSavedTabBridge::InsertBefore> before,
               std::optional<base::Uuid> folder_id = std::nullopt);
  // Saved-tab load/unload lifecycle. A saved tab is "loaded" when a live
  // WebContents with its durable Tangent TabId exists in the committed space
  // host. Activating focuses-or-loads; unloading closes the WebContents but
  // keeps the saved row (now "unloaded"). Activate focuses the row's live
  // materialization if present, else opens the saved row's own URL (the row is
  // the sole URL authority; the wire event carries only the durable id) and
  // claims the new contents as the materialization so it leaves Today. FAVORITE
  // rows branch into MaterializeOrActivateFavorite.
  void Activate(workspace::SavedTarget target);
  void Unload(workspace::SavedTarget target);
  void Remove(workspace::SavedTarget target);
  void SetFavorite(
      workspace::SavedTarget target, bool favorite,
      std::optional<workspace::SavedId> before = std::nullopt);
  // Saved-tab folders. CreateFolder mints a "New Folder" at the end of the
  // space's folder and immediately opens the GPUI inline rename for it (when
  // the space is this window's active space). Rename commits the inline
  // rename. MoveToFolder moves a row into `folder_id` ("" = the space folder
  // root) in front of the optional `before` sibling -- folder drops and
  // folder-aware sibling reorders both land here.
  void CreateFolder(workspace::ProfileKey profile_key,
                    const std::string& space_id);
  void GroupTabsInNewFolder(
      const workspace::ProfileKey& profile_key,
      const std::string& space_id,
      const std::vector<TangentSavedTabBridge::FolderTab>& items);
  void BeginNewFolderRename(TangentSavedTabBridge& bridge,
                            const workspace::ProfileKey& profile_key,
                            const std::string& space_id,
                            const base::Uuid& folder_id);
  void Rename(workspace::SavedTarget target,
              const std::string& name,
              bool expect_folder);
  void MoveToFolder(workspace::SavedTarget target,
                    const std::string& folder_id,
                    std::optional<TangentSavedTabBridge::InsertBefore> before);
  // Favorite activation resolves/materializes only in the profile's
  // FAVORITES host, then presents via the workspace SelectTab op.
  void MaterializeOrActivateFavorite(const TangentSavedTabBridge::Row& row,
                                     Profile* profile);
  // IDC_CLOSE_TAB (Cmd+W / menu Close Tab) interception: persistent tabs
  // UNLOAD instead of closing. A saved or favorite materialization unbinds
  // back to its durable row (Unload); the row persists in its BookmarkModel
  // folder. Plain tabs return false so Chrome's default close runs.
  bool MaybeUnloadOnClose();

  // Saved splits: a folder holding exactly its pane rows, written through the
  // bridge, presented through the coordinator's PresentSavedSplit (all rows
  // load, the split forms with the stored shape, or newly opened tabs are
  // rolled back).
  //
  // Saves the live split `pane` is a pane of as one saved split in front
  // of `before` (a space-root row) or appended. False when `pane` is in no
  // split, so the caller saves it as a single tab instead.
  bool SaveSplit(workspace::TabTarget pane,
                 std::optional<TangentSavedTabBridge::InsertBefore> before);
  // Unsave: all rows leave Saved as a live split in Today (loaded first
  // when unloaded) and the folder goes.
  void UnsaveSplit(workspace::SavedTarget folder);
  // Separate: all rows stay, as sibling saved rows in the folder's place,
  // the folder goes, and a loaded split dissolves with it, keeping `shown`
  // (a pane; pane 0 when absent) shown.
  void SeparateSplit(workspace::SavedTarget folder,
                     std::optional<workspace::TabTarget> shown = std::nullopt);
  void DropSplitPane(workspace::SavedTarget folder,
                     base::Uuid pane, base::Uuid peer, bool swap,
                     std::string destination,
                     std::optional<TangentSavedTabBridge::InsertBefore> before);
  // A Today tab dropped on the space-root row `row`: the two become a
  // saved split in the row's place, `tab` on `side`, and it is shown.
  void CreateSplitFromRow(workspace::SavedTarget row,
                          workspace::TabTarget tab,
                          workspace::SplitSide side);
  // The end control of an unloaded saved split: the folder and all rows go.
  void RemoveSplit(workspace::SavedTarget folder);
  // The layout of an unloaded saved split (its menu); a loaded one changes
  // through the live split, and its shape is written back from there.
  void SetSplitLayout(workspace::SavedTarget folder,
                      workspace::SplitLayout layout);
  void ResetSplitNameAndIcon(workspace::SavedTarget folder);
  // The well-formed saved split `folder` names, read from the bridge.
  std::optional<TangentSavedTabBridge::SavedSplit> SavedSplitOf(
      const workspace::SavedTarget& folder) const;
  // The saved split folder the live tab `pane` is a row of, if any.
  std::optional<workspace::SavedTarget> SavedSplitFolderOf(
      const workspace::TabTarget& pane) const;
  // All live panes of the saved split containing `pane` (closing one
  // unloads all panes), or empty when `pane` is not a saved split's row.
  std::vector<workspace::TabTarget> LoadedSavedSplitPanes(
      const workspace::TabTarget& pane) const;
  // The persistence copy: after a committed ratio, layout or swap of the
  // live split `pane` is a pane of, its saved split (if it is one) takes
  // the host model's layout, ratio and pane order.
  void PersistSplitShape(const workspace::TabTarget& pane);

 private:
  // Shows saved split `split` (folder `folder`) with pane `active_pane`
  // active; `on_shown` runs when the presentation committed.
  void PresentSplit(const workspace::SavedTarget& folder,
                    const TangentSavedTabBridge::SavedSplit& split,
                    int active_pane,
                    base::OnceClosure on_shown = {});

  const raw_ref<TangentBrowserView> view_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_
