// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_

#include <memory>
#include <string>

#include "base/files/file_path.h"
#include "base/memory/raw_ref.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/values.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "components/prefs/pref_change_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_registry_observer.h"
#include "tangent/browser/surfaces/tangent_extension_popup.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// A viewport's extension action strip: projects the DISPLAYED space profile's
// toolbar actions to GPUI, follows that profile's ToolbarActionsModel, runs a
// clicked action against the displayed tab and owns the popup it opens. Also
// powers Tangent's native `tangent://extensions` page by syncing installed
// extensions and Developer Mode state and dispatching management actions.
class TangentExtensionsController
    : public ToolbarActionsModel::Observer,
      public extensions::ExtensionRegistryObserver,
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
  void SyncActions();
  // Push the DISPLAYED SPACE profile's full installed extension catalog and
  // Developer Mode flag to GPUI for `tangent://extensions`.
  void SyncInstalledExtensions();
  // Re-points observations at `profile` and re-pushes actions + catalog.
  void FollowProfile(Profile* profile);
  // Runs an extension action clicked in the GPUI chrome.
  void RunAction(const base::DictValue& event);
  // GPUI placed the popup's page, or dismissed the popup.
  void PlacePopup(const base::DictValue& event);
  void DismissPopup(const base::DictValue& event);
  // Pins or unpins the named action in the displayed profile's model.
  void TogglePin(const base::DictValue& event);
  // Native `tangent://extensions` management actions.
  void SetEnabled(const base::DictValue& event);
  void Reload(const base::DictValue& event);
  void Remove(const base::DictValue& event);
  void SetDeveloperMode(const base::DictValue& event);
  void LoadUnpacked();
  void UpdateAll();
  // Closes the popup now; the view's destructor calls it first.
  void ClosePopup();

 private:
  void OnUnpackedDirPicked(base::FilePath path);

  // surfaces::ExtensionPopupPanel::Owner:
  void ExtensionPopupSized(const gfx::Size& size) override;
  void ExtensionPopupClosed(bool page_had_focus) override;

  // ToolbarActionsModel::Observer:
  void OnToolbarActionAdded(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionRemoved(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionUpdated(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarModelInitialized() override;
  void OnToolbarPinnedActionsChanged() override;
  void OnToolbarActionsModelShutdown() override;

  // extensions::ExtensionRegistryObserver:
  void OnExtensionLoaded(content::BrowserContext* browser_context,
                         const extensions::Extension* extension) override;
  void OnExtensionUnloaded(content::BrowserContext* browser_context,
                           const extensions::Extension* extension,
                           extensions::UnloadedExtensionReason reason) override;
  void OnExtensionInstalled(content::BrowserContext* browser_context,
                            const extensions::Extension* extension,
                            bool is_update) override;
  void OnExtensionUninstalled(content::BrowserContext* browser_context,
                              const extensions::Extension* extension,
                              extensions::UninstallReason reason) override;
  void OnShutdown(extensions::ExtensionRegistry* registry) override;

  const raw_ref<TangentBrowserView> view_;
  // The open extension action popup.
  std::unique_ptr<surfaces::ExtensionPopupPanel> popup_;
  base::ScopedObservation<ToolbarActionsModel, ToolbarActionsModel::Observer>
      toolbar_observation_{this};
  base::ScopedObservation<extensions::ExtensionRegistry,
                          extensions::ExtensionRegistryObserver>
      registry_observation_{this};
  PrefChangeRegistrar pref_registrar_;
  base::WeakPtrFactory<TangentExtensionsController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_
