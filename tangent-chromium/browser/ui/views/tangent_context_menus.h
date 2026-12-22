// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTEXT_MENUS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTEXT_MENUS_H_

#include <array>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/functional/callback_helpers.h"
#include "base/memory/raw_ref.h"
#include "base/memory/weak_ptr.h"
#include "tangent/browser/ui/views/tangent_downloads_controller.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/menus/simple_menu_model.h"

class Browser;
class GURL;
class Profile;

namespace content {
class WebContents;
}

namespace views {
class MenuRunner;
}

namespace tangent {

class TangentBrowserView;

// The native context menus GPUI asks a viewport for: a space's, a saved
// folder's, a saved tab's, an extension action's, a tab's, and the docked
// DevTools divider's. Each Show* captures its target before the menu's
// nested run loop and runs the menu at the cursor; ExecuteCommand
// re-resolves the target and acts on the owning view. Owned by that
// TangentBrowserView, which it reads as a friend.
class TangentContextMenus : public ui::SimpleMenuModel::Delegate {
 public:
  explicit TangentContextMenus(TangentBrowserView& view);
  TangentContextMenus(const TangentContextMenus&) = delete;
  TangentContextMenus& operator=(const TangentContextMenus&) = delete;
  ~TangentContextMenus() override;

  // Exercise the real handoff without placing an NSMenu at the user's cursor.
  void SetMenuTrackingForTesting(base::OnceClosure tracking);
  ui::SimpleMenuModel* menu_for_testing() { return space_menu_model_.get(); }

  void ShowDownloadMenu(TangentDownloadsController::FileMenu menu);
  void ShowSpaceContextMenu(const std::string& space_id);
  void ShowSavedFolderContextMenu(workspace::SavedTarget target);
  void ShowSavedTabContextMenu(workspace::SavedTarget target);
  void ShowExtensionContextMenu(const std::string& extension_id);
  void ShowTabContextMenu(workspace::TabTarget target);
  using TabMenuTarget = workspace::SidebarTabTarget;
  // Ordered sidebar targets from either a drop or the selection menu.
  void OpenSidebarSplit(const std::string& space_id,
                        const std::vector<TabMenuTarget>& targets);
  void ShowMultiTabContextMenu(std::string space_id,
                               std::vector<TabMenuTarget> targets,
                               std::vector<workspace::TabTarget> below);
  // The docked DevTools divider's menu: dock side, and Close DevTools.
  void ShowDevToolsDockMenu(int pane, std::string side);

  // Runs one tab or saved-row command as if its menu had chosen it (the
  // view's ...ForTesting entry points).
  void ExecuteTabCommand(workspace::TabTarget target, int command_id);
  void ExecuteSavedCommand(workspace::SavedTarget target, int command_id);

  // The Archive menu items: what the archive can't take is closed as before.
  void ArchiveOrClose(const std::vector<workspace::TabTarget>& targets);
  static std::u16string ArchiveBelowLabel(
      const std::vector<workspace::TabTarget>& below);

  base::WeakPtr<TangentContextMenus> GetWeakPtr() {
    return weak_factory_.GetWeakPtr();
  }

  // ui::SimpleMenuModel::Delegate:
  bool IsCommandIdChecked(int command_id) const override;
  bool IsCommandIdEnabled(int command_id) const override;
  void ExecuteCommand(int command_id, int event_flags) override;

  // The native menu and its tests use the same model. Submenus and the
  // captured target belong to this delegate until the next menu is built.
  std::unique_ptr<ui::SimpleMenuModel> BuildExtensionMenu(
      const std::string& extension_id);
  std::unique_ptr<ui::SimpleMenuModel> BuildSavedTabMenu(
      const workspace::SavedTarget& target);

  std::unique_ptr<ui::SimpleMenuModel> BuildMultiTabMenu(
      std::string space_id,
      std::vector<TabMenuTarget> targets,
      std::vector<workspace::TabTarget> below);

  void OpenSavedPageSplit(workspace::SavedTarget target,
                          std::optional<workspace::TabTarget> live,
                          const GURL& partner);

 private:
  void EditSavedPage(int command_id);
  void FinishTracking();

  // Runs `model` as a context menu at the cursor; ExecuteCommand answers it.
  void RunContextMenu(std::unique_ptr<ui::SimpleMenuModel> model,
                      bool multi_tab = false);
  // A split tab's menu: the split's own items, then a submenu per pane. Whether
  // `contents` was in a split.
  bool ShowSplitContextMenu(const workspace::TabTarget& command,
                            Browser* host,
                            content::WebContents* contents);
  // One split pane submenu command.
  void ExecuteSplitPaneCommand(int pane, int item);
  // A saved split folder's menu: the live split's while it is loaded, else
  // the unloaded saved split's own (Open, Separate, layout, Unsave, name and
  // icon, Copy Both Links, Remove).
  void ShowSavedSplitContextMenu(const workspace::SavedTarget& folder);
  // The saved-only items: Rename Split…, Change Icon…, and Reset Name and
  // Icon while it has either.
  void AddSavedSplitItems(ui::SimpleMenuModel& menu,
                          const workspace::SavedTarget& folder);
  // The two URLs the menu's split shows, one per line.
  std::u16string SplitLinks() const;

  struct MultiTabMenu;
  struct MultiTabItem;
  std::optional<MultiTabItem> ResolveMultiTabItem(
      const std::string& space,
      const TabMenuTarget& target) const;
  std::vector<MultiTabItem> ResolveMultiTabItems(
      const std::string& space,
      const std::vector<TabMenuTarget>& targets) const;
  bool CanOpenSelectedSplit(const std::vector<MultiTabItem>& items) const;
  void ExecuteMultiTabCommand(int command_id);

  const raw_ref<TangentBrowserView> view_;

  // Menu state (must outlive the async menu run).
  std::unique_ptr<MultiTabMenu> multi_tab_menu_;
  std::unique_ptr<ui::SimpleMenuModel> space_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> space_profile_menu_model_;
  std::unique_ptr<views::MenuRunner> space_menu_runner_;
  base::OnceCallback<void(TangentDownloadsController::FileAction)>
      download_action_;
  base::OnceClosure tracking_for_testing_;
  base::ScopedClosureRunner resume_pointer_;
  bool menu_command_executed_ = false;
  std::string menu_target_space_id_;
  workspace::ProfileKey menu_target_space_profile_key_;
  std::optional<workspace::SavedTarget> menu_target_saved_;
  std::string menu_target_extension_id_;
  base::WeakPtr<Profile> menu_target_extension_profile_;
  // Captured before the native menu's nested run loop. Commands re-resolve the
  // live pointer and reject it unless this complete runtime identity still
  // matches; storing the halves separately would permit an impossible pair.
  std::optional<workspace::TabTarget> menu_target_tab_;
  // The split menu's panes, in order, captured as the tab target is; each
  // command re-resolves its own.
  std::array<std::optional<workspace::TabTarget>, 4> menu_target_split_panes_;
  std::array<std::unique_ptr<ui::SimpleMenuModel>, 4> split_pane_menu_models_;
  // The split menu's saved split folder (unset for a split in Today) and
  // whether its layout was stacked when the menu opened.
  std::optional<workspace::SavedTarget> menu_target_split_folder_;
  bool menu_split_stacked_ = false;
  // The docked DevTools divider menu's pane and the side GPUI reported as
  // current (for the check mark).
  int menu_target_devtools_pane_ = 0;
  std::string menu_devtools_side_;
  // Maps a profile-submenu command id -> profile_key (directory basename).
  std::map<int, std::string> menu_profile_targets_;
  // Auxiliary submenus and targets for single-item / folder / space menus.
  std::unique_ptr<ui::SimpleMenuModel> aux_move_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> aux_edit_pinned_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> aux_share_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> space_export_menu_model_;
  std::map<int, workspace::SpaceRecord> menu_move_space_targets_;
  std::map<int, workspace::SpaceRecord> menu_export_space_targets_;
  std::set<int> menu_disabled_commands_;
  // Tracks what kind of target `aux_move_menu_model_` moves when chosen.
  enum class MoveMenuKind { kNone, kLiveTab, kSavedTab, kFavorite, kSavedFolder };
  MoveMenuKind menu_move_kind_ = MoveMenuKind::kNone;
  // Saved-tab target resolved for the active live favorite when opened via
  // ShowTabContextMenu.
  std::optional<workspace::SavedTarget> menu_target_live_saved_;
  // Live tab bound to `menu_target_saved_` (if currently loaded).
  std::optional<workspace::TabTarget> menu_target_saved_live_;
  bool menu_saved_is_favorite_ = false;
  // Today tabs below the right-clicked Today tab (for "Archive Tabs Below").
  std::vector<workspace::TabTarget> menu_tabs_below_;

  base::WeakPtrFactory<TangentContextMenus> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTEXT_MENUS_H_
