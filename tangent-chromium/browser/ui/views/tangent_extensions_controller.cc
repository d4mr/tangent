// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_extensions_controller.h"

#include <algorithm>

#include "base/functional/bind.h"
#include "base/strings/string_util.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/extensions/api/side_panel/side_panel_service.h"
#include "chrome/browser/extensions/extension_view.h"
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/extensions/extension_view_host_factory.h"
#include "chrome/browser/extensions/updater/extension_updater.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents_observer.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_system.h"
#include "extensions/browser/management_policy.h"
#include "extensions/browser/ui_util.h"
#include "extensions/browser/unpacked_installer.h"
#include "extensions/common/manifest.h"
#include "extensions/common/manifest_handlers/description_info.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image_skia.h"
#include "ui/gfx/image/image_skia_rep.h"
#include "ui/views/controls/webview/unhandled_keyboard_event_handler.h"
#include "ui/views/widget/widget.h"

namespace tangent {

class TangentExtensionsController::SidePanelExtensionView
    : public extensions::ExtensionView,
      public content::WebContentsObserver {
 public:
  SidePanelExtensionView(TangentExtensionsController& controller,
                         extensions::ExtensionViewHost* host,
                         views::Widget* widget,
                         content::WebContents* owner)
      : controller_(controller), host_(host), widget_(widget) {
    // Only contextual hosts have an owning page. Tear down the host before
    // its Chromium tab delegate can outlive that page, even while hidden.
    Observe(owner);
  }
  ~SidePanelExtensionView() override = default;

  gfx::NativeView GetNativeView() override {
    return host_ && host_->host_contents()
               ? host_->host_contents()->GetNativeView()
               : gfx::NativeView();
  }
  void ResizeDueToAutoResize(content::WebContents*, const gfx::Size&) override {
  }
  void RenderFrameCreated(content::RenderFrameHost*) override {}
  bool HandleKeyboardEvent(
      content::WebContents*,
      const input::NativeWebKeyboardEvent& event) override {
    if (!widget_) {
      return false;
    }
    return unhandled_keyboard_.HandleKeyboardEvent(event,
                                                   widget_->GetFocusManager());
  }
  void OnLoaded() override {}

 private:
  void WebContentsDestroyed() override { controller_->CloseSidePanel(); }

  const raw_ref<TangentExtensionsController> controller_;
  raw_ptr<extensions::ExtensionViewHost> host_;
  raw_ptr<views::Widget> widget_;
  views::UnhandledKeyboardEventHandler unhandled_keyboard_;
};

using browser_view_internal::CommittedDisplayContext;

namespace {

// Encode the 2x Retina ImageSkiaRep (e.g. 32×32+ px) so extension icons stay
// sharp on HiDPI displays instead of shipping a blurry 16×16 1x bitmap.
// Sets `*needs_resync = true` when the 2x rep has not finished decoding yet.
std::vector<uint8_t> EncodeRetinaIconPng(const gfx::Image& icon,
                                         bool* needs_resync = nullptr) {
  if (icon.IsEmpty()) {
    return {};
  }
  const gfx::ImageSkia skia = icon.AsImageSkia();
  if (!skia.isNull()) {
    const gfx::ImageSkiaRep& rep = skia.GetRepresentation(2.0f);
    if (!rep.is_null() && !rep.GetBitmap().drawsNothing()) {
      if (needs_resync && rep.scale() < 1.9f) {
        *needs_resync = true;
      }
      if (std::optional<std::vector<uint8_t>> png =
              gfx::PNGCodec::FastEncodeBGRASkBitmap(
                  rep.GetBitmap(), /*discard_transparency=*/false);
          png && !png->empty()) {
        return std::move(*png);
      }
    }
  }
  scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
  if (png && png->size() > 0) {
    return std::vector<uint8_t>(png->begin(), png->end());
  }
  return {};
}

}  // namespace

TangentExtensionsController::TangentExtensionsController(
    TangentBrowserView& view)
    : view_(view) {}

TangentExtensionsController::~TangentExtensionsController() {
  ClosePopup();
}

void TangentExtensionsController::FollowProfile(Profile* profile) {
  if (side_panel_host_ && side_panel_profile_ != profile) {
    CloseSidePanel();
  }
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
  ApplyInitialUBlockOriginDefaultsIfNeeded(profile);
  SyncActions();
  SyncInstalledExtensions();
}

void TangentExtensionsController::ClosePopup() {
  popup_.reset();
  CloseSidePanel();
}

void TangentExtensionsController::CloseSidePanel() {
  const bool was_open = side_panel_host_ != nullptr;
  // Detach the WebContents NSView from our native AppKit clip layer BEFORE
  // destroying `ExtensionViewHost`.
  if (view_->gpui_handle_) {
    RemoveExtensionSidePanelLayerGpuiMac(view_->gpui_handle_);
  }
  side_panel_host_.reset();
  side_panel_ext_view_.reset();
  side_panel_extension_id_.clear();
  side_panel_title_.clear();
  side_panel_icon_png_.clear();
  side_panel_profile_ = nullptr;
  side_panel_hidden_ = false;
  side_panel_closing_ = false;
  side_panel_close_widened_ = false;
  if (was_open) {
    if (view_->gpui_handle_) {
      WindowSetExtensionSidePanelGpuiMac(view_->gpui_handle_, {}, {}, {}, 0.0f);
    }
    view_->InvalidateLayout();
  }
}

void TangentExtensionsController::RequestCloseSidePanel() {
  if (!side_panel_host_) {
    return;
  }
  if (!view_->gpui_handle_) {
    CloseSidePanel();
    return;
  }
  side_panel_closing_ = true;
  side_panel_close_widened_ = false;
  WindowSetExtensionSidePanelGpuiMac(view_->gpui_handle_, {}, {}, {}, 0.0f);
}

bool TangentExtensionsController::ConsumeSidePanelClosePreWiden() {
  if (!side_panel_closing_ || side_panel_close_widened_) {
    return false;
  }
  side_panel_close_widened_ = true;
  return true;
}

void TangentExtensionsController::ResizeSidePanel(float width) {
  // Secant sends the new width before its matching page layout. Only that
  // layout places the panes, so a drag never mixes two steps' geometry.
  side_panel_width_ = std::clamp(static_cast<int>(std::lround(width)), 280, 900);
}

void TangentExtensionsController::LayoutSidePanel(const gfx::Rect& clip_bounds,
                                                  int content_width,
                                                  float corner_radius) {
  if (!side_panel_host_ || !side_panel_host_->host_contents() ||
      !view_->gpui_handle_ || !view_->GetWidget()) {
    return;
  }
  PlaceExtensionSidePanelLayerGpuiMac(
      view_->gpui_handle_, view_->GetWidget(),
      side_panel_host_->host_contents()->GetNativeView(), clip_bounds,
      content_width, corner_radius);
}

void TangentExtensionsController::OpenSidePanel(
    const extensions::Extension& extension,
    const std::string& path,
    Browser* action_browser,
    content::WebContents* active_contents,
    int tab_id) {
  CloseSidePanel();
  const GURL url = extension.GetResourceURL(path);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = action_browser->GetProfile();
  extensions::SidePanelService* sp_service =
      extensions::SidePanelService::Get(profile);
  const bool tab_specific =
      sp_service &&
      sp_service->GetSpecificOptionsForTab(extension, tab_id).path.has_value();
  tabs::TabInterface* tab_interface =
      tab_specific && active_contents
          ? tabs::TabInterface::MaybeGetFromContents(active_contents)
          : nullptr;
  if (tab_specific && !tab_interface) {
    return;
  }
  std::unique_ptr<extensions::ExtensionViewHost> host =
      tab_interface
          ? extensions::ExtensionViewHostFactory::CreateSidePanelHost(
                extension, url, /*browser=*/nullptr, tab_interface)
          : extensions::ExtensionViewHostFactory::CreateSidePanelHost(
                extension, url, action_browser, /*tab_interface=*/nullptr);
  if (!host) {
    return;
  }
  side_panel_host_ = std::move(host);
  side_panel_host_->SetCloseHandler(base::BindOnce(
      [](base::WeakPtr<TangentExtensionsController> self,
         extensions::ExtensionHost*) {
        if (!self) {
          return;
        }
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE,
            base::BindOnce(&TangentExtensionsController::CloseSidePanel, self));
      },
      weak_factory_.GetWeakPtr()));
  side_panel_extension_id_ = extension.id();
  side_panel_title_ = extension.name();
  side_panel_profile_ = profile;
  side_panel_closing_ = false;
  side_panel_close_widened_ = false;

  // Register our `ExtensionView` adapter before creating the renderer so
  // `ExtensionViewHost::LoadInitialURL` always has a valid native view.
  side_panel_ext_view_ = std::make_unique<SidePanelExtensionView>(
      *this, side_panel_host_.get(), view_->GetWidget(),
      tab_specific ? active_contents : nullptr);
  side_panel_host_->set_view(side_panel_ext_view_.get());
  if (view_->gpui_handle_ && view_->GetWidget() &&
      side_panel_host_->host_contents()) {
    // Pre-attach hidden at full `side_panel_width_` so the extension renders
    // its first frame at the exact settled width with zero reflow during slide.
    PlaceExtensionSidePanelLayerGpuiMac(
        view_->gpui_handle_, view_->GetWidget(),
        side_panel_host_->host_contents()->GetNativeView(), gfx::Rect(),
        side_panel_width_, 0.0f);
    side_panel_host_->host_contents()->WasShown();
  }
  side_panel_host_->CreateRendererSoon();
  if (sp_service) {
    sp_service->DispatchOnOpenedEvent(
        extension.id(), extensions::ExtensionTabUtil::GetWindowId(action_browser),
        tab_specific ? std::optional<int>(tab_id) : std::nullopt,
        url.GetPath());
  }

  std::vector<uint8_t> icon_png;
  if (extensions::ExtensionActionManager* action_manager =
          extensions::ExtensionActionManager::Get(profile)) {
    if (extensions::ExtensionAction* action =
            action_manager->GetExtensionAction(extension)) {
      gfx::Image icon = action->GetExplicitlySetIcon(tab_id);
      if (icon.IsEmpty()) {
        icon = action->GetDeclarativeIcon(tab_id);
      }
      if (icon.IsEmpty()) {
        icon = action->GetDefaultIconImage();
      }
      icon_png = EncodeRetinaIconPng(icon);
    }
  }
  side_panel_icon_png_ = icon_png;
  if (view_->gpui_handle_) {
    WindowSetExtensionSidePanelGpuiMac(
        view_->gpui_handle_, extension.id(), side_panel_title_,
        side_panel_icon_png_, static_cast<float>(side_panel_width_));
  }
  view_->InvalidateLayout();
}

void TangentExtensionsController::SyncSidePanelVisibility() {
  if (!side_panel_host_ || !side_panel_ext_view_ ||
      !side_panel_ext_view_->web_contents() || side_panel_closing_) {
    return;
  }
  // Match the committed page that received the action, independent of Peek
  // and the hidden host browser's selection.
  const DisplayContext display = CommittedDisplayContext(
      BrowserForInterface(view_->browser()), view_->viewport_id(),
      view_->ActiveSpaceIdString());
  const bool hide = display.contents != side_panel_ext_view_->web_contents();
  if (side_panel_hidden_ == hide) {
    return;
  }
  side_panel_hidden_ = hide;
  if (hide) {
    RemoveExtensionSidePanelLayerGpuiMac(view_->gpui_handle_);
    side_panel_host_->host_contents()->WasHidden();
    WindowSetExtensionSidePanelGpuiMac(view_->gpui_handle_, {}, {}, {}, 0.0f);
  } else {
    side_panel_host_->host_contents()->WasShown();
    WindowSetExtensionSidePanelGpuiMac(
        view_->gpui_handle_, side_panel_extension_id_, side_panel_title_,
        side_panel_icon_png_, static_cast<float>(side_panel_width_));
  }
  view_->InvalidateLayout();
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
  SyncSidePanelVisibility();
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
  bool needs_retina_resync = false;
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
      info.icon_png = EncodeRetinaIconPng(icon, &needs_retina_resync);
    }
    actions.push_back(std::move(info));
  }

  SetExtensionActionsGpuiMac(view_->gpui_handle_, actions);
  SyncInstalledExtensions();
  if (needs_retina_resync && !retina_icon_resync_scheduled_) {
    retina_icon_resync_scheduled_ = true;
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce(
            [](base::WeakPtr<TangentExtensionsController> self) {
              if (!self) {
                return;
              }
              self->retina_icon_resync_scheduled_ = false;
              self->SyncActions();
            },
            weak_factory_.GetWeakPtr()),
        base::Milliseconds(120));
  }
}

TangentExtensionsController::Permissions
TangentExtensionsController::PermissionsFor(
    Profile* profile,
    const extensions::Extension& extension) {
  extensions::ExtensionSystem* system =
      extensions::ExtensionSystem::Get(profile);
  extensions::ManagementPolicy* policy =
      system ? system->management_policy() : nullptr;
  const bool can_modify =
      policy && policy->UserMayModifySettings(&extension, nullptr);
  return {can_modify,
          can_modify && !policy->MustRemainInstalled(&extension, nullptr)};
}

void TangentExtensionsController::SyncInstalledExtensions() {
  if (!view_->gpui_handle_) {
    return;
  }
  Profile* profile = view_->DisplayedProfile();
  PrefService* prefs = profile ? profile->GetPrefs() : nullptr;
  const bool dev_mode =
      prefs && prefs->GetBoolean(prefs::kExtensionsUIDeveloperMode);

  SetInstalledExtensionsGpuiMac(view_->gpui_handle_, InstalledExtensions(),
                                dev_mode);
}

std::vector<GpuiInstalledExtensionInfo>
TangentExtensionsController::InstalledExtensions() const {
  Profile* profile = view_->DisplayedProfile();
  extensions::ExtensionRegistry* registry =
      profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
  if (!profile || !registry) {
    return {};
  }
  ToolbarActionsModel* model = ToolbarActionsModel::Get(profile);
  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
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
      info.can_pin = CanTogglePin(profile, ext->id());
      info.pinned = model && model->IsActionPinned(ext->id());
      info.is_unpacked =
          extensions::Manifest::IsUnpackedLocation(ext->location());
      const Permissions permissions = PermissionsFor(profile, *ext);
      info.can_disable = permissions.can_modify;
      info.can_uninstall = permissions.can_uninstall;

      if (action_manager) {
        if (extensions::ExtensionAction* action =
                action_manager->GetExtensionAction(*ext)) {
          gfx::Image icon = action->GetDefaultIconImage();
          if (!icon.IsEmpty()) {
            info.icon_png = EncodeRetinaIconPng(icon);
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

  return rows;
}

void TangentExtensionsController::OnExtensionLoaded(
    content::BrowserContext*,
    const extensions::Extension* extension) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    ApplyInitialUBlockOriginDefaultsIfNeeded(view_->DisplayedProfile());
  }
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnExtensionUnloaded(
    content::BrowserContext*,
    const extensions::Extension* extension,
    extensions::UnloadedExtensionReason) {
  if (extension && extension->id() == side_panel_extension_id_) {
    CloseSidePanel();
  }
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
    const extensions::Extension* extension,
    extensions::UninstallReason) {
  if (extension && extension->id() == side_panel_extension_id_) {
    CloseSidePanel();
  }
  SyncInstalledExtensions();
}

void TangentExtensionsController::OnShutdown(
    extensions::ExtensionRegistry*) {
  registry_observation_.Reset();
}

// ToolbarActionsModel::Observer — every change re-pushes the whole action strip
// (the set is tiny; a full re-push is simpler than diffing).
void TangentExtensionsController::OnToolbarActionAdded(
    const ToolbarActionsModel::ActionId&) {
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
      BrowserForInterface(view_->browser()), view_->viewport_id(),
      view_->ActiveSpaceIdString());
  Browser* action_browser = display.contents_host;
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

  // Extensions like MetaMask use `chrome.sidePanel` (either with
  // `openPanelOnActionClick: true` or with no popup and an enabled side panel).
  // Toggle them in our split-style native side panel card beside the page.
  if (extensions::SidePanelService* sp_service =
          extensions::SidePanelService::Get(profile)) {
    const extensions::api::side_panel::PanelOptions options =
        sp_service->GetOptions(*extension, tab_id);
    const bool available = options.enabled.value_or(false) &&
                           options.path.has_value() && !options.path->empty();
    const bool wants_side_panel =
        available &&
        (show_action ==
             extensions::ExtensionAction::ShowAction::kToggleSidePanel ||
         sp_service->OpenSidePanelOnIconClick(extension->id()) || !wants_popup);
    if (wants_side_panel) {
      finish_without_popup();
      if (has_side_panel() && side_panel_extension_id_ == extension->id()) {
        if (side_panel_closing_ && view_->gpui_handle_) {
          side_panel_closing_ = false;
          WindowSetExtensionSidePanelGpuiMac(
              view_->gpui_handle_, side_panel_extension_id_, side_panel_title_,
              side_panel_icon_png_, static_cast<float>(side_panel_width_));
        } else {
          RequestCloseSidePanel();
        }
      } else {
        OpenSidePanel(*extension, *options.path, action_browser, web_contents,
                      tab_id);
      }
      return;
    }
  }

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
      this, view_->GetWidget(), web_contents, std::move(host));
}

bool TangentExtensionsController::FocusPopup() {
  return popup_ && popup_->FocusIfShown();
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

bool TangentExtensionsController::CanTogglePin(Profile* profile,
                                               const std::string& id) {
  auto* model = profile ? ToolbarActionsModel::Get(profile) : nullptr;
  return model && !profile->IsOffTheRecord() && model->HasAction(id) &&
         !model->IsActionForcePinned(id);
}

void TangentExtensionsController::TogglePin(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  Profile* profile = view_->DisplayedProfile();
  if (!id || !CanTogglePin(profile, *id)) {
    return;
  }
  auto* model = ToolbarActionsModel::Get(profile);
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
  // A second window may have already removed it. The registrar requires
  // an installed extension and rechecks management policy itself.
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  if (!registry || !registry->GetInstalledExtension(*id)) {
    SyncInstalledExtensions();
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
