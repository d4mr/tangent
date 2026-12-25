// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSIONS_CONTROLLER_H_

#include <memory>
#include <string>
#include <vector>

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
#include "tangent/browser/ui/views/tangent_extension_icon_pngs.h"

class Browser;
class Profile;

namespace content {
class WebContents;
}

namespace extensions {
class ExtensionViewHost;
}

namespace gfx {
class Rect;
}

namespace views {
class View;
class WebView;
}

namespace tangent {

class TangentBrowserView;
struct GpuiInstalledExtensionInfo;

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
  std::vector<GpuiInstalledExtensionInfo> InstalledExtensions();
  const TangentExtensionIconPngs& icon_pngs_for_testing() const {
    return icon_pngs_;
  }
  // The same Chromium permissions govern cards and toolbar menus.
  struct Permissions {
    bool can_modify;
    bool can_uninstall;
  };
  static Permissions PermissionsFor(Profile* profile,
                                    const extensions::Extension& extension);
  // Re-points observations at `profile` and re-pushes actions + catalog.
  void FollowProfile(Profile* profile);
  // Runs an extension action clicked in the GPUI chrome.
  void RunAction(const base::DictValue& event);
  bool FocusPopup();
  // GPUI placed the popup's page, or dismissed the popup.
  void PlacePopup(const base::DictValue& event);
  void DismissPopup(const base::DictValue& event);
  static bool CanTogglePin(Profile* profile, const std::string& id);
  // Pins or unpins the named action in the displayed profile's model.
  void TogglePin(const base::DictValue& event);
  // Native `tangent://extensions` management actions.
  void SetEnabled(const base::DictValue& event);
  void Reload(const base::DictValue& event);
  void Remove(const base::DictValue& event);
  void SetDeveloperMode(const base::DictValue& event);
  void LoadUnpacked();
  void UpdateAll();
  // Closes the popup and any open extension side panel; called on teardown.
  void ClosePopup();
  // Extension side panel (chrome.sidePanel) rendered beside the active page
  // card with an 8pt native space-frame gap, like Split Tabs.
  void CloseSidePanel();
  void RequestCloseSidePanel();
  void ResizeSidePanel(float width);
  bool has_side_panel() const { return side_panel_host_ && !side_panel_hidden_; }
  bool is_side_panel_closing() const { return side_panel_closing_; }
  bool ConsumeSidePanelClosePreWiden();
  int side_panel_width() const { return side_panel_width_; }
  void LayoutSidePanel(const gfx::Rect& clip_bounds,
                       int content_width,
                       float corner_radius);

 private:
  void RunPendingActionsSync();
  void SyncSidePanelVisibility();
  void OpenSidePanel(const extensions::Extension& extension,
                     const std::string& path,
                     Browser* action_browser,
                     content::WebContents* active_contents,
                     int tab_id);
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
  class SidePanelExtensionView;
  // Active extension side panel host + its `extensions::ExtensionView` adapter.
  // Its WebContents NSView is hosted in a native AppKit clip layer directly
  // below the GPUI overlay (`PlaceExtensionSidePanelLayerGpuiMac`) so it glides
  // at 120fps in lockstep with Core Animation without Blink reflows.
  std::unique_ptr<SidePanelExtensionView> side_panel_ext_view_;
  std::unique_ptr<extensions::ExtensionViewHost> side_panel_host_;
  std::string side_panel_extension_id_;
  std::string side_panel_title_;
  std::vector<uint8_t> side_panel_icon_png_;
  raw_ptr<Profile> side_panel_profile_ = nullptr;
  // Retain the contextual panel's document while its owner is backgrounded.
  bool side_panel_hidden_ = false;
  int side_panel_width_ = 360;
  bool side_panel_closing_ = false;
  bool side_panel_close_widened_ = false;
  TangentExtensionIconPngs icon_pngs_;
  bool retina_icon_resync_scheduled_ = false;
  bool actions_sync_pending_ = false;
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
