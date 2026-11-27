// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_context_menus.h"

#include <cmath>
#include <set>

#include "chrome/browser/ui/browser_commands.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "tangent/browser/tabs/split_link_routing.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/webkit/tangent_content_engine.h"

namespace tangent {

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
using browser_view_internal::kSpaceMenuMoveLeft;
using browser_view_internal::kSpaceMenuMoveRight;
using browser_view_internal::kSpaceMenuNewFolder;
using browser_view_internal::kSpaceMenuNewProfile;
using browser_view_internal::kSpaceMenuProfileBase;
using browser_view_internal::kSpaceMenuRename;
using browser_view_internal::kSplitMenuChangeIcon;
using browser_view_internal::kSplitMenuCloseBoth;
using browser_view_internal::kSplitMenuCopyBothLinks;
using browser_view_internal::kSplitMenuLayout;
using browser_view_internal::kSplitMenuOpen;
using browser_view_internal::kSplitMenuPane0;
using browser_view_internal::kSplitMenuPane1;
using browser_view_internal::kSplitMenuPaneBase;
using browser_view_internal::kSplitMenuPaneStride;
using browser_view_internal::kSplitMenuRemove;
using browser_view_internal::kSplitMenuRename;
using browser_view_internal::kSplitMenuResetNameIcon;
using browser_view_internal::kSplitMenuResetRatio;
using browser_view_internal::kSplitMenuSave;
using browser_view_internal::kSplitMenuSeparate;
using browser_view_internal::kSplitMenuSwap;
using browser_view_internal::kSplitMenuUnsave;
using browser_view_internal::kSplitPaneClose;
using browser_view_internal::kSplitPaneCopyLink;
using browser_view_internal::kSplitPaneLinksInOtherPane;
using browser_view_internal::kSplitPaneRename;
using browser_view_internal::kSplitPaneSeparate;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::kTabMenuClose;
using browser_view_internal::kTabMenuCopyLink;
using browser_view_internal::kTabMenuOpenInSplit;
using browser_view_internal::kTabMenuRemoveFavorite;
using browser_view_internal::kTabMenuRename;

namespace {

enum MultiTabCommand {
  kMultiTabCopy = 10000,
  kMultiTabShare,
  kMultiTabIcon,
  kMultiTabMute,
  kMultiTabSplit,
  kMultiTabDuplicate,
  kMultiTabMove,
  kMultiTabFolder,
  kMultiTabArchive,
  kMultiTabArchiveBelow,
  kMultiTabMoveSpaceBase = 11000,
};

bool IsShareable(const GURL& url) {
  return url.is_valid() && (url.SchemeIsHTTPOrHTTPS() || url.SchemeIsFile());
}

}  // namespace

struct TangentContextMenus::MultiTabMenu {
  std::string space_id;
  std::vector<TabMenuTarget> targets;
  std::vector<workspace::TabTarget> below;
  std::unique_ptr<ui::SimpleMenuModel> move_menu;
  std::map<int, workspace::SpaceRecord> move_spaces;
  std::set<int> disabled;
  bool mute = true;
  bool unload = false;
};

struct TangentContextMenus::MultiTabItem {
  std::optional<workspace::TabTarget> live;
  std::optional<workspace::SavedTarget> saved;
  GURL url;
  std::u16string title;
  int model_index = TabStripModel::kNoTab;
  bool in_split = false;
  bool audible = false;
  bool muted = false;
};

std::optional<TangentContextMenus::MultiTabItem>
TangentContextMenus::ResolveMultiTabItem(const TabMenuTarget& target) const {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string& space = multi_tab_menu_->space_id;
  const base::Uuid space_id = base::Uuid::ParseLowercase(space);
  const auto space_record = service->FindSpace(space);
  if (!space_record) {
    return std::nullopt;
  }
  MultiTabItem item;
  if (const auto* live = std::get_if<workspace::TabTarget>(&target)) {
    item.live = *live;
  } else {
    const auto& saved = std::get<workspace::SavedTarget>(target);
    const auto resolved = service->Resolve(saved);
    if (!resolved || saved.space_id.value() != space ||
        saved.profile_key != space_record->profile_key ||
        !resolved.node->is_url()) {
      return std::nullopt;
    }
    const auto row = resolved.bridge->RowForSavedId(
        space_id, base::Uuid::ParseLowercase(saved.saved_id.value()));
    if (!row || row->is_favorite || !row->tab_id.is_valid()) {
      return std::nullopt;
    }
    item.saved = saved;
    item.url = resolved.node->url();
    item.in_split =
        resolved.bridge->SavedSplitForTabId(space_id, row->tab_id).has_value();
    const workspace::TabTarget live_tab{
        saved.profile_key, workspace::TabId(row->tab_id.AsLowercaseString())};
    if (service->Resolve(live_tab)) {
      item.live = live_tab;
    }
  }
  if (item.live) {
    const auto live = service->Resolve(*item.live);
    if (!live || live.is_favorite || live.space_id != space_record->id ||
        item.live->profile_key != space_record->profile_key) {
      return std::nullopt;
    }
    if (!item.saved) {
      TangentSavedTabBridge* bridge =
          TangentSavedTabBridge::GetForProfile(live.host->GetProfile());
      if (bridge &&
          bridge->RowForTabId(space_id, base::Uuid::ParseLowercase(
                                            item.live->tab_id.value()))) {
        return std::nullopt;
      }
    }
    TabStripModel* model = live.host->tab_strip_model();
    const int index = model->GetIndexOfWebContents(live.contents);
    if (index == TabStripModel::kNoTab) {
      return std::nullopt;
    }
    item.model_index = index;
    item.in_split |= model->GetSplitForTab(index).has_value();
    item.url = live.contents->GetVisibleURL();
    item.title = live.contents->GetTitle();
    item.audible = TangentContentEngine::IsAudible(live.contents);
    item.muted = live.contents->IsAudioMuted();
  }
  return item;
}

std::vector<TangentContextMenus::MultiTabItem>
TangentContextMenus::ResolveMultiTabItems(
    const std::vector<TabMenuTarget>& targets) const {
  std::vector<MultiTabItem> items;
  std::set<TabMenuTarget> seen;
  if (view_->ActiveSpaceIdString() != multi_tab_menu_->space_id) {
    return items;
  }
  for (const auto& target : targets) {
    auto item = ResolveMultiTabItem(target);
    if (!item || !seen.insert(target).second) {
      return {};
    }
    items.push_back(std::move(*item));
  }
  return items;
}

void TangentContextMenus::ShowMultiTabContextMenu(
    std::string space_id,
    std::vector<TabMenuTarget> targets,
    std::vector<workspace::TabTarget> below) {
  if (space_menu_runner_ && space_menu_runner_->IsRunning()) {
    return;
  }
  space_menu_runner_.reset();
  space_menu_model_.reset();
  multi_tab_menu_ = std::make_unique<MultiTabMenu>();
  auto& selection = *multi_tab_menu_;
  selection.space_id = std::move(space_id);
  selection.targets = std::move(targets);
  selection.below = std::move(below);
  const auto items = ResolveMultiTabItems(selection.targets);
  if (items.size() < 2) {
    return;
  }

  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto space = service->FindSpace(selection.space_id);
  if (!space) {
    return;
  }
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  const std::u16string count = base::NumberToString16(items.size());
  const auto add = [&](int command, const std::u16string& label, bool enabled) {
    model->AddItem(command, label);
    if (!enabled) {
      selection.disabled.insert(command);
    }
  };
  const bool all_saved = std::ranges::all_of(
      items, [](const auto& item) { return item.saved.has_value(); });
  const bool all_live = std::ranges::all_of(
      items, [](const auto& item) { return item.live.has_value(); });
  const bool any_live = std::ranges::any_of(
      items, [](const auto& item) { return item.live.has_value(); });
  const auto is_single = [](const auto& item) { return !item.in_split; };
  const bool all_single = std::ranges::all_of(items, is_single);
  const bool can_move =
      all_single && std::ranges::all_of(items, [&](const auto& item) {
        if (!item.live) {
          return true;
        }
        const auto claimant = service->DisplayingViewportId(
            item.live->profile_key.value(), item.live->tab_id.value());
        return claimant.empty() || claimant == view_->viewport_id();
      });

  add(kMultiTabCopy, u"Copy Links",
      std::ranges::any_of(
          items, [](const auto& item) { return item.url.is_valid(); }));
  add(kMultiTabShare, u"Share " + count + u" Items…",
      std::ranges::any_of(
          items, [](const auto& item) { return IsShareable(item.url); }));
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  // Custom icons belong to folders and splits, not individual URL rows.
  add(kMultiTabIcon, u"Change Icon…", false);
  const bool has_audio = std::ranges::any_of(
      items, [](const auto& item) { return item.muted || item.audible; });
  selection.mute = !std::ranges::all_of(
      items, [](const auto& item) { return !item.live || item.muted; });
  add(kMultiTabMute, selection.mute ? u"Mute" : u"Unmute", has_audio);
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  add(kMultiTabSplit, u"Open in Split View",
      items.size() == 2 && all_single && !items[0].saved && !items[1].saved &&
          service->CanCreateSplitWithTabs(view_->viewport_id(), *items[0].live,
                                          *items[1].live));
  add(kMultiTabDuplicate, u"Duplicate", any_live);

  selection.move_menu = std::make_unique<ui::SimpleMenuModel>(this);
  for (const auto& destination : service->CatalogSnapshot().spaces) {
    if (destination.id == space->id || destination.ephemeral_owner) {
      continue;
    }
    int command =
        kMultiTabMoveSpaceBase + static_cast<int>(selection.move_spaces.size());
    selection.move_spaces.emplace(command, destination);
    selection.move_menu->AddItem(command, base::UTF8ToUTF16(destination.name));
    if (!can_move || destination.profile_key != space->profile_key) {
      selection.disabled.insert(command);
    }
  }
  model->AddSubMenu(kMultiTabMove, u"Move to", selection.move_menu.get());
  if (std::ranges::none_of(selection.move_spaces, [&](const auto& entry) {
        return !selection.disabled.contains(entry.first);
      })) {
    selection.disabled.insert(kMultiTabMove);
  }
  add(kMultiTabFolder, u"New Folder with " + count + u" Items",
      all_single && !space->ephemeral_owner &&
          std::ranges::all_of(items, [](const auto& item) {
            return item.saved || item.url.is_valid();
          }));
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  selection.unload = all_saved && all_live;
  add(kMultiTabArchive,
      all_saved
          ? (selection.unload ? u"Unload " : u"Remove ") + count + u" Items"
          : u"Archive Tabs",
      true);
  add(kMultiTabArchiveBelow, u"Archive Tabs Below",
      std::ranges::any_of(selection.below, [&](const auto& target) {
        return ResolveMultiTabItem(target).has_value();
      }));
  RunContextMenu(std::move(model), /*multi_tab=*/true);
}

void TangentContextMenus::ExecuteMultiTabCommand(int command_id) {
  auto& selection = *multi_tab_menu_;
  if (selection.disabled.contains(command_id)) {
    return;
  }
  const auto items = ResolveMultiTabItems(selection.targets);
  if (items.size() < 2) {
    return;
  }

  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  switch (command_id) {
    case kMultiTabCopy: {
      std::string links;
      for (const auto& item : items) {
        if (item.url.is_valid()) {
          if (!links.empty()) {
            links += '\n';
          }
          links += TangentDisplayUrl(item.url);
        }
      }
      if (!links.empty()) {
        ui::ScopedClipboardWriter(ui::ClipboardBuffer::kCopyPaste)
            .WriteText(base::UTF8ToUTF16(links));
      }
      return;
    }
    case kMultiTabShare: {
      std::vector<GURL> urls;
      for (const auto& item : items) {
        if (IsShareable(item.url)) {
          urls.push_back(item.url);
        }
      }
      if (!urls.empty()) {
        // Let the context menu unwind before opening a second native menu.
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                           [](base::WeakPtr<TangentContextMenus> menu,
                              std::vector<GURL> urls) {
                             if (menu) {
                               ShowTabLinksSharePicker(menu->view_->GetWidget(),
                                                       std::move(urls));
                             }
                           },
                           weak_factory_.GetWeakPtr(), std::move(urls)));
      }
      return;
    }
    case kMultiTabMute:
      for (const auto& item : items) {
        if (item.live) {
          const auto live = service->Resolve(*item.live);
          if (live && live.contents->IsAudioMuted() != selection.mute &&
              !TangentContentEngine::ToggleMuted(live.contents)) {
            live.contents->SetAudioMuted(selection.mute);
          }
        }
      }
      view_->SyncTabsToAllWindows();
      return;
    case kMultiTabSplit:
      if (items.size() == 2 && !items[0].saved && !items[1].saved &&
          !items[0].in_split && !items[1].in_split) {
        service->CreateSplitWithTabs(view_->viewport_id(), *items[0].live,
                                     *items[1].live);
      }
      return;
    case kMultiTabDuplicate:
      for (const auto& item : items) {
        if (item.live) {
          const auto live = service->Resolve(*item.live);
          if (live) {
            const int index =
                live.host->tab_strip_model()->GetIndexOfWebContents(
                    live.contents);
            if (index != TabStripModel::kNoTab) {
              chrome::DuplicateTabAt(live.host, index);
            }
          }
        }
      }
      return;
    case kMultiTabFolder: {
      const auto space = service->FindSpace(selection.space_id);
      if (!space || space->ephemeral_owner) {
        return;
      }
      std::vector<TangentSavedTabBridge::FolderTab> rows;
      for (const auto& item : items) {
        if (item.in_split) {
          return;
        }
        if (item.saved) {
          rows.emplace_back(
              base::Uuid::ParseLowercase(item.saved->saved_id.value()));
        } else {
          rows.emplace_back(TangentSavedTabBridge::NewFolderTab{
              item.url, item.title,
              base::Uuid::ParseLowercase(item.live->tab_id.value())});
        }
      }
      view_->saved_tabs_->GroupTabsInNewFolder(space->profile_key,
                                               selection.space_id, rows);
      return;
    }
    case kMultiTabArchive: {
      const bool all_saved = std::ranges::all_of(
          items, [](const auto& item) { return item.saved.has_value(); });
      for (const auto& item : items) {
        if (!item.saved) {
          view_->HandleTabClosed(*item.live);
        } else if (selection.unload || !all_saved) {
          view_->saved_tabs_->Unload(*item.saved);
        } else {
          view_->saved_tabs_->Remove(*item.saved);
        }
      }
      return;
    }
    case kMultiTabArchiveBelow: {
      int bottom = TabStripModel::kNoTab;
      for (const auto& item : items) {
        if (!item.saved) {
          bottom = std::max(bottom, item.model_index);
        }
      }
      if (bottom == TabStripModel::kNoTab) {
        return;
      }
      std::vector<workspace::TabTarget> targets;
      for (const auto& target : selection.below) {
        const auto item = ResolveMultiTabItem(target);
        if (item && item->model_index > bottom) {
          targets.push_back(target);
        }
      }
      for (const auto& target : targets) {
        view_->HandleTabClosed(target);
      }
      return;
    }
  }
  const auto destination = selection.move_spaces.find(command_id);
  if (destination == selection.move_spaces.end() ||
      std::ranges::any_of(items,
                          [](const auto& item) { return item.in_split; })) {
    return;
  }
  service->MoveTabSelection(view_->viewport_id(), selection.space_id,
                            destination->second.id.value(), selection.targets);
}

TangentContextMenus::TangentContextMenus(TangentBrowserView& view)
    : view_(view) {}

TangentContextMenus::~TangentContextMenus() = default;

void TangentContextMenus::ExecuteTabCommand(workspace::TabTarget target,
                                            int command_id) {
  menu_target_tab_ = std::move(target);
  ExecuteCommand(command_id, /*event_flags=*/0);
}

void TangentContextMenus::ExecuteSavedCommand(workspace::SavedTarget target,
                                              int command_id) {
  menu_target_saved_ = std::move(target);
  ExecuteCommand(command_id, /*event_flags=*/0);
}

void TangentContextMenus::RunContextMenu(
    std::unique_ptr<ui::SimpleMenuModel> model,
    bool multi_tab) {
  space_menu_runner_.reset();
  space_menu_model_.reset();
  if (!multi_tab) {
    multi_tab_menu_.reset();
  }
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  const gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(view_->GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentContextMenus::ShowSpaceContextMenu(const std::string& space_id) {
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

  // Order. Each item appears only when the move can happen.
  TangentWorkspaceService* const service =
      TangentWorkspaceService::GetInstance();
  const bool can_move_left = service->SpaceMoveLeftAnchor(space_id).has_value();
  const bool can_move_right =
      service->SpaceMoveRightAnchor(space_id).has_value();
  if (can_move_left || can_move_right) {
    model->AddSeparator(ui::NORMAL_SEPARATOR);
    if (can_move_left) {
      model->AddItem(kSpaceMenuMoveLeft, u"Move Left");
    }
    if (can_move_right) {
      model->AddItem(kSpaceMenuMoveRight, u"Move Right");
    }
  }

  // Saved-tab folders: this menu is the saved section's context menu (the
  // space header's three-dots AND its right-click), so folder creation lives
  // here.
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuNewFolder, u"New Folder");

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuDelete, u"Delete Space");
  RunContextMenu(std::move(model));
}

void TangentContextMenus::ShowExtensionContextMenu(
    const std::string& extension_id) {
  Profile* profile = view_->DisplayedProfile();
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

void TangentContextMenus::ShowSavedFolderContextMenu(
    workspace::SavedTarget target) {
  if (view_->saved_tabs_->SavedSplitOf(target)) {
    ShowSavedSplitContextMenu(target);
    return;
  }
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

void TangentContextMenus::ShowSavedTabContextMenu(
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

void TangentContextMenus::ShowTabContextMenu(workspace::TabTarget command) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target) {
    return;
  }
  // A split tab (its sidebar tile, its indicator's right press, its pane's
  // split button) opens the split's own menu.
  if (ShowSplitContextMenu(command, target.host, target.contents)) {
    return;
  }
  const bool can_split = TangentWorkspaceService::GetInstance()->CanCreateSplit(
      view_->viewport_id(), command);
  menu_target_tab_ = std::move(command);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kTabMenuRename, u"Rename…");
  model->AddItem(kTabMenuCopyLink, u"Copy Link");
  if (can_split) {
    model->AddItem(kTabMenuOpenInSplit, u"Open in Split View");
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuClose, u"Close Tab");
  if (target.is_favorite) {
    model->AddSeparator(ui::NORMAL_SEPARATOR);
    model->AddItem(kTabMenuRemoveFavorite, u"Remove Favorite");
  }
  RunContextMenu(std::move(model));
}

bool TangentContextMenus::ShowSplitContextMenu(
    const workspace::TabTarget& command,
    Browser* host,
    content::WebContents* contents) {
  tabs::TabInterface* tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  const std::optional<split_tabs::SplitTabId> split =
      tab ? tab->GetSplit() : std::nullopt;
  TabStripModel* model = host ? host->tab_strip_model() : nullptr;
  split_tabs::SplitTabData* data =
      split && model ? model->GetSplitData(*split) : nullptr;
  if (!data) {
    return false;
  }
  const std::vector<tabs::TabInterface*> panes = data->ListTabs();
  if (panes.size() != 2) {
    return false;
  }
  menu_target_tab_ = command;
  menu_target_split_folder_ = view_->saved_tabs_->SavedSplitFolderOf(command);
  menu_split_stacked_ =
      data->visual_data()->split_layout() == split_tabs::SplitTabLayout::kStacked;
  auto menu = std::make_unique<ui::SimpleMenuModel>(this);
  menu->AddItem(kSplitMenuSeparate, u"Separate Tabs");
  menu->AddItem(kSplitMenuSwap, u"Swap Sides");
  // Only while the panes are uneven.
  if (std::abs(data->visual_data()->split_ratio() - 0.5) > 0.005) {
    menu->AddItem(kSplitMenuResetRatio, menu_split_stacked_
                                            ? u"Reset to Equal Heights"
                                            : u"Reset to Equal Widths");
  }
  menu->AddItem(kSplitMenuLayout, menu_split_stacked_ ? u"Place Side by Side"
                                                      : u"Stack Vertically");
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  if (menu_target_split_folder_) {
    menu->AddItem(kSplitMenuUnsave, u"Unsave Split");
    AddSavedSplitItems(*menu, *menu_target_split_folder_);
  } else {
    menu->AddItem(kSplitMenuSave, u"Save Split");
  }
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  for (size_t pane = 0; pane < panes.size(); ++pane) {
    content::WebContents* pane_contents = panes[pane]->GetContents();
    menu_target_split_panes_[pane] = TabTargetForContents(pane_contents);
    const int base = kSplitMenuPaneBase +
                     static_cast<int>(pane) * kSplitMenuPaneStride;
    auto submenu = std::make_unique<ui::SimpleMenuModel>(this);
    submenu->AddItem(base + kSplitPaneSeparate, u"Separate from Split");
    submenu->AddItem(base + kSplitPaneCopyLink, u"Copy Link");
    submenu->AddItem(base + kSplitPaneRename, u"Rename…");
    // A WebKit pane's links never reach Chromium's navigation path, so the
    // toggle could not keep its word there.
    if (!TangentContentEngine::IsCarrier(pane_contents)) {
      submenu->AddCheckItem(base + kSplitPaneLinksInOtherPane,
                            u"Open Links in Other Pane");
    }
    submenu->AddSeparator(ui::NORMAL_SEPARATOR);
    submenu->AddItem(base + kSplitPaneClose, u"Close Tab");
    split_pane_menu_models_[pane] = std::move(submenu);
    // Each submenu is titled with its tab.
    const std::u16string custom = TangentTabId::CustomTitle(pane_contents);
    std::u16string title = custom.empty() ? pane_contents->GetTitle() : custom;
    if (title.empty()) {
      title = base::UTF8ToUTF16(
          TangentDisplayUrl(pane_contents->GetVisibleURL()));
    }
    menu->AddSubMenu(pane == 0 ? kSplitMenuPane0 : kSplitMenuPane1, title,
                     split_pane_menu_models_[pane].get());
  }
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  menu->AddItem(kSplitMenuCopyBothLinks, u"Copy Both Links");
  menu->AddItem(kSplitMenuCloseBoth, u"Close Both Tabs");
  RunContextMenu(std::move(menu));
  return true;
}

void TangentContextMenus::ShowSavedSplitContextMenu(
    const workspace::SavedTarget& folder) {
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      view_->saved_tabs_->SavedSplitOf(folder);
  if (!split) {
    return;
  }
  // Loaded: the live split's menu, which knows it is saved.
  const workspace::TabTarget first{
      folder.profile_key,
      workspace::TabId(split->panes[0].tab_id.AsLowercaseString())};
  if (!view_->saved_tabs_->LoadedSavedSplitPanes(first).empty()) {
    const auto live = TangentWorkspaceService::GetInstance()->Resolve(first);
    if (live && ShowSplitContextMenu(first, live.host, live.contents)) {
      return;
    }
  }
  menu_target_tab_.reset();
  menu_target_split_panes_ = {};
  menu_target_split_folder_ = folder;
  menu_split_stacked_ = split->layout == SavedSplitLayout::kStacked;
  auto menu = std::make_unique<ui::SimpleMenuModel>(this);
  menu->AddItem(kSplitMenuOpen, u"Open Split");
  menu->AddItem(kSplitMenuSeparate, u"Separate Tabs");
  menu->AddItem(kSplitMenuLayout, menu_split_stacked_ ? u"Place Side by Side"
                                                      : u"Stack Vertically");
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  menu->AddItem(kSplitMenuUnsave, u"Unsave Split");
  AddSavedSplitItems(*menu, folder);
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  menu->AddItem(kSplitMenuCopyBothLinks, u"Copy Both Links");
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  menu->AddItem(kSplitMenuRemove, u"Remove Split");
  RunContextMenu(std::move(menu));
}

void TangentContextMenus::AddSavedSplitItems(
    ui::SimpleMenuModel& menu,
    const workspace::SavedTarget& folder) {
  menu.AddItem(kSplitMenuRename, u"Rename Split…");
  menu.AddItem(kSplitMenuChangeIcon, u"Change Icon…");
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      view_->saved_tabs_->SavedSplitOf(folder);
  if (split && (!split->title.empty() || !split->icon.empty())) {
    menu.AddItem(kSplitMenuResetNameIcon, u"Reset Name and Icon");
  }
}

std::u16string TangentContextMenus::SplitLinks() const {
  std::array<std::string, 2> links;
  if (menu_target_split_panes_[0] && menu_target_split_panes_[1]) {
    for (size_t pane = 0; pane < links.size(); ++pane) {
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_split_panes_[pane]);
      if (!resolved) {
        return std::u16string();
      }
      links[pane] = TangentDisplayUrl(resolved.contents->GetVisibleURL());
    }
  } else if (menu_target_split_folder_) {
    const std::optional<TangentSavedTabBridge::SavedSplit> split =
        view_->saved_tabs_->SavedSplitOf(*menu_target_split_folder_);
    if (!split) {
      return std::u16string();
    }
    for (size_t pane = 0; pane < links.size(); ++pane) {
      links[pane] = TangentDisplayUrl(split->panes[pane].url);
    }
  } else {
    return std::u16string();
  }
  return base::UTF8ToUTF16(links[0] + "\n" + links[1]);
}

void TangentContextMenus::ExecuteSplitPaneCommand(int pane, int item) {
  if (pane < 0 || pane > 1 || !menu_target_split_panes_[pane]) {
    return;
  }
  const workspace::TabTarget& target = *menu_target_split_panes_[pane];
  // Re-resolved: the pane may have closed while the menu was up.
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  switch (item) {
    case kSplitPaneSeparate:
      // The gateway keeps this pane's tab shown as the split dissolves (a
      // saved split's folder separates with it).
      view_->HandleSplitClose(target);
      return;
    case kSplitPaneLinksInOtherPane:
      SetOpensLinksInOtherPane(resolved.contents,
                               !OpensLinksInOtherPane(resolved.contents));
      return;
    case kSplitPaneCopyLink: {
      ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
      writer.WriteText(base::UTF8ToUTF16(
          TangentDisplayUrl(resolved.contents->GetVisibleURL())));
      return;
    }
    case kSplitPaneRename:
      BeginTabRenameGpuiMac(view_->gpui_handle_, target.tab_id.value(),
                            target.profile_key.value());
      return;
    case kSplitPaneClose:
      view_->HandleTabClosed(target);
      return;
  }
}

void TangentContextMenus::ShowDevToolsDockMenu(int pane, std::string side) {
  if (!view_->devtools_dock_presenter() ||
      !view_->devtools_dock_presenter()->BoundFrontendContents(pane)) {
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

bool TangentContextMenus::IsCommandIdChecked(int command_id) const {
  if (command_id >= kSplitMenuPaneBase &&
      command_id < kSplitMenuPaneBase + 2 * kSplitMenuPaneStride &&
      (command_id - kSplitMenuPaneBase) % kSplitMenuPaneStride ==
          kSplitPaneLinksInOtherPane) {
    const auto& pane =
        menu_target_split_panes_[(command_id - kSplitMenuPaneBase) /
                                 kSplitMenuPaneStride];
    const auto resolved =
        pane ? TangentWorkspaceService::GetInstance()->Resolve(*pane)
             : TangentWorkspaceService::ResolvedTabTarget();
    return resolved && OpensLinksInOtherPane(resolved.contents);
  }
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

bool TangentContextMenus::IsCommandIdEnabled(int command_id) const {
  if (multi_tab_menu_ && command_id >= kMultiTabCopy) {
    return !multi_tab_menu_->disabled.contains(command_id);
  }
  if (command_id == kExtensionMenuTogglePin) {
    Profile* profile = menu_target_extension_profile_.get();
    ToolbarActionsModel* model =
        profile ? ToolbarActionsModel::Get(profile) : nullptr;
    return model && model->HasAction(menu_target_extension_id_) &&
           !model->IsActionForcePinned(menu_target_extension_id_);
  }
  return true;
}

void TangentContextMenus::ExecuteCommand(int command_id, int event_flags) {
  if (multi_tab_menu_ && command_id >= kMultiTabCopy) {
    ExecuteMultiTabCommand(command_id);
    return;
  }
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
          view_->gpui_handle_,
          static_cast<uint32_t>(command_id - kDevToolsMenuDockRight));
      return;
    case kDevToolsMenuClose: {
      content::WebContents* frontend =
          view_->devtools_dock_presenter()
              ? view_->devtools_dock_presenter()->BoundFrontendContents(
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
      content::WebContents* contents = view_->EffectiveActiveWebContents();
      if (extension && contents && contents->GetBrowserContext() == profile &&
          extensions::OptionsPageInfo::HasOptionsPage(extension)) {
        extensions::ExtensionTabUtil::OpenOptionsPageFromWebContents(extension,
                                                                     contents);
      }
      return;
    }
    case kExtensionMenuManage: {
      Profile* profile = menu_target_extension_profile_.get();
      Browser* owner = view_->EffectiveCommandBrowser();
      if (profile && owner && owner->GetProfile() == profile) {
        chrome::ShowExtensions(owner, menu_target_extension_id_);
      }
      return;
    }
    case kExtensionMenuRemove: {
      const extensions::Extension* extension = menu_extension();
      if (extension && view_->GetWidget()) {
        TangentExtensionUninstallHelper::Begin(
            menu_target_extension_profile_.get(),
            view_->GetWidget()->GetNativeWindow(), extension);
      }
      return;
    }
    case kSavedMenuRename: {
      if (!menu_target_saved_ ||
          menu_target_saved_->space_id.value() != view_->ActiveSpaceIdString()) {
        return;
      }
      const auto resolved =
          TangentWorkspaceService::GetInstance()->Resolve(*menu_target_saved_);
      if (!resolved) {
        return;
      }
      if (resolved.node->is_folder()) {
        BeginSavedFolderRenameGpuiMac(
            view_->gpui_handle_, menu_target_saved_->saved_id.value(),
            menu_target_saved_->profile_key.value(),
            menu_target_saved_->space_id.value());
      } else if (resolved.node->is_url()) {
        BeginSavedTabRenameGpuiMac(
            view_->gpui_handle_, menu_target_saved_->saved_id.value(),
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
          view_->gpui_handle_, menu_target_saved_->saved_id.value(),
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
      // Tangent asks first, in its own alert; only its Delete comes back, as
      // saved_folder_delete_confirmed.
      if (!menu_target_saved_ ||
          !TangentWorkspaceService::GetInstance()->Resolve(
              *menu_target_saved_)) {
        return;
      }
      ConfirmSavedFolderDeleteGpuiMac(
          view_->gpui_handle_, menu_target_saved_->saved_id.value(),
          menu_target_saved_->profile_key.value(),
          menu_target_saved_->space_id.value());
      return;
    case kTabMenuRename: {
      const auto target = resolve_menu_tab();
      if (target) {
        BeginTabRenameGpuiMac(
            view_->gpui_handle_, menu_target_tab_->tab_id.value(),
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
        view_->HandleTabClosed(*menu_target_tab_);
      }
      return;
    case kTabMenuOpenInSplit:
      // The gateway re-validates against the state when the command runs.
      if (menu_target_tab_) {
        view_->HandleSplitCreate(*menu_target_tab_);
      }
      return;
    case kSplitMenuSeparate:
      // A saved split's separates its folder (HandleSplitClose routes a
      // loaded one there too); an unloaded one has no live split.
      if (menu_target_tab_ && resolve_menu_tab()) {
        view_->HandleSplitClose(*menu_target_tab_);
      } else if (!menu_target_tab_ && menu_target_split_folder_) {
        view_->saved_tabs_->SeparateSplit(*menu_target_split_folder_);
      }
      return;
    case kSplitMenuLayout: {
      const workspace::SplitLayout layout =
          menu_split_stacked_ ? workspace::SplitLayout::kSideBySide
                              : workspace::SplitLayout::kStacked;
      if (menu_target_tab_ && resolve_menu_tab()) {
        view_->HandleSplitSetLayout(*menu_target_tab_, layout);
      } else if (!menu_target_tab_ && menu_target_split_folder_) {
        view_->saved_tabs_->SetSplitLayout(*menu_target_split_folder_, layout);
      }
      return;
    }
    case kSplitMenuSave:
      if (menu_target_tab_ && resolve_menu_tab()) {
        view_->saved_tabs_->SaveSplit(*menu_target_tab_, std::nullopt);
      }
      return;
    case kSplitMenuUnsave:
      if (menu_target_split_folder_) {
        view_->saved_tabs_->UnsaveSplit(*menu_target_split_folder_);
      }
      return;
    case kSplitMenuRename:
      // The inline rename edits the tile in this window's sidebar.
      if (menu_target_split_folder_ &&
          menu_target_split_folder_->space_id.value() ==
              view_->ActiveSpaceIdString() &&
          view_->saved_tabs_->SavedSplitOf(*menu_target_split_folder_)) {
        BeginSavedFolderRenameGpuiMac(
            view_->gpui_handle_, menu_target_split_folder_->saved_id.value(),
            menu_target_split_folder_->profile_key.value(),
            menu_target_split_folder_->space_id.value());
      }
      return;
    case kSplitMenuChangeIcon:
      if (menu_target_split_folder_ &&
          view_->saved_tabs_->SavedSplitOf(*menu_target_split_folder_)) {
        BeginSavedFolderIconPickerGpuiMac(
            view_->gpui_handle_, menu_target_split_folder_->saved_id.value(),
            menu_target_split_folder_->profile_key.value(),
            menu_target_split_folder_->space_id.value());
      }
      return;
    case kSplitMenuResetNameIcon:
      if (menu_target_split_folder_) {
        view_->saved_tabs_->ResetSplitNameAndIcon(*menu_target_split_folder_);
      }
      return;
    case kSplitMenuCopyBothLinks: {
      const std::u16string links = SplitLinks();
      if (!links.empty()) {
        ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
        writer.WriteText(links);
      }
      return;
    }
    case kSplitMenuOpen:
      if (menu_target_split_folder_) {
        view_->saved_tabs_->Activate(*menu_target_split_folder_);
      }
      return;
    case kSplitMenuRemove:
      if (menu_target_split_folder_) {
        view_->saved_tabs_->RemoveSplit(*menu_target_split_folder_);
      }
      return;
    case kSplitMenuSwap:
      if (menu_target_tab_ && resolve_menu_tab()) {
        view_->HandleSplitSwap(*menu_target_tab_);
      }
      return;
    case kSplitMenuResetRatio:
      if (menu_target_tab_ && resolve_menu_tab()) {
        view_->HandleSplitRatioCommitted(*menu_target_tab_, 0.5);
      }
      return;
    case kSplitMenuCloseBoth:
      // Each close re-resolves its own pane; the trailing one first, so the
      // leading tab's close never reorders what the second names.
      for (int pane = 1; pane >= 0; --pane) {
        if (menu_target_split_panes_[pane] &&
            TangentWorkspaceService::GetInstance()->Resolve(
                *menu_target_split_panes_[pane])) {
          view_->HandleTabClosed(*menu_target_split_panes_[pane]);
        }
      }
      return;
    case kSplitMenuPane0:
    case kSplitMenuPane1:
      return;  // Parents of the pane submenus; no direct action.
    case kTabMenuRemoveFavorite: {
      const auto target = resolve_menu_tab();
      if (target && target.is_favorite) {
        view_->HandleTabFavoriteSet(*menu_target_tab_, /*favorite=*/false);
      }
      return;
    }
    case kSpaceMenuRename:
      // Start the GPUI inline rename editor for this space. GPUI replies with
      // {"type":"space_renamed", space_id, name} on commit; key routing
      // follows keyboard_claim_changed.
      BeginSpaceRenameGpuiMac(view_->gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuChangeIcon:
      BeginSpaceIconPickerGpuiMac(view_->gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuAppearance:
      OpenThemePickerGpuiMac(view_->gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuNewProfile:
      view_->profile_sheet_rebind_space_id_ = menu_target_space_id_;
      WindowOpenProfileCreationGpuiMac(view_->gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuMoveLeft:
    case kSpaceMenuMoveRight: {
      // Re-read the anchor: the order may have changed while the menu was up.
      TangentWorkspaceService* const service =
          TangentWorkspaceService::GetInstance();
      const auto anchor =
          command_id == kSpaceMenuMoveLeft
              ? service->SpaceMoveLeftAnchor(menu_target_space_id_)
              : service->SpaceMoveRightAnchor(menu_target_space_id_);
      if (anchor) {
        service->ReorderSpaceBefore(
            menu_target_space_id_,
            anchor->before ? std::optional<std::string>(anchor->before->value())
                           : std::nullopt);
      }
      return;
    }
    case kSpaceMenuNewFolder:
      view_->saved_tabs_->CreateFolder(menu_target_space_profile_key_,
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
              view_->weak_factory_.GetWeakPtr()));
      return;
    }
    case kSpaceMenuChangeProfile:
      return;  // Parent of the submenu; no direct action.
    default: {
      if (command_id >= kSplitMenuPaneBase &&
          command_id < kSplitMenuPaneBase + 2 * kSplitMenuPaneStride) {
        const int offset = command_id - kSplitMenuPaneBase;
        ExecuteSplitPaneCommand(offset / kSplitMenuPaneStride,
                                offset % kSplitMenuPaneStride);
        return;
      }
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

}  // namespace tangent
