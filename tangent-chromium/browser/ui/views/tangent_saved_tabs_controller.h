// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_

#include <optional>
#include <string>

#include "base/memory/raw_ref.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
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

  // Saves the target tab as a row of its own space's folder. `before`
  // (optional) names the space-folder row the new row lands in front of;
  // nullopt appends.
  void SaveTab(workspace::TabTarget target,
               std::optional<TangentSavedTabBridge::InsertBefore> before);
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
  void SetFavorite(workspace::SavedTarget target, bool favorite);
  // Saved-tab folders. CreateFolder mints a "New Folder" at the end of the
  // space's folder and immediately opens the GPUI inline rename for it (when
  // the space is this window's active space). Rename commits the inline
  // rename. MoveToFolder moves a row into `folder_id` ("" = the space folder
  // root) in front of the optional `before` sibling -- folder drops and
  // folder-aware sibling reorders both land here.
  void CreateFolder(workspace::ProfileKey profile_key,
                    const std::string& space_id);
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

 private:
  const raw_ref<TangentBrowserView> view_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_TABS_CONTROLLER_H_
