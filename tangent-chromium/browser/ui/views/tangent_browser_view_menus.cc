// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;
using browser_view_internal::DevToolsDockSideIndex;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::TangentExtensionUninstallHelper;
using browser_view_internal::VisibleProfiles;
using browser_view_internal::kDevToolsMenuClose;
using browser_view_internal::kDevToolsMenuDockBottom;
using browser_view_internal::kDevToolsMenuDockLeft;
using browser_view_internal::kDevToolsMenuDockRight;
using browser_view_internal::kDevToolsMenuUndock;
using browser_view_internal::kExtensionMenuManage;
using browser_view_internal::kExtensionMenuOptions;
using browser_view_internal::kExtensionMenuRemove;
using browser_view_internal::kExtensionMenuTogglePin;
using browser_view_internal::kSavedFolderMenuDelete;
using browser_view_internal::kSavedFolderMenuDeleteWithContents;
using browser_view_internal::kSavedFolderMenuSetIcon;
using browser_view_internal::kSavedMenuRename;
using browser_view_internal::kSpaceMenuAppearance;
using browser_view_internal::kSpaceMenuChangeIcon;
using browser_view_internal::kSpaceMenuChangeProfile;
using browser_view_internal::kSpaceMenuDelete;
using browser_view_internal::kSpaceMenuNewFolder;
using browser_view_internal::kSpaceMenuNewProfile;
using browser_view_internal::kSpaceMenuProfileBase;
using browser_view_internal::kSpaceMenuRename;
using browser_view_internal::kTabMenuClose;
using browser_view_internal::kTabMenuCopyLink;
using browser_view_internal::kTabMenuRemoveFavorite;
using browser_view_internal::kTabMenuRename;

void TangentBrowserView::RunContextMenu(
    std::unique_ptr<ui::SimpleMenuModel> model) {
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  const gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentBrowserView::ShowSpaceContextMenu(const std::string& space_id) {
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space) {
    return;
  }
  menu_target_space_id_ = space_id;
  menu_target_space_profile_key_ = space->profile_key;
  menu_profile_targets_.clear();

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSpaceMenuRename, u"Rename");
  model->AddItem(kSpaceMenuChangeIcon, u"Change Icon…");
  model->AddItem(kSpaceMenuAppearance, u"Appearance…");

  auto profile_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  if (ProfileManager* pm = g_browser_process->profile_manager()) {
    int cmd = kSpaceMenuProfileBase;
    for (ProfileAttributesEntry* entry : VisibleProfiles(pm)) {
      menu_profile_targets_[cmd] = entry->GetPath().BaseName().AsUTF8Unsafe();
      profile_submenu->AddItem(cmd, entry->GetName());
      ++cmd;
    }
    if (!menu_profile_targets_.empty()) {
      profile_submenu->AddSeparator(ui::NORMAL_SEPARATOR);
    }
    profile_submenu->AddItem(kSpaceMenuNewProfile, u"New Profile…");
  }
  space_profile_menu_model_ = std::move(profile_submenu);
  model->AddSubMenu(kSpaceMenuChangeProfile, u"Change Profile",
                    space_profile_menu_model_.get());

  // Saved-tab folders: this menu is the saved section's context menu (the
  // space header's three-dots AND its right-click), so folder creation lives
  // here.
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuNewFolder, u"New Folder");

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuDelete, u"Delete Space");
  RunContextMenu(std::move(model));
}

void TangentBrowserView::ShowExtensionContextMenu(
    const std::string& extension_id) {
  Profile* profile = DisplayedProfile();
  extensions::ExtensionRegistry* registry =
      profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(extension_id) : nullptr;
  ToolbarActionsModel* toolbar_model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!extension || !toolbar_model || !toolbar_model->HasAction(extension_id)) {
    return;
  }

  menu_target_extension_id_ = extension_id;
  menu_target_extension_profile_ = profile->GetWeakPtr();
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(
      kExtensionMenuTogglePin,
      toolbar_model->IsActionPinned(extension_id) ? u"Unpin" : u"Pin");
  if (extensions::OptionsPageInfo::HasOptionsPage(extension)) {
    model->AddItem(kExtensionMenuOptions, u"Options");
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kExtensionMenuManage, u"Manage extension");
  model->AddItem(kExtensionMenuRemove, u"Remove…");
  RunContextMenu(std::move(model));
}

void TangentBrowserView::ShowSavedFolderContextMenu(
    workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const base::Uuid folder_uuid =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const std::optional<TangentSavedTabBridge::FolderInfo> info =
      resolved && space_id.is_valid() && folder_uuid.is_valid()
          ? resolved.bridge->GetFolderInfo(space_id, folder_uuid)
          : std::nullopt;
  if (!info) {
    return;
  }

  menu_target_saved_ = std::move(target);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedMenuRename, u"Rename");
  model->AddItem(kSavedFolderMenuSetIcon, u"Set icon");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuDelete, u"Delete folder");
  std::u16string destructive = u"Delete folder and ";
  destructive.append(base::NumberToString16(info->descendant_count));
  destructive.append(u" items…");
  model->AddItem(kSavedFolderMenuDeleteWithContents, destructive);
  RunContextMenu(std::move(model));
}

void TangentBrowserView::ShowSavedTabContextMenu(
    workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || !resolved.node->is_url()) {
    return;
  }

  menu_target_saved_ = std::move(target);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedMenuRename, u"Rename");
  RunContextMenu(std::move(model));
}

void TangentBrowserView::ShowTabContextMenu(workspace::TabTarget command) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target) {
    return;
  }
  menu_target_tab_ = std::move(command);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kTabMenuRename, u"Rename…");
  model->AddItem(kTabMenuCopyLink, u"Copy Link");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuClose, u"Close Tab");
  if (target.is_favorite) {
    model->AddSeparator(ui::NORMAL_SEPARATOR);
    model->AddItem(kTabMenuRemoveFavorite, u"Remove Favorite");
  }
  RunContextMenu(std::move(model));
}

void TangentBrowserView::ShowDevToolsDockMenu(int pane, std::string side) {
  if (!devtools_dock_presenter() ||
      !devtools_dock_presenter()->BoundFrontendContents(pane)) {
    return;
  }
  menu_target_devtools_pane_ = pane;
  menu_devtools_side_ = std::move(side);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddCheckItem(kDevToolsMenuDockRight, u"Dock to Right");
  model->AddCheckItem(kDevToolsMenuDockBottom, u"Dock to Bottom");
  model->AddCheckItem(kDevToolsMenuDockLeft, u"Dock to Left");
  model->AddCheckItem(kDevToolsMenuUndock, u"Undock into Separate Window");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kDevToolsMenuClose, u"Close DevTools");
  RunContextMenu(std::move(model));
}

bool TangentBrowserView::IsCommandIdChecked(int command_id) const {
  switch (command_id) {
    case kDevToolsMenuDockRight:
    case kDevToolsMenuDockBottom:
    case kDevToolsMenuDockLeft:
    case kDevToolsMenuUndock:
      return DevToolsDockSideIndex(menu_devtools_side_) ==
             static_cast<uint32_t>(command_id - kDevToolsMenuDockRight);
  }
  return false;
}

bool TangentBrowserView::IsCommandIdEnabled(int command_id) const {
  if (command_id == kExtensionMenuTogglePin) {
    Profile* profile = menu_target_extension_profile_.get();
    ToolbarActionsModel* model =
        profile ? ToolbarActionsModel::Get(profile) : nullptr;
    return model && model->HasAction(menu_target_extension_id_) &&
           !model->IsActionForcePinned(menu_target_extension_id_);
  }
  return true;
}

void TangentBrowserView::ExecuteCommand(int command_id, int event_flags) {
  const auto resolve_menu_tab = [this]() {
    if (!menu_target_tab_) {
      return TangentWorkspaceService::ResolvedTabTarget();
    }
    return TangentWorkspaceService::GetInstance()->Resolve(*menu_target_tab_);
  };
  // The menu's extension, enabled in the profile the menu opened for.
  const auto menu_extension = [this]() -> const extensions::Extension* {
    Profile* profile = menu_target_extension_profile_.get();
    extensions::ExtensionRegistry* registry =
        profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
    return registry ? registry->enabled_extensions().GetByID(
                          menu_target_extension_id_)
                    : nullptr;
  };
  switch (command_id) {
    case kDevToolsMenuDockRight:
    case kDevToolsMenuDockBottom:
    case kDevToolsMenuDockLeft:
    case kDevToolsMenuUndock:
      // The side is GPUI's fact: the choice enters its split gateway.
      ChooseDevToolsDockSideGpuiMac(
          gpui_handle_,
          static_cast<uint32_t>(command_id - kDevToolsMenuDockRight));
      return;
    case kDevToolsMenuClose: {
      content::WebContents* frontend =
          devtools_dock_presenter()
              ? devtools_dock_presenter()->BoundFrontendContents(
                    menu_target_devtools_pane_)
              : nullptr;
      if (DevToolsWindow* window =
              frontend ? DevToolsWindow::AsDevToolsWindow(frontend)
                       : nullptr) {
        window->TangentCloseDocked();
      }
      return;
    }
    case kExtensionMenuTogglePin:
      if (IsCommandIdEnabled(command_id)) {
        ToolbarActionsModel* model =
            ToolbarActionsModel::Get(menu_target_extension_profile_.get());
        model->SetActionVisibility(
            menu_target_extension_id_,
            !model->IsActionPinned(menu_target_extension_id_));
      }
      return;
    case kExtensionMenuOptions: {
      Profile* profile = menu_target_extension_profile_.get();
      const extensions::Extension* extension = menu_extension();
      content::WebContents* contents = EffectiveActiveWebContents();
      if (extension && contents && contents->GetBrowserContext() == profile &&
          extensions::OptionsPageInfo::HasOptionsPage(extension)) {
        extensions::ExtensionTabUtil::OpenOptionsPageFromWebContents(extension,
                                                                     contents);
      }
      return;
    }
    case kExtensionMenuManage: {
      Profile* profile = menu_target_extension_profile_.get();
      Browser* owner = EffectiveCommandBrowser();
      if (profile && owner && owner->GetProfile() == profile) {
        chrome::ShowExtensions(owner, menu_target_extension_id_);
      }
      return;
    }
    case kExtensionMenuRemove: {
      const extensions::Extension* extension = menu_extension();
      if (extension && GetWidget()) {
        TangentExtensionUninstallHelper::Begin(
            menu_target_extension_profile_.get(),
            GetWidget()->GetNativeWindow(), extension);
      }
      return;
    }
    case kSavedMenuRename: {
      if (!menu_target_saved_ ||
          menu_target_saved_->space_id.value() != ActiveSpaceIdString()) {
        return;
      }
      const auto resolved =
          TangentWorkspaceService::GetInstance()->Resolve(*menu_target_saved_);
      if (!resolved) {
        return;
      }
      if (resolved.node->is_folder()) {
        BeginSavedFolderRenameGpuiMac(
            gpui_handle_, menu_target_saved_->saved_id.value(),
            menu_target_saved_->profile_key.value(),
            menu_target_saved_->space_id.value());
      } else if (resolved.node->is_url()) {
        BeginSavedTabRenameGpuiMac(
            gpui_handle_, menu_target_saved_->saved_id.value(),
            menu_target_saved_->profile_key.value(),
            menu_target_saved_->space_id.value());
      }
      return;
    }
    case kSavedFolderMenuSetIcon:
      if (!menu_target_saved_ ||
          !TangentWorkspaceService::GetInstance()->Resolve(
              *menu_target_saved_)) {
        return;
      }
      BeginSavedFolderIconPickerGpuiMac(
          gpui_handle_, menu_target_saved_->saved_id.value(),
          menu_target_saved_->profile_key.value(),
          menu_target_saved_->space_id.value());
      return;
    case kSavedFolderMenuDelete: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (resolved && space_id.is_valid() && folder_id.is_valid()) {
        resolved.bridge->DeleteFolderPromotingChildren(space_id, folder_id);
      }
      return;
    }
    case kSavedFolderMenuDeleteWithContents:
      // Tangent asks first, in its own alert;
      // only its Delete comes back, as saved_folder_delete_confirmed.
      if (!menu_target_saved_ ||
          !TangentWorkspaceService::GetInstance()->Resolve(
              *menu_target_saved_)) {
        return;
      }
      ConfirmSavedFolderDeleteGpuiMac(
          gpui_handle_, menu_target_saved_->saved_id.value(),
          menu_target_saved_->profile_key.value(),
          menu_target_saved_->space_id.value());
      return;
    case kTabMenuRename: {
      const auto target = resolve_menu_tab();
      if (target) {
        BeginTabRenameGpuiMac(
            gpui_handle_, menu_target_tab_->tab_id.value(),
            menu_target_tab_->profile_key.value());
      }
      return;
    }
    case kTabMenuCopyLink: {
      const auto target = resolve_menu_tab();
      if (target) {
        ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
        writer.WriteText(base::UTF8ToUTF16(
            TangentDisplayUrl(target.contents->GetVisibleURL())));
      }
      return;
    }
    case kTabMenuClose:
      if (resolve_menu_tab()) {
        HandleTabClosed(*menu_target_tab_);
      }
      return;
    case kTabMenuRemoveFavorite: {
      const auto target = resolve_menu_tab();
      if (target && target.is_favorite) {
        HandleTabFavoriteSet(*menu_target_tab_, /*favorite=*/false);
      }
      return;
    }
    case kSpaceMenuRename:
      // Start the GPUI inline rename editor for this space. GPUI replies with
      // {"type":"space_renamed", space_id, name} on commit; key routing
      // follows keyboard_claim_changed.
      BeginSpaceRenameGpuiMac(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuChangeIcon:
      BeginSpaceIconPickerGpuiMac(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuAppearance:
      OpenThemePickerGpuiMac(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuNewProfile:
      profile_sheet_rebind_space_id_ = menu_target_space_id_;
      WindowOpenProfileCreationGpuiMac(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuNewFolder:
      HandleSavedFolderCreate(menu_target_space_profile_key_,
                              menu_target_space_id_);
      return;
    case kSpaceMenuDelete: {
      // One serialized runtime transaction retires the host, clears affected
      // presentations, publishes/persists the catalog, then selects the first
      // remaining rail row as the fallback.
      TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
      service->RemoveSpace(
          menu_target_space_id_,
          base::BindOnce(
              [](base::WeakPtr<TangentBrowserView> view,
                 workspace::Status status) {
                if (!view || status != workspace::Status::kOk) {
                  return;
                }
                const workspace::WorkspaceSnapshot snapshot =
                    TangentWorkspaceService::GetInstance()->CatalogSnapshot();
                if (!snapshot.spaces.empty()) {
                  view->HandleSpaceSelected(snapshot.spaces.front().id.value());
                }
              },
              weak_factory_.GetWeakPtr()));
      return;
    }
    case kSpaceMenuChangeProfile:
      return;  // Parent of the submenu; no direct action.
    default: {
      auto it = menu_profile_targets_.find(command_id);
      if (it != menu_profile_targets_.end()) {
        // The transaction re-presents every viewport showing or targeting the
        // Space before it reports success; callers never choreograph a
        // one-window follow-up selection.
        TangentWorkspaceService::GetInstance()->RebindSpaceProfile(
            menu_target_space_id_, it->second);
      }
      return;
    }
  }
}

void TangentBrowserView::HandleTabSaveRequested(
    workspace::TabTarget target,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.space_id || resolved.is_favorite) {
    return;
  }
  const std::string space_id = resolved.space_id->value();
  Profile* profile = resolved.host->GetProfile();
  std::optional<workspace::SpaceRecord> space =
      service->FindSpace(space_id);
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
  // `before` names a row of the space folder itself; the bridge resolves it
  // against the model now and refuses an anchor that is gone.
  if (!bridge->AddRow(space_uuid, space->name, url, title, before,
                      TangentTabId::GetOrCreate(contents))) {
    LOG(ERROR) << "Saved row add rejected by authoritative bridge";
    return;
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSiteSettingsRequested(
    const base::DictValue& event) {
  // Two senders, one surface:
  //  - the site menu's Page Info tile, {"type":"site_settings_requested"}:
  //    the page the viewport's commands route to (an attached Peek first),
  //    hung under the site-menu button.
  //  - the window bar's security marker adds "page":"window" and
  //    "anchor":{x,y,w,h} (window-local logical px, the basis of
  //    gpui_content_bounds_). The marker describes the page THAT bar names,
  //    the window's own even under a Peek, so it resolves the page exactly as
  //    SyncTabsToGpui does and hangs under the marker.
  const std::string* page = event.FindString("page");
  if (page && *page != "window") {
    LOG(ERROR) << "site_settings_requested: unknown page \"" << *page << "\"";
    return;
  }
  content::WebContents* contents =
      !page ? EffectivePageWebContents()
      : ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  GURL url = contents->GetLastCommittedURL();
  if (!url.is_valid() || url.is_empty()) {
    return;
  }
  // Screen coords via this view's own screen bounds (it spans the window).
  // Without a sender anchor, hang under the site-settings button: the top
  // bar's right cluster sits just above the content island's top-right
  // corner.
  gfx::Rect screen = GetBoundsInScreen();
  gfx::Rect anchor(screen.x() + gpui_content_bounds_.right() - 44,
                   screen.y() + std::max(0, gpui_content_bounds_.y() - 34), 28,
                   28);
  if (const base::DictValue* rect = event.FindDict("anchor")) {
    anchor = gfx::Rect(
        screen.x() + static_cast<int>(rect->FindDouble("x").value_or(0)),
        screen.y() + static_cast<int>(rect->FindDouble("y").value_or(0)),
        std::max(0, static_cast<int>(rect->FindDouble("w").value_or(0))),
        std::max(0, static_cast<int>(rect->FindDouble("h").value_or(0))));
  }
  std::unique_ptr<PageInfoBubbleSpecification> specification =
      PageInfoBubbleSpecification::Builder(
          views::BubbleAnchor(), GetWidget()->GetNativeWindow(), contents, url)
          .AddAnchorRect(anchor)
          .Build();
  views::BubbleDialogDelegateView* bubble =
      PageInfoBubbleView::CreatePageInfoBubble(std::move(specification));
  bubble->GetWidget()->Show();
}

void TangentBrowserView::HandleExtensionActionClicked(
    const base::DictValue& event) {
  // {"type":"extension_action_clicked","id":"<action id>"}. GPUI closes an
  // open popup before a click reaches here (it is transient UI); one still
  // open goes now, as the click's own popup, or none, takes its place.
  const std::string* id = event.FindString("id");
  if (!id) {
    return;
  }
  const std::string& action_id = *id;
  if (extension_popup_) {
    extension_popup_.reset();
    WindowSetExtensionPopupGpuiMac(gpui_handle_, gfx::Size());
  }
  auto finish_without_popup = [this]() {
    WindowSetExtensionPopupGpuiMac(gpui_handle_, gfx::Size());
  };
  // Stage 0: the click resolves against the
  // DISPLAYED space's profile and the EFFECTIVE (transplanted) tab — the
  // action strip lists that profile's extensions, so the click must run
  // there too: RunAction fires in the extension's own profile and the
  // activeTab grant lands on the tab the user is LOOKING at. Same-profile
  // spaces resolve to this window's own profile/active tab (unchanged).
  Profile* profile = DisplayedProfile();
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
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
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
  if (!host || !GetWidget()) {
    finish_without_popup();
    return;
  }
  extension_popup_ = std::make_unique<surfaces::ExtensionPopupPanel>(
      this, GetWidget(), action_browser, std::move(host));
}

void TangentBrowserView::OnEventExtensionPopupPlaced(
    const base::DictValue& event) {
  if (!extension_popup_) {
    return;
  }
  extension_popup_->Place(
      gfx::Rect(std::lround(event.FindDouble("x").value_or(0)),
                std::lround(event.FindDouble("y").value_or(0)),
                std::lround(event.FindDouble("w").value_or(0)),
                std::lround(event.FindDouble("h").value_or(0))),
      std::lround(event.FindDouble("radius").value_or(0)));
}

void TangentBrowserView::OnEventExtensionPopupDismissed(
    const base::DictValue&) {
  if (extension_popup_) {
    extension_popup_->Dismiss();
  }
}

void TangentBrowserView::ExtensionPopupSized(const gfx::Size& size) {
  WindowSetExtensionPopupGpuiMac(gpui_handle_, size);
}

void TangentBrowserView::ExtensionPopupClosed(bool page_had_focus) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->DeleteSoon(
      FROM_HERE, std::move(extension_popup_));
  if (page_had_focus) {
    FocusDisplayedPage();
  }
}

}  // namespace tangent
