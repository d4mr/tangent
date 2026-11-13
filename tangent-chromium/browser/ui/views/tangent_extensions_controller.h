// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_

#include <memory>
#include <string>

#include "base/memory/raw_ref.h"
#include "base/scoped_observation.h"
#include "base/values.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "tangent/browser/surfaces/tangent_extension_popup.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// A viewport's extension action strip: projects the DISPLAYED space
// profile's toolbar actions to GPUI, follows that profile's
// ToolbarActionsModel, runs a clicked action against the displayed tab and
// owns the popup it opens. Owned by the
// TangentBrowserView it serves, which it reads as a friend.
class TangentExtensionsController
    : public ToolbarActionsModel::Observer,
      public surfaces::ExtensionPopupPanel::Owner {
 public:
  explicit TangentExtensionsController(TangentBrowserView& view);
  TangentExtensionsController(const TangentExtensionsController&) = delete;
  TangentExtensionsController& operator=(const TangentExtensionsController&) =
      delete;
  ~TangentExtensionsController() override;

  // Push the DISPLAYED SPACE profile's extension toolbar actions
  // (id/title/icon/badge/pinned) to GPUI, keyed to the effective active
  // tab (the transplanted foreign tab when a cross-profile space is shown).
  // Called at InitGpuiBridge, on active-tab change, on ToolbarActionsModel
  // observer changes, and on space switch (via FollowProfile). Extension-model
  // Stage 0: the action layer follows what the user SEES, not the window's
  // home profile.
  void SyncActions();
  // Re-points the ToolbarActionsModel observation at `profile`'s model (no-op
  // when already observing it) and re-pushes the action strip. Called from
  // TangentBrowserView::RebindExtensionActionsToDisplayedProfile.
  void FollowProfile(Profile* profile);
  // Runs an extension action clicked in the GPUI chrome:
  // ExtensionActionRunner::RunAction on the displayed tab, then (if it returns
  // kShowPopup or the action HasPopup) opens its popup as Tangent's panel.
  void RunAction(const base::DictValue& event);
  // GPUI placed the popup's page, or dismissed the popup.
  void PlacePopup(const base::DictValue& event);
  void DismissPopup(const base::DictValue& event);
  // Pins or unpins the named action in the displayed profile's model.
  void TogglePin(const base::DictValue& event);
  // Closes the popup now; the view's destructor calls it first.
  void ClosePopup();

 private:
  // surfaces::ExtensionPopupPanel::Owner:
  void ExtensionPopupSized(const gfx::Size& size) override;
  void ExtensionPopupClosed(bool page_had_focus) override;

  // ToolbarActionsModel::Observer: extension toolbar actions changed (added,
  // removed, badge/icon updated, or the pinned set changed) — re-push the GPUI
  // action strip. OnToolbarActionsModelShutdown drops the observed pointer.
  void OnToolbarActionAdded(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionRemoved(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionUpdated(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarModelInitialized() override;
  void OnToolbarPinnedActionsChanged() override;
  void OnToolbarActionsModelShutdown() override;

  const raw_ref<TangentBrowserView> view_;
  // The open extension action popup.
  std::unique_ptr<surfaces::ExtensionPopupPanel> popup_;
  // The per-profile extension toolbar model this window observes for action
  // add/remove/badge/pin changes; OnToolbarActionsModelShutdown covers the
  // reverse (model-first) order.
  base::ScopedObservation<ToolbarActionsModel, ToolbarActionsModel::Observer>
      toolbar_observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_
