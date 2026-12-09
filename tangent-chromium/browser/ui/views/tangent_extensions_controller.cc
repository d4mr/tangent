// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_extensions_controller.h"

#include <algorithm>

#include "base/functional/bind.h"
#include "base/strings/string_util.h"
#include "chrome/browser/extensions/updater/extension_updater.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_system.h"
#include "extensions/browser/management_policy.h"
#include "extensions/browser/ui_util.h"
#include "extensions/browser/unpacked_installer.h"
#include "extensions/common/manifest.h"
#include "extensions/common/manifest_handlers/description_info.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;

TangentExtensionsController::TangentExtensionsController(
    TangentBrowserView& view)
    : view_(view) {}

TangentExtensionsController::~TangentExtensionsController() = default;

void TangentExtensionsController::FollowProfile(Profile* profile) {
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model || !toolbar_observation_.IsObservingSource(model)) {
    toolbar_observation_.Reset();
    if (model) {
      toolbar_observation_.Observe(model);
    }
  }
  extensions::ExtensionRegistry* registry =
      profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
  if (!registry || !registry_observation_.IsObservingSource(registry)) {
    registry_observation_.Reset();
    if (registry) {
      registry_observation_.Observe(registry);
    }
  }
  PrefService* prefs = profile ? profile->GetPrefs() : nullptr;
  if (pref_registrar_.prefs() != prefs) {
    pref_registrar_.RemoveAll();
    if (prefs) {
      pref_registrar_.Init(prefs);
      pref_registrar_.Add(
          prefs::kExtensionsUIDeveloperMode,
          base::BindRepeating(
              &TangentExtensionsController::SyncInstalledExtensions,
              base::Unretained(this)));
    }
  }
  SyncActions();
  SyncInstalledExtensions();
}

void TangentExtensionsController::ClosePopup() {
  popup_.reset();
}

void TangentExtensionsController::SyncActions() {
  if (!view_->gpui_handle_) {
    return;
  }
  // Stage 0: the action strip shows the DISPLAYED SPACE profile's extensions —
  // on a transplanted cross-profile space that is the foreign profile (its
  // uBlock icon/badge/popup), NOT the window's home profile. DisplayedProfile
  // is null while the foreign profile is unloaded, and the window's own profile
  // for same-profile spaces.
  Profile* profile = view_->DisplayedProfile();
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model) {
    SetExtensionActionsGpuiMac(view_->gpui_handle_, {});
    return;
  }
  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  if (!action_manager || !registry) {
    SetExtensionActionsGpuiMac(view_->gpui_handle_, {});
    return;
  }
  // Per-tab action state (title/badge/popup/icon) keys off the one
  // extension-visible identity gateway. Tangent tabs use their logical tab
  // id; non-Tangent tabs retain Chromium's SessionID fallback.
  int tab_id = extensions::ExtensionAction::kDefaultTabId;
  if (content::WebContents* active = view_->EffectiveActiveWebContents()) {
    if (Profile::FromBrowserContext(active->GetBrowserContext()) == profile) {
      tab_id = extensions::ExtensionTabUtil::GetTabId(active);
    }
  }

  std::vector<GpuiExtensionActionInfo> actions;
  // Preserve Chromium's explicit pinned order, then append every unpinned
  // action in the model's stable id order for the complete extensions menu.
  std::vector<ToolbarActionsModel::ActionId> ordered_ids(
      model->pinned_action_ids().begin(), model->pinned_action_ids().end());
  for (const ToolbarActionsModel::ActionId& action_id : model->action_ids()) {
    if (!model->IsActionPinned(action_id)) {
      ordered_ids.push_back(action_id);
    }
  }
  for (const ToolbarActionsModel::ActionId& action_id : ordered_ids) {
    const extensions::Extension* extension =
        registry->enabled_extensions().GetByID(action_id);
    if (!extension) {
      continue;
    }
    extensions::ExtensionAction* action =
        action_manager->GetExtensionAction(*extension);
    if (!action) {
      continue;
    }
    GpuiExtensionActionInfo info;
    info.id = action_id;
    info.title = action->GetTitle(tab_id);
    if (info.title.empty()) {
      info.title = base::UTF16ToUTF8(model->GetExtensionName(action_id));
    }
    info.badge = action->GetDisplayBadgeText(tab_id);
    info.pinned = model->IsActionPinned(action_id);
    // Icon precedence mirrors ExtensionActionIconFactory::GetIcon: an
    // explicitly set per-tab icon, then a declarative icon, then the manifest
    // default (which falls back to the puzzle placeholder). GetDefaultIconImage
    // is safe to call — GetExtensionAction sets the default IconImage whenever
    // the action has a default_icon (extension_action_manager.cc:112-117), and
    // it returns the placeholder otherwise. During async IconImage decode the
    // first push may carry the fallback; the OnToolbarActionUpdated re-push
    // then delivers the real bitmap. Encoded as 1x PNG like the favicon path.
    gfx::Image icon = action->GetExplicitlySetIcon(tab_id);
    if (icon.IsEmpty()) {
      icon = action->GetDeclarativeIcon(tab_id);
    }
    if (icon.IsEmpty()) {
      icon = action->GetDefaultIconImage();
    }
    if (!icon.IsEmpty()) {
      scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
      if (png && png->size() > 0) {
        info.icon_png = std::vector<uint8_t>(png->begin(), png->end());
      }
    }
    actions.push_back(std::move(info));
  }

  SetExtensionActionsGpuiMac(view_->gpui_handle_, actions);
  SyncInstalledExtensions();
}

void TangentExtensionsController::SyncInstalledExtensions() {
  if (!view_->gpui_handle_) {
    return;
  }
  Profile* profile = view_->DisplayedProfile();
  extensions::ExtensionRegistry* registry =
      profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
  if (!profile || !registry) {
    SetInstalledExtensionsGpuiMac(view_->gpui_handle_, {}, false);
    return;
  }
  ToolbarActionsModel* model = ToolbarActionsModel::Get(profile);
  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionSystem* system =
      extensions::ExtensionSystem::Get(profile);
  extensions::ManagementPolicy* policy =
      system ? system->management_policy() : nullptr;
  PrefService* prefs = profile->GetPrefs();
  const bool dev_mode =
      prefs && prefs->GetBoolean(prefs::kExtensionsUIDeveloperMode);

  std::vector<GpuiInstalledExtensionInfo> rows;
  auto collect = [&](const extensions::ExtensionSet& set, bool enabled) {
    for (const scoped_refptr<const extensions::Extension>& ext : set) {
      if (!ext || !extensions::ui_util::ShouldDisplayInExtensionSettings(*ext)) {
        continue;
      }
      GpuiInstalledExtensionInfo info;
      info.id = ext->id();
      info.name = ext->name();
      info.version = ext->VersionString();
      info.description = extensions::DescriptionInfo::GetDescription(*ext);
      info.enabled = enabled;
      info.has_action = model && model->HasAction(ext->id());
      info.pinned = info.has_action && model->IsActionPinned(ext->id());
      info.is_unpacked =
          extensions::Manifest::IsUnpackedLocation(ext->location());
      info.can_disable =
          !policy || policy->UserMayModifySettings(ext.get(), nullptr);
      info.can_uninstall =
          !policy || policy->UserMayModifySettings(ext.get(), nullptr);

      if (action_manager) {
        if (extensions::ExtensionAction* action =
                action_manager->GetExtensionAction(*ext)) {
          gfx::Image icon = action->GetDefaultIconImage();
          if (!icon.IsEmpty()) {
            scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
            if (png && png->size() > 0) {
              info.icon_png =
                  std::vector<uint8_t>(png->begin(), png->end());
            }
          }
        }
      }
      rows.push_back(std::move(info));
    }
  };
  collect(registry->enabled_extensions(), /*enabled=*/true);
  collect(registry->disabled_extensions(), /*enabled=*/false);
  std::sort(rows.begin(), rows.end(), [](const auto& a, const auto& b) {
    if (a.enabled != b.enabled) {
      return a.enabled;
    }
    return base::CompareCaseInsensitiveASCII(a.name, b.name) < 0;
  });

  SetInstalledExtensionsGpuiMac(view_->gpui_handle_, rows, dev_mode);
}

void TangentExtensionsController::OnExtensionLoaded(
    content::BrowserContext*,
    const extensions::Extension*) {
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnExtensionUnloaded(
    content::BrowserContext*,
    const extensions::Extension*,
    extensions::UnloadedExtensionReason) {
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnExtensionInstalled(
    content::BrowserContext*,
    const extensions::Extension*,
    bool) {
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnExtensionUninstalled(
    content::BrowserContext*,
    const extensions::Extension*,
    extensions::UninstallReason) {
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnShutdown(
    extensions::ExtensionRegistry*) {
  registry_observation_.Reset();
}

// ToolbarActionsModel::Observer — every change re-pushes the whole action strip
// (the set is tiny; a full re-push is simpler than diffing).
void TangentExtensionsController::OnToolbarActionAdded(
    const ToolbarActionsModel::ActionId& id) {
  SyncActions();
}

void TangentExtensionsController::OnToolbarActionRemoved(
    const ToolbarActionsModel::ActionId& id) {
  SyncActions();
}

void TangentExtensionsController::OnToolbarActionUpdated(
    const ToolbarActionsModel::ActionId& id) {
  SyncActions();
}

void TangentExtensionsController::OnToolbarModelInitialized() {
  SyncActions();
}

void TangentExtensionsController::OnToolbarPinnedActionsChanged() {
  SyncActions();
}

void TangentExtensionsController::OnToolbarActionsModelShutdown() {
  toolbar_observation_.Reset();
}

void TangentExtensionsController::RunAction(const base::DictValue& event) {
  // {"type":"extension_action_clicked","id":"<action id>"}. GPUI closes an
  // open popup before a click reaches here (it is transient UI); one still
  // open goes now, as the click's own popup, or none, takes its place.
  const std::string* id = event.FindString("id");
  if (!id) {
    return;
  }
  const std::string& action_id = *id;
  if (popup_) {
    popup_.reset();
    WindowSetExtensionPopupGpuiMac(view_->gpui_handle_, gfx::Size());
  }
  auto finish_without_popup = [this]() {
    WindowSetExtensionPopupGpuiMac(view_->gpui_handle_, gfx::Size());
  };
  // Stage 0: the click resolves against the DISPLAYED space's profile and the
  // EFFECTIVE (transplanted) tab — the action strip lists that profile's
  // extensions, so the click must run there too: RunAction fires in the
  // extension's own profile and the activeTab grant lands on the tab the user
  // is LOOKING at. Same-profile spaces resolve to this window's own
  // profile/active tab (unchanged).
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(action_id) : nullptr;
  if (!extension) {
    finish_without_popup();
    return;
  }
  // `action_browser` hosts the popup's ExtensionViewHost (its profile must
  // be the extension's profile: for a transplanted space that is the hidden
  // home Browser, never this window — a popup document rendered in the
  // wrong profile would see the wrong cookies/storage).
  const DisplayContext display = CommittedDisplayContext(
      BrowserForInterface(view_->browser()), view_->viewport_id_,
      view_->ActiveSpaceIdString());
  Browser* action_browser = display.owner_browser;
  content::WebContents* web_contents = display.contents;
  if (display.profile != profile || !action_browser || !web_contents) {
    // An empty or uncommitted space has no tab to grant. Never fall back to
    // the viewport shell or a stale transplant.
    VLOG(1) << "Tangent: extension action click ignored — displayed space "
               "has no committed active tab";
    finish_without_popup();
    return;
  }
  extensions::ExtensionActionRunner* runner =
      extensions::ExtensionActionRunner::GetForWebContents(web_contents);
  if (!runner) {
    finish_without_popup();
    return;
  }
  // RunAction fires action.onClicked / runs blocked actions AND returns whether
  // a popup should open (extension_action_runner.h:74).
  extensions::ExtensionAction::ShowAction show_action =
      runner->RunAction(extension, /*grant_tab_permissions=*/true);

  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionAction* action =
      action_manager ? action_manager->GetExtensionAction(*extension) : nullptr;
  int tab_id = extensions::ExtensionTabUtil::GetTabId(web_contents);
  const bool wants_popup =
      show_action == extensions::ExtensionAction::ShowAction::kShowPopup ||
      (action && action->HasPopup(tab_id));
  if (!wants_popup || !action) {
    // No-popup action: RunAction already delivered every side effect.
    finish_without_popup();
    return;
  }
  GURL popup_url = action->GetPopupUrl(tab_id);
  if (!popup_url.is_valid()) {
    finish_without_popup();
    return;
  }
  // The host runs against `action_browser`, so the popup document runs in
  // the extension's own profile; the page shows in this window, the one the
  // user clicked in.
  std::unique_ptr<extensions::ExtensionViewHost> host =
      extensions::ExtensionViewHostFactory::CreatePopupHost(
          *extension, popup_url, action_browser);
  if (!host || !view_->GetWidget()) {
    finish_without_popup();
    return;
  }
  popup_ = std::make_unique<surfaces::ExtensionPopupPanel>(
      this, view_->GetWidget(), action_browser, std::move(host));
}

void TangentExtensionsController::PlacePopup(const base::DictValue& event) {
  if (!popup_) {
    return;
  }
  popup_->Place(gfx::Rect(std::lround(event.FindDouble("x").value_or(0)),
                          std::lround(event.FindDouble("y").value_or(0)),
                          std::lround(event.FindDouble("w").value_or(0)),
                          std::lround(event.FindDouble("h").value_or(0))),
                std::lround(event.FindDouble("radius").value_or(0)));
}

void TangentExtensionsController::DismissPopup(const base::DictValue&) {
  if (popup_) {
    popup_->Dismiss();
  }
}

void TangentExtensionsController::ExtensionPopupSized(const gfx::Size& size) {
  WindowSetExtensionPopupGpuiMac(view_->gpui_handle_, size);
}

void TangentExtensionsController::ExtensionPopupClosed(bool page_had_focus) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->DeleteSoon(
      FROM_HERE, std::move(popup_));
  if (page_had_focus) {
    view_->FocusDisplayedPage();
  }
}

void TangentExtensionsController::TogglePin(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  Profile* profile = view_->DisplayedProfile();
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!id || !model || !model->HasAction(*id) ||
      model->IsActionForcePinned(*id)) {
    return;
  }
  model->SetActionVisibility(*id, !model->IsActionPinned(*id));
}

void TangentExtensionsController::SetEnabled(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  std::optional<bool> enabled = event.FindBool("enabled");
  Profile* profile = view_->DisplayedProfile();
  if (!id || !enabled.has_value() || !profile) {
    return;
  }
  extensions::ExtensionRegistrar* registrar =
      extensions::ExtensionRegistrar::Get(profile);
  if (!registrar) {
    return;
  }
  if (*enabled) {
    registrar->EnableExtension(*id);
  } else {
    registrar->DisableExtension(
        *id, {extensions::disable_reason::DISABLE_USER_ACTION});
  }
  SyncInstalledExtensions();
}

void TangentExtensionsController::Reload(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  Profile* profile = view_->DisplayedProfile();
  if (!id || !profile) {
    return;
  }
  if (extensions::ExtensionRegistrar* registrar =
          extensions::ExtensionRegistrar::Get(profile)) {
    registrar->ReloadExtension(*id);
  }
}

void TangentExtensionsController::Remove(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  Profile* profile = view_->DisplayedProfile();
  if (!id || !profile) {
    return;
  }
  if (extensions::ExtensionRegistrar* registrar =
          extensions::ExtensionRegistrar::Get(profile)) {
    std::u16string error;
    registrar->UninstallExtension(
        *id, extensions::UNINSTALL_REASON_USER_INITIATED, &error);
  }
  SyncInstalledExtensions();
}

void TangentExtensionsController::SetDeveloperMode(
    const base::DictValue& event) {
  std::optional<bool> enabled = event.FindBool("enabled");
  Profile* profile = view_->DisplayedProfile();
  if (!enabled.has_value() || !profile || !profile->GetPrefs()) {
    return;
  }
  profile->GetPrefs()->SetBoolean(prefs::kExtensionsUIDeveloperMode, *enabled);
  SyncInstalledExtensions();
}

void TangentExtensionsController::LoadUnpacked() {
  if (!view_->gpui_handle_) {
    return;
  }
  PickUnpackedExtensionDirGpuiMac(
      view_->gpui_handle_,
      base::BindOnce(&TangentExtensionsController::OnUnpackedDirPicked,
                     weak_factory_.GetWeakPtr()));
}

void TangentExtensionsController::OnUnpackedDirPicked(base::FilePath path) {
  Profile* profile = view_->DisplayedProfile();
  if (path.empty() || !profile) {
    return;
  }
  extensions::UnpackedInstaller::Create(profile)->Load(path);
}

void TangentExtensionsController::UpdateAll() {
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  if (extensions::ExtensionUpdater* updater =
          extensions::ExtensionUpdater::Get(profile)) {
    extensions::ExtensionUpdater::CheckParams params;
    params.fetch_priority = extensions::DownloadFetchPriority::kForeground;
    params.install_immediately = true;
    updater->CheckNow(std::move(params));
  }
}

}  // namespace tangent
