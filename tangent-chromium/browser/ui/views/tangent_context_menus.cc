// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_context_menus.h"

#include <algorithm>
#include <cmath>
#include <set>

#include "chrome/browser/ui/browser_commands.h"
#include "base/strings/string_util.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "content/public/browser/host_zoom_map.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "ui/base/accelerators/accelerator.h"
#include "ui/base/models/image_model.h"
#include "ui/gfx/text_elider.h"
#include "tangent/browser/tabs/split_link_routing.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/webkit/tangent_content_engine.h"

namespace tangent {

using browser_view_internal::DevToolsDockSideIndex;
using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::TangentExtensionUninstallHelper;
using browser_view_internal::TangentNavigationUrl;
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
using browser_view_internal::kSavedFolderMenuCopyAllLinks;
using browser_view_internal::kSavedFolderMenuDelete;
using browser_view_internal::kSavedFolderMenuDeleteWithContents;
using browser_view_internal::kSavedFolderMenuDuplicate;
using browser_view_internal::kSavedFolderMenuMove;
using browser_view_internal::kSavedFolderMenuNewNestedFolder;
using browser_view_internal::kSavedFolderMenuSetIcon;
using browser_view_internal::kSavedFolderMenuShare;
using browser_view_internal::kSavedFolderMenuTurnIntoSpace;
using browser_view_internal::kSavedMenuAddToFavorites;
using browser_view_internal::kSavedMenuCopyLink;
using browser_view_internal::kSavedMenuCustomize;
using browser_view_internal::kSavedMenuShareAirDrop;
using browser_view_internal::kSavedMenuShareMail;
using browser_view_internal::kSavedMenuShareMessages;
using browser_view_internal::kSavedMenuDuplicate;
using browser_view_internal::kSavedMenuEditPinned;
using browser_view_internal::kSavedMenuEditUrl;
using browser_view_internal::kSavedMenuMove;
using browser_view_internal::kSavedMenuOpenInSplit;
using browser_view_internal::kSavedMenuRemove;
using browser_view_internal::kSavedMenuRemoveFavorite;
using browser_view_internal::kSavedMenuRename;
using browser_view_internal::kSavedMenuResetUrl;
using browser_view_internal::kSavedMenuShare;
using browser_view_internal::kSavedMenuToggleMute;
using browser_view_internal::kSavedMenuUnload;
using browser_view_internal::kSavedMenuUpdateUrlToCurrent;
using browser_view_internal::kSingleMoveSpaceBase;
using browser_view_internal::kSpaceMenuAppearance;
using browser_view_internal::kSpaceMenuChangeIcon;
using browser_view_internal::kSpaceMenuChangeProfile;
using browser_view_internal::kSpaceMenuDelete;
using browser_view_internal::kSpaceMenuExport;
using browser_view_internal::kSpaceMenuExportBase;
using browser_view_internal::kSpaceMenuManageSpaces;
using browser_view_internal::kSpaceMenuMoveLeft;
using browser_view_internal::kSpaceMenuMoveRight;
using browser_view_internal::kSpaceMenuNewFolder;
using browser_view_internal::kSpaceMenuNewProfile;
using browser_view_internal::kSpaceMenuProfileBase;
using browser_view_internal::kSpaceMenuRename;
using browser_view_internal::kSpaceMenuShare;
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
using browser_view_internal::kTabMenuArchiveBelow;
using browser_view_internal::kTabMenuClose;
using browser_view_internal::kTabMenuCopyLink;
using browser_view_internal::kTabMenuDuplicate;
using browser_view_internal::kTabMenuMove;
using browser_view_internal::kTabMenuOpenInSplit;
using browser_view_internal::kTabMenuRemoveFavorite;
using browser_view_internal::kTabMenuRename;
using browser_view_internal::kTabMenuShare;
using browser_view_internal::kTabMenuToggleMute;

namespace {

constexpr int kHistoryBase = 9000;
constexpr int kHistoryLimit = 10;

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

struct ShareItem {
  int command;
  LinkShareService service;
  const char16_t* label;
};
constexpr ShareItem kShareItems[] = {
    {kSavedMenuShareMail, LinkShareService::kMail, u"Mail"},
    {kSavedMenuShareMessages, LinkShareService::kMessages, u"Messages"},
    {kSavedMenuShareAirDrop, LinkShareService::kAirDrop, u"AirDrop"},
};

// Re-resolve after native menus and sheets. A removed or rebound row never
// authorizes an operation on the tab that used to back it.
GURL SavedPageUrl(const workspace::SavedTarget& target,
                  const std::optional<workspace::TabTarget>& live) {
  auto* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.node->is_url()) {
    return {};
  }
  if (live) {
    const auto row = resolved.bridge->RowForSavedId(
        base::Uuid::ParseLowercase(target.space_id.value()),
        base::Uuid::ParseLowercase(target.saved_id.value()));
    if (!row || live->profile_key != target.profile_key ||
        row->tab_id != base::Uuid::ParseLowercase(live->tab_id.value())) {
      return {};
    }
    if (const auto tab = service->Resolve(*live)) {
      return tab.contents->GetVisibleURL();
    }
  }
  return resolved.node->url();
}

// A saved row can be unloaded, in a folder, or owned by the profile-wide
// Favorites host. Leave both sources and their display claims untouched.
// The presentation transaction owns creation and rollback of both Today tabs.
void PresentSplitCopies(const std::string& viewport_id,
                        const workspace::ProfileKey& profile,
                        const GURL& first,
                        const GURL& second) {
  workspace::SavedSplitPresentation split;
  for (const GURL* url : {&first, &second}) {
    split.panes.push_back(
        {workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString()),
         url->spec()});
  }
  split.active_pane = 1;
  TangentWorkspaceService::GetInstance()->PresentSavedSplit(
      viewport_id, profile, std::move(split));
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
  bool favorite = false;
  bool in_split = false;
  bool audible = false;
  bool muted = false;
};

std::optional<TangentContextMenus::MultiTabItem>
TangentContextMenus::ResolveMultiTabItem(const std::string& space,
                                         const TabMenuTarget& target) const {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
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
    if (!row || !row->tab_id.is_valid()) {
      return std::nullopt;
    }
    item.favorite = row->is_favorite;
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
    if (!live || live.is_favorite != item.favorite ||
        (!item.favorite && live.space_id != space_record->id) ||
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
    const std::string& space,
    const std::vector<TabMenuTarget>& targets) const {
  std::vector<MultiTabItem> items;
  std::set<TabMenuTarget> seen;
  if (view_->ActiveSpaceIdString() != space) {
    return items;
  }
  for (const auto& target : targets) {
    auto item = ResolveMultiTabItem(space, target);
    if (!item || !seen.insert(target).second) {
      return {};
    }
    items.push_back(std::move(*item));
  }
  return items;
}

bool TangentContextMenus::CanOpenSelectedSplit(
    const std::vector<MultiTabItem>& items) const {
  if (items.size() != 2 || items[0].in_split || items[1].in_split) {
    return false;
  }
  if (items[0].saved || items[1].saved) {
    return items[0].url.SchemeIsHTTPOrHTTPS() &&
           items[1].url.SchemeIsHTTPOrHTTPS();
  }
  return TangentWorkspaceService::GetInstance()->CanCreateSplitWithTabs(
      view_->viewport_id(), *items[0].live, *items[1].live);
}

void TangentContextMenus::OpenSidebarSplit(
    const std::string& space_id,
    const std::vector<TabMenuTarget>& targets) {
  const auto items = ResolveMultiTabItems(space_id, targets);
  if (!CanOpenSelectedSplit(items)) {
    return;
  }
  auto* service = TangentWorkspaceService::GetInstance();
  if (!items[0].saved && !items[1].saved) {
    service->CreateSplitWithTabs(view_->viewport_id(), *items[0].live,
                                 *items[1].live);
    return;
  }

  // Capture the gesture, independent of any subsequent menu or selection.
  service->EnsureSpaceHost(
      space_id,
      base::BindOnce(
          [](base::WeakPtr<TangentContextMenus> menu, std::string space,
             std::vector<TabMenuTarget> targets, workspace::ProfileKey profile,
             workspace::Status status) {
            if (!menu || status != workspace::Status::kOk) {
              return;
            }
            const auto pair = menu->ResolveMultiTabItems(space, targets);
            if (menu->CanOpenSelectedSplit(pair)) {
              PresentSplitCopies(menu->view_->viewport_id(), profile,
                                 pair[0].url, pair[1].url);
            }
          },
          GetWeakPtr(), space_id, targets,
          (items[0].saved ? items[0].saved : items[1].saved)->profile_key));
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
  if (auto model = BuildMultiTabMenu(std::move(space_id), std::move(targets),
                                     std::move(below))) {
    RunContextMenu(std::move(model), /*multi_tab=*/true);
  }
}

std::unique_ptr<ui::SimpleMenuModel> TangentContextMenus::BuildMultiTabMenu(
    std::string space_id,
    std::vector<TabMenuTarget> targets,
    std::vector<workspace::TabTarget> below) {
  multi_tab_menu_ = std::make_unique<MultiTabMenu>();
  auto& selection = *multi_tab_menu_;
  selection.space_id = std::move(space_id);
  selection.targets = std::move(targets);
  selection.below = std::move(below);
  const auto items = ResolveMultiTabItems(selection.space_id, selection.targets);
  if (items.size() < 2) {
    return nullptr;
  }

  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto space = service->FindSpace(selection.space_id);
  if (!space) {
    return nullptr;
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
  // Space-local archive, folder and move commands cannot operate on the
  // Favorites host. Offer only operations that leave the sources untouched.
  if (std::ranges::any_of(items, &MultiTabItem::favorite)) {
    add(kMultiTabSplit, u"Open in Split View", CanOpenSelectedSplit(items));
    return model;
  }
  // Custom icons belong to folders and splits, not individual URL rows.
  add(kMultiTabIcon, u"Change Icon…", false);
  const bool has_audio = std::ranges::any_of(
      items, [](const auto& item) { return item.muted || item.audible; });
  selection.mute = !std::ranges::all_of(
      items, [](const auto& item) { return !item.live || item.muted; });
  add(kMultiTabMute, selection.mute ? u"Mute" : u"Unmute", has_audio);
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  add(kMultiTabSplit, u"Open in Split View", CanOpenSelectedSplit(items));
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
        return ResolveMultiTabItem(selection.space_id, target).has_value();
      }));
  return model;
}

void TangentContextMenus::ExecuteMultiTabCommand(int command_id) {
  auto& selection = *multi_tab_menu_;
  if (selection.disabled.contains(command_id)) {
    return;
  }
  const auto items = ResolveMultiTabItems(selection.space_id, selection.targets);
  if (items.size() < 2) {
    return;
  }

  if (std::ranges::any_of(items, &MultiTabItem::favorite) &&
      command_id != kMultiTabCopy && command_id != kMultiTabShare &&
      command_id != kMultiTabSplit) {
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
      OpenSidebarSplit(selection.space_id, selection.targets);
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
        const auto item = ResolveMultiTabItem(selection.space_id, target);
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
  if (BuildSavedTabMenu(target) && IsCommandIdEnabled(command_id)) {
    ExecuteCommand(command_id, /*event_flags=*/0);
  } else if (const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
             resolved && resolved.node->is_folder()) {
    menu_target_saved_ = std::move(target);
    menu_saved_is_favorite_ = false;
    ExecuteCommand(command_id, /*event_flags=*/0);
  }
}

std::unique_ptr<ui::SimpleMenuModel> TangentContextMenus::BuildBackHistory(
    const base::DictValue& event) {
  history_actions_.clear();
  auto* contents = view_->NavTargetContents(event);
  if (!contents || TangentContentEngine::IsCarrier(contents)) {
    return nullptr;
  }
  auto& controller = contents->GetController();
  auto* current = controller.GetLastCommittedEntry();
  if (!current || !controller.CanGoBack()) {
    return nullptr;
  }
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  menu_disabled_commands_.clear();
  const int index = controller.GetLastCommittedEntryIndex();
  for (int i = index - 1; i >= 0 && i >= index - kHistoryLimit; --i) {
    auto* entry = controller.GetEntryAtIndex(i);
    if (!entry) {
      continue;
    }
    const int command = kHistoryBase + static_cast<int>(history_actions_.size());
    const auto title = gfx::ElideText(entry->GetTitleForDisplay(),
                                      gfx::FontList(), 224, gfx::ELIDE_TAIL);
    const auto& favicon = entry->GetFavicon();
    if (favicon.valid && !favicon.image.IsEmpty()) {
      model->AddItemWithIcon(command, title, ui::ImageModel::FromImage(favicon.image));
    } else {
      model->AddItem(command, title);
    }
    // A menu can outlive the tab, a split, or the navigation that opened
    // it. Never apply an old offset to a new document or another pane.
    history_actions_.push_back(base::BindOnce(
        [](base::WeakPtr<TangentBrowserView> view, base::DictValue event,
           base::WeakPtr<content::WebContents> page, int origin, int i, int id) {
          if (!view || !page || view->NavTargetContents(event) != page.get()) {
            return;
          }
          auto& history = page->GetController();
          const auto* current = history.GetLastCommittedEntry();
          if (!current || current->GetUniqueID() != origin ||
              i >= history.GetLastCommittedEntryIndex()) {
            return;
          }
          const auto* chosen = history.GetEntryAtIndex(i);
          if (chosen && chosen->GetUniqueID() == id) {
            history.GoToIndex(i);
          }
        }, view_->weak_factory_.GetWeakPtr(), event.Clone(),
        contents->GetWeakPtr(), current->GetUniqueID(), i, entry->GetUniqueID()));
  }
  return model;
}

void TangentContextMenus::ShowBackHistory(base::DictValue event) {
  auto model = BuildBackHistory(event);
  if (model && model->GetItemCount()) {
    RunContextMenu(std::move(model), false, event.FindBool("sidebar").value_or(false));
  }
}

void TangentContextMenus::RunContextMenu(
    std::unique_ptr<ui::SimpleMenuModel> model,
    bool multi_tab,
    std::optional<bool> history_sidebar) {
  if (!history_sidebar) {
    history_actions_.clear();
  }
  space_menu_runner_.reset();
  space_menu_model_.reset();
  if (!multi_tab) {
    multi_tab_menu_.reset();
  }
  menu_command_executed_ = false;
  view_->PrepareForNativeContextMenu();
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU,
      base::BindRepeating(
          [](base::WeakPtr<TangentContextMenus> self) {
            if (!self) {
              return;
            }
            const bool executed = self->menu_command_executed_;
            self->view_->OnNativeContextMenuClosed(executed);
          },
          GetWeakPtr()));
  gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  if (history_sidebar) {
    // Hang below the held arrow. Tuck the compact layout into the sidebar.
    const auto bounds = view_->GetBoundsInScreen();
    cursor.set_x(std::clamp(cursor.x() - (*history_sidebar ? 144 : 92),
                            bounds.x() + 8,
                            std::max(bounds.x() + 8, bounds.right() - 282)));
    cursor.Offset(0, 18);
  }
  space_menu_runner_->RunMenuAt(view_->GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentContextMenus::ShowDownloadMenu(
    TangentDownloadsController::FileMenu menu) {
  using Action = TangentDownloadsController::FileAction;
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  auto add = [&](Action action, const std::u16string& label) {
    model->AddItem(static_cast<int>(action), label);
  };
  menu_disabled_commands_.clear();
  const bool file = !menu.copy_label.empty();
  if (file) {
    add(Action::kCopy, menu.copy_label);
    model->AddSeparator(ui::NORMAL_SEPARATOR);
    if (menu.messages) {
      add(Action::kMessages, u"Send via iMessage");
    }
    if (menu.air_drop) {
      add(Action::kAirDrop, u"AirDrop");
    }
    if (menu.messages || menu.air_drop) {
      model->AddSeparator(ui::NORMAL_SEPARATOR);
    }
    add(Action::kOpen, menu.open_label);
    add(Action::kReveal, u"Show in Finder");
    model->AddSeparator(ui::NORMAL_SEPARATOR);
  }
  add(Action::kHide, u"Hide from Tangent");
  if (file) {
    add(Action::kTrash, u"Move to Trash");
  }
  download_action_ = std::move(menu.execute);
  RunContextMenu(std::move(model));
}

void TangentContextMenus::ShowSpaceContextMenu(const std::string& space_id) {
  TangentWorkspaceService* const service =
      TangentWorkspaceService::GetInstance();
  const std::optional<workspace::SpaceRecord> space =
      service->FindSpace(space_id);
  if (!space) {
    return;
  }
  menu_target_space_id_ = space_id;
  menu_target_space_profile_key_ = space->profile_key;
  menu_profile_targets_.clear();
  menu_export_space_targets_.clear();
  menu_disabled_commands_.clear();
  menu_move_kind_ = MoveMenuKind::kNone;

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSpaceMenuChangeIcon, u"Change Space Icon…");
  model->AddItem(kSpaceMenuRename, u"Rename Space…");
  model->AddItem(kSpaceMenuAppearance, u"Edit Theme Color…");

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
  model->AddSubMenu(kSpaceMenuChangeProfile, u"Set Profile",
                    space_profile_menu_model_.get());

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuNewFolder, u"New Folder");

  // Share Space + Export "<Name>" into Folder ▸ (other same-profile spaces).
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuShare, u"Share Space…");
  auto export_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  for (const auto& destination : service->CatalogSnapshot().spaces) {
    if (destination.id == space->id || destination.ephemeral_owner ||
        destination.profile_key != space->profile_key) {
      continue;
    }
    const int cmd = kSpaceMenuExportBase +
                    static_cast<int>(menu_export_space_targets_.size());
    menu_export_space_targets_.emplace(cmd, destination);
    export_submenu->AddItem(cmd, base::UTF8ToUTF16(destination.name));
  }
  space_export_menu_model_ = std::move(export_submenu);
  const std::u16string export_label =
      u"Export \u201C" + base::UTF8ToUTF16(space->name) +
      u"\u201D into Folder";
  model->AddSubMenu(kSpaceMenuExport, export_label,
                    space_export_menu_model_.get());
  if (menu_export_space_targets_.empty()) {
    menu_disabled_commands_.insert(kSpaceMenuExport);
  }

  // Order + Manage Spaces…
  const bool can_move_left = service->SpaceMoveLeftAnchor(space_id).has_value();
  const bool can_move_right =
      service->SpaceMoveRightAnchor(space_id).has_value();
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  if (can_move_left) {
    model->AddItem(kSpaceMenuMoveLeft, u"Move Left");
  }
  if (can_move_right) {
    model->AddItem(kSpaceMenuMoveRight, u"Move Right");
  }
  model->AddItem(kSpaceMenuManageSpaces, u"Manage Spaces…");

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
  TangentWorkspaceService* const service =
      TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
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
  menu_disabled_commands_.clear();
  menu_move_space_targets_.clear();
  menu_move_kind_ = MoveMenuKind::kSavedFolder;

  const auto folder_urls =
      resolved.bridge->CollectFolderUrls(space_id, folder_uuid);
  const bool has_shareable = std::ranges::any_of(folder_urls, IsShareable);
  const bool has_urls = !folder_urls.empty();

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedFolderMenuShare, u"Share Folder…");
  if (!has_shareable) {
    menu_disabled_commands_.insert(kSavedFolderMenuShare);
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuNewNestedFolder, u"New Nested Folder…");
  const std::u16string folder_name =
      info->title.empty() ? u"Folder" : info->title;
  model->AddItem(kSavedFolderMenuTurnIntoSpace,
                 u"Turn \u201C" + folder_name + u"\u201D into Space");
  model->AddItem(kSavedFolderMenuCopyAllLinks, u"Copy All Links");
  if (!has_urls) {
    menu_disabled_commands_.insert(kSavedFolderMenuCopyAllLinks);
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuSetIcon, u"Change Icon…");
  model->AddItem(kSavedMenuRename, u"Rename…");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuDuplicate, u"Duplicate");

  auto move_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  const auto source_space = service->FindSpace(menu_target_saved_->space_id.value());
  if (source_space) {
    for (const auto& dest : service->CatalogSnapshot().spaces) {
      if (dest.id == source_space->id || dest.ephemeral_owner ||
          dest.profile_key != source_space->profile_key) {
        continue;
      }
      const int cmd = kSingleMoveSpaceBase +
                      static_cast<int>(menu_move_space_targets_.size());
      menu_move_space_targets_.emplace(cmd, dest);
      move_submenu->AddItem(cmd, base::UTF8ToUTF16(dest.name));
    }
  }
  aux_move_menu_model_ = std::move(move_submenu);
  model->AddSubMenu(kSavedFolderMenuMove, u"Move to",
                    aux_move_menu_model_.get());
  if (menu_move_space_targets_.empty()) {
    menu_disabled_commands_.insert(kSavedFolderMenuMove);
  }

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  if (info->descendant_count > 0) {
    model->AddItem(kSavedFolderMenuDelete, u"Delete Folder (Keep Items)");
    std::u16string destructive = u"Delete Folder and ";
    destructive.append(base::NumberToString16(info->descendant_count));
    destructive.append(info->descendant_count == 1 ? u" Item…" : u" Items…");
    model->AddItem(kSavedFolderMenuDeleteWithContents, destructive);
  } else {
    model->AddItem(kSavedFolderMenuDelete, u"Delete");
  }
  RunContextMenu(std::move(model));
}

void TangentContextMenus::ShowSavedTabContextMenu(
    workspace::SavedTarget target) {
  if (auto menu = BuildSavedTabMenu(target)) {
    RunContextMenu(std::move(menu));
  }
}

std::unique_ptr<ui::SimpleMenuModel> TangentContextMenus::BuildSavedTabMenu(
    const workspace::SavedTarget& target) {
  TangentWorkspaceService* const service =
      TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.node->is_url()) {
    return nullptr;
  }
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const base::Uuid saved_id =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const std::optional<TangentSavedTabBridge::Row> row =
      space_id.is_valid() && saved_id.is_valid()
          ? resolved.bridge->RowForSavedId(space_id, saved_id)
          : std::nullopt;
  if (!row) {
    return nullptr;
  }

  menu_target_saved_ = target;
  menu_saved_is_favorite_ = row->is_favorite;
  menu_target_saved_live_.reset();
  menu_disabled_commands_.clear();
  menu_move_space_targets_.clear();
  menu_move_kind_ =
      row->is_favorite ? MoveMenuKind::kFavorite : MoveMenuKind::kSavedTab;

  content::WebContents* live_contents = nullptr;
  if (row->tab_id.is_valid()) {
    workspace::TabTarget live_candidate{
        target.profile_key, workspace::TabId(row->tab_id.AsLowercaseString())};
    const auto live = service->Resolve(live_candidate);
    if (live && live.contents) {
      menu_target_saved_live_ = live_candidate;
      live_contents = live.contents;
    }
  }

  const GURL active_url =
      live_contents ? live_contents->GetVisibleURL() : row->url;
  const bool url_differs =
      live_contents && active_url.is_valid() && active_url != row->url;
  const bool audible_or_muted =
      live_contents && (TangentContentEngine::IsAudible(live_contents) ||
                        live_contents->IsAudioMuted());
  const bool is_muted = live_contents && live_contents->IsAudioMuted();
  const auto source = ResolveMultiTabItem(target.space_id.value(), target);
  const bool can_split = source && !source->in_split &&
                         source->url.SchemeIsHTTPOrHTTPS();

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedMenuCopyLink, u"Copy Link");
  if (!active_url.is_valid()) {
    menu_disabled_commands_.insert(kSavedMenuCopyLink);
  }
  model->SetAcceleratorAt(0, ui::Accelerator(
      ui::VKEY_C, ui::EF_COMMAND_DOWN | ui::EF_SHIFT_DOWN));
  if (row->is_favorite && IsShareable(active_url)) {
    aux_share_menu_model_ = std::make_unique<ui::SimpleMenuModel>(this);
    for (const auto& item : kShareItems) {
      if (CanShareLink(item.service, active_url)) {
        aux_share_menu_model_->AddItem(item.command, item.label);
      }
    }
    if (aux_share_menu_model_->GetItemCount()) {
      aux_share_menu_model_->AddSeparator(ui::NORMAL_SEPARATOR);
    }
    aux_share_menu_model_->AddItem(kSavedMenuShare, u"More…");
    model->AddSubMenu(kSavedMenuShare, u"Share", aux_share_menu_model_.get());
  } else {
    model->AddItem(kSavedMenuShare, u"Share…");
    if (!IsShareable(active_url)) {
      menu_disabled_commands_.insert(kSavedMenuShare);
    }
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuSetIcon, u"Change Icon…");
  model->AddItem(kSavedMenuRename, u"Rename…");
  model->AddItem(kSavedMenuToggleMute, is_muted ? u"Unmute" : u"Mute");
  if (!audible_or_muted) {
    menu_disabled_commands_.insert(kSavedMenuToggleMute);
  }

  model->AddItem(kSavedMenuCustomize, u"Customize Page…");
  if (!active_url.SchemeIsHTTPOrHTTPS()) {
    menu_disabled_commands_.insert(kSavedMenuCustomize);
  }
  auto edit_pinned = std::make_unique<ui::SimpleMenuModel>(this);
  edit_pinned->AddItem(kSavedMenuUpdateUrlToCurrent,
                       u"Replace Pinned URL with Current");
  edit_pinned->AddItem(kSavedMenuEditUrl, u"Edit…");
  if (url_differs || !row->is_favorite) {
    edit_pinned->AddItem(kSavedMenuResetUrl, u"Reset to Pinned URL");
  }
  if (!url_differs) {
    menu_disabled_commands_.insert(kSavedMenuResetUrl);
    menu_disabled_commands_.insert(kSavedMenuUpdateUrlToCurrent);
  }
  if (!row->is_favorite) {
    edit_pinned->AddSeparator(ui::NORMAL_SEPARATOR);
    edit_pinned->AddItem(kSavedMenuAddToFavorites, u"Add to Favorites");
  }
  aux_edit_pinned_menu_model_ = std::move(edit_pinned);
  model->AddSubMenu(kSavedMenuEditPinned, u"Edit Pinned Page",
                    aux_edit_pinned_menu_model_.get());

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedMenuOpenInSplit,
                 row->is_favorite ? u"Add Split View" : u"Open in Split View");
  if (!can_split) {
    menu_disabled_commands_.insert(kSavedMenuOpenInSplit);
  }
  model->AddItem(kSavedMenuDuplicate, u"Duplicate");
  if (!active_url.is_valid()) {
    menu_disabled_commands_.insert(kSavedMenuDuplicate);
  }

  auto move_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  for (const auto& dest : service->CatalogSnapshot().spaces) {
    if (dest.ephemeral_owner || dest.profile_key != target.profile_key) {
      continue;
    }
    if (!row->is_favorite && dest.id == target.space_id) {
      continue;
    }
    const int cmd = kSingleMoveSpaceBase +
                    static_cast<int>(menu_move_space_targets_.size());
    menu_move_space_targets_.emplace(cmd, dest);
    move_submenu->AddItem(cmd, base::UTF8ToUTF16(dest.name));
  }
  aux_move_menu_model_ = std::move(move_submenu);
  model->AddSubMenu(kSavedMenuMove, u"Move to", aux_move_menu_model_.get());
  if (menu_move_space_targets_.empty()) {
    menu_disabled_commands_.insert(kSavedMenuMove);
  }

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  if (live_contents) {
    model->AddItem(kSavedMenuUnload,
                   row->is_favorite ? u"Close Tab" : u"Unload Tab");
    if (row->is_favorite) {
      model->SetAcceleratorAt(model->GetItemCount() - 1,
                              ui::Accelerator(ui::VKEY_W, ui::EF_COMMAND_DOWN));
    }
  }
  if (row->is_favorite) {
    model->AddItem(kSavedMenuRemoveFavorite, u"Remove Favorite");
  } else {
    model->AddItem(kSavedMenuRemove, u"Remove Pin");
  }
  return model;
}

void TangentContextMenus::ShowTabContextMenu(workspace::TabTarget command) {
  TangentWorkspaceService* const service =
      TangentWorkspaceService::GetInstance();
  const auto target = service->Resolve(command);
  if (!target) {
    return;
  }
  // A split tab (its sidebar tile, its indicator's right press, its pane's
  // split button) opens the split's own menu.
  if (ShowSplitContextMenu(command, target.host, target.contents)) {
    return;
  }
  // A loaded favorite routes through the unified Favorite menu so loaded and
  // unloaded favorites expose the exact same actions (including Edit Pinned Page).
  if (target.is_favorite && target.host) {
    TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(target.host->GetProfile());
    const base::Uuid tab_uuid =
        base::Uuid::ParseLowercase(command.tab_id.value());
    const base::Uuid active_space_uuid =
        base::Uuid::ParseLowercase(view_->ActiveSpaceIdString());
    if (bridge && tab_uuid.is_valid() && active_space_uuid.is_valid()) {
      if (const auto row = bridge->RowForTabId(active_space_uuid, tab_uuid)) {
        workspace::SavedTarget saved_target{
            command.profile_key,
            workspace::SpaceId(view_->ActiveSpaceIdString()),
            workspace::SavedId(row->saved_id.AsLowercaseString())};
        ShowSavedTabContextMenu(std::move(saved_target));
        return;
      }
    }
  }

  menu_target_tab_ = command;
  menu_disabled_commands_.clear();
  menu_move_space_targets_.clear();
  menu_tabs_below_.clear();
  menu_move_kind_ = MoveMenuKind::kLiveTab;

  const GURL url = target.contents->GetVisibleURL();
  const bool audible_or_muted =
      TangentContentEngine::IsAudible(target.contents) ||
      target.contents->IsAudioMuted();
  const bool is_muted = target.contents->IsAudioMuted();
  const bool can_split =
      service->CanCreateSplit(view_->viewport_id(), command);

  // Collect Today tabs below this tab in the same space host.
  if (target.host && !target.is_favorite && target.space_id.has_value()) {
    TabStripModel* strip = target.host->tab_strip_model();
    const int idx = strip->GetIndexOfWebContents(target.contents);
    TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(target.host->GetProfile());
    const base::Uuid space_uuid =
        base::Uuid::ParseLowercase(target.space_id->value());
    if (idx != TabStripModel::kNoTab) {
      for (int i = idx + 1; i < strip->count(); ++i) {
        content::WebContents* below_wc = strip->GetWebContentsAt(i);
        if (!below_wc || below_wc->IsBeingDestroyed()) {
          continue;
        }
        const base::Uuid below_uuid = TangentTabId::GetOrCreate(below_wc);
        if (bridge && space_uuid.is_valid() &&
            bridge->RowForTabId(space_uuid, below_uuid).has_value()) {
          continue;
        }
        menu_tabs_below_.push_back(TabTargetForContents(below_wc));
      }
    }
  }

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kTabMenuCopyLink, u"Copy Link");
  if (!url.is_valid()) {
    menu_disabled_commands_.insert(kTabMenuCopyLink);
  }
  model->AddItem(kTabMenuShare, u"Share…");
  if (!IsShareable(url)) {
    menu_disabled_commands_.insert(kTabMenuShare);
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuRename, u"Rename…");
  model->AddItem(kTabMenuToggleMute, is_muted ? u"Unmute" : u"Mute");
  if (!audible_or_muted) {
    menu_disabled_commands_.insert(kTabMenuToggleMute);
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuOpenInSplit, u"Open in Split View");
  if (!can_split) {
    menu_disabled_commands_.insert(kTabMenuOpenInSplit);
  }
  model->AddItem(kTabMenuDuplicate, u"Duplicate");

  auto move_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  for (const auto& dest : service->CatalogSnapshot().spaces) {
    if (dest.id == target.space_id || dest.ephemeral_owner ||
        dest.profile_key != command.profile_key) {
      continue;
    }
    const int cmd = kSingleMoveSpaceBase +
                    static_cast<int>(menu_move_space_targets_.size());
    menu_move_space_targets_.emplace(cmd, dest);
    move_submenu->AddItem(cmd, base::UTF8ToUTF16(dest.name));
  }
  aux_move_menu_model_ = std::move(move_submenu);
  model->AddSubMenu(kTabMenuMove, u"Move to", aux_move_menu_model_.get());
  if (menu_move_space_targets_.empty()) {
    menu_disabled_commands_.insert(kTabMenuMove);
  }

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuClose, u"Archive Tab");
  model->AddItem(kTabMenuArchiveBelow, u"Archive Tabs Below");
  if (menu_tabs_below_.empty()) {
    menu_disabled_commands_.insert(kTabMenuArchiveBelow);
  }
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
  if (panes.size() < 2 || panes.size() > menu_target_split_panes_.size()) {
    return false;
  }
  menu_target_tab_ = command;
  menu_target_split_folder_ = view_->saved_tabs_->SavedSplitFolderOf(command);
  menu_split_stacked_ =
      data->visual_data()->split_layout() == split_tabs::SplitTabLayout::kStacked;
  auto menu = std::make_unique<ui::SimpleMenuModel>(this);
  menu->AddItem(kSplitMenuSeparate, u"Separate Tabs");
  menu_target_split_panes_ = {};
  const bool pair = panes.size() == 2;
  if (pair) {
    menu->AddItem(kSplitMenuSwap, u"Swap Sides");
  }
  // Only while the panes are uneven.
  if (pair && std::abs(data->visual_data()->split_ratio() - 0.5) > 0.005) {
    menu->AddItem(kSplitMenuResetRatio, menu_split_stacked_
                                            ? u"Reset to Equal Heights"
                                            : u"Reset to Equal Widths");
  }
  menu->AddItem(kSplitMenuLayout, menu_split_stacked_ ? u"Place Side by Side"
                                                      : u"Stack Vertically");
  if (menu_target_split_folder_) {
    menu->AddSeparator(ui::NORMAL_SEPARATOR);
    menu->AddItem(kSplitMenuUnsave, u"Unsave Split");
    AddSavedSplitItems(*menu, *menu_target_split_folder_);
  } else {
    menu->AddSeparator(ui::NORMAL_SEPARATOR);
    menu->AddItem(kSplitMenuSave, u"Save Split");
  }
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  for (size_t pane = 0; pane < panes.size(); ++pane) {
    content::WebContents* pane_contents = panes[pane]->GetContents();
    menu_target_split_panes_[pane] = TabTargetForContents(pane_contents);
    const int base = kSplitMenuPaneBase +
                     static_cast<int>(pane) * kSplitMenuPaneStride;
    auto submenu = std::make_unique<ui::SimpleMenuModel>(this);
    if (pair) {
      submenu->AddItem(base + kSplitPaneSeparate, u"Separate from Split");
    }
    submenu->AddItem(base + kSplitPaneCopyLink, u"Copy Link");
    submenu->AddItem(base + kSplitPaneRename, u"Rename…");
    // A WebKit pane's links never reach Chromium's navigation path, so the
    // toggle could not keep its word there.
    if (pair && !TangentContentEngine::IsCarrier(pane_contents)) {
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
    menu->AddSubMenu(kSplitMenuPane0 + static_cast<int>(pane), title,
                     split_pane_menu_models_[pane].get());
  }
  menu->AddSeparator(ui::NORMAL_SEPARATOR);
  menu->AddItem(kSplitMenuCopyBothLinks, pair ? u"Copy Both Links" : u"Copy All Links");
  menu->AddItem(kSplitMenuCloseBoth, pair ? u"Close Both Tabs" : u"Close All Tabs");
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
  menu->AddItem(kSplitMenuCopyBothLinks, split->panes.size() == 2
                                             ? u"Copy Both Links"
                                             : u"Copy All Links");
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
  std::vector<std::string> links;
  if (menu_target_split_panes_[0] && menu_target_split_panes_[1]) {
    for (const auto& target : menu_target_split_panes_) {
      if (!target) {
        break;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *target);
      if (!resolved) {
        return std::u16string();
      }
      links.push_back(TangentDisplayUrl(resolved.contents->GetVisibleURL()));
    }
  } else if (menu_target_split_folder_) {
    const std::optional<TangentSavedTabBridge::SavedSplit> split =
        view_->saved_tabs_->SavedSplitOf(*menu_target_split_folder_);
    if (!split) {
      return std::u16string();
    }
    for (const auto& pane : split->panes) {
      links.push_back(TangentDisplayUrl(pane.url));
    }
  } else {
    return std::u16string();
  }
  return base::UTF8ToUTF16(base::JoinString(links, "\n"));
}

void TangentContextMenus::ExecuteSplitPaneCommand(int pane, int item) {
  if (static_cast<size_t>(pane) >= menu_target_split_panes_.size() || !menu_target_split_panes_[pane]) {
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
      command_id < kSplitMenuPaneBase + 4 * kSplitMenuPaneStride &&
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
  if (menu_disabled_commands_.contains(command_id)) {
    return false;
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

void TangentContextMenus::EditSavedPage(int command_id) {
  if (!menu_target_saved_) {
    return;
  }
  const auto target = *menu_target_saved_;
  const auto live = menu_target_saved_live_;
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || !resolved.node->is_url() ||
      view_->ActiveSpaceIdString() != target.space_id.value()) {
    return;
  }
  if (command_id == kSavedMenuCustomize) {
    const GURL url = SavedPageUrl(target, live);
    if (!url.SchemeIsHTTPOrHTTPS()) {
      return;
    }
    auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(resolved.profile);
    const std::string host(url.host());
    const std::string scheme(url.scheme());
    const int percent = zoom->HasZoomLevel(scheme, host)
        ? std::lround(100 * blink::ZoomLevelToZoomFactor(
              zoom->GetZoomLevelForHostAndScheme(scheme, host)))
        : 0;
    ShowCustomizePageDialog(
        view_->GetWidget(), host, percent,
        base::BindOnce(
            [](base::WeakPtr<TangentContextMenus> menu, workspace::SavedTarget target,
               std::optional<workspace::TabTarget> live, std::string host, int percent) {
              if (!menu || menu->view_->ActiveSpaceIdString() != target.space_id.value() ||
                  SavedPageUrl(target, live).host() != host) {
                return;
              }
              const auto row = TangentWorkspaceService::GetInstance()->Resolve(target);
              if (row) {
                auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(row.profile);
                zoom->SetZoomLevelForHost(host, percent
                    ? blink::ZoomFactorToZoomLevel(percent / 100.0)
                    : zoom->GetDefaultZoomLevel());
              }
            },
            weak_factory_.GetWeakPtr(), target, live, host));
    return;
  }
  const auto field = command_id == kSavedMenuRename ? SavedPageField::kName
      : command_id == kSavedMenuOpenInSplit ? SavedPageField::kSplitPartner
                                            : SavedPageField::kUrl;
  std::string initial;
  if (field == SavedPageField::kName) {
    initial = base::UTF16ToUTF8(resolved.node->GetTitle());
  } else if (field == SavedPageField::kUrl) {
    initial = TangentDisplayUrl(resolved.node->url());
  }
  ShowSavedPageDialog(
      view_->GetWidget(), field, initial,
      base::BindOnce(
          [](base::WeakPtr<TangentContextMenus> menu, workspace::SavedTarget target,
             std::optional<workspace::TabTarget> live, SavedPageField field,
             std::string input) {
            if (!menu || menu->view_->ActiveSpaceIdString() != target.space_id.value() ||
                !SavedPageUrl(target, live).is_valid()) {
              return;
            }
            if (field == SavedPageField::kName) {
              menu->view_->saved_tabs_->Rename(target, input, false);
              return;
            }
            if (field == SavedPageField::kSplitPartner) {
              const auto partner = menu->view_->ResolveTypedInput(input);
              if (partner.SchemeIsHTTPOrHTTPS()) {
                menu->OpenSavedPageSplit(target, live, partner);
              }
              return;
            }
            GURL url = TangentNavigationUrl(input);
            if (!url.is_valid()) {
              url = url_formatter::FixupURL(input, std::string());
              if (!IsShareable(url)) {
                return;
              }
            }
            auto* service = TangentWorkspaceService::GetInstance();
            const auto row = service->Resolve(target);
            if (!row || !row.bridge->SetNodeUrl(
                    base::Uuid::ParseLowercase(target.space_id.value()),
                    base::Uuid::ParseLowercase(target.saved_id.value()), url)) {
              return;
            }
            if (live && SavedPageUrl(target, live).is_valid()) {
              if (const auto tab = service->Resolve(*live)) {
                tab.contents->GetController().LoadURL(
                    url, content::Referrer(), ui::PAGE_TRANSITION_TYPED, {});
              }
            }
            menu->view_->SyncSavedTabsToAllWindows();
          },
          weak_factory_.GetWeakPtr(), target, live, field));
}

void TangentContextMenus::OpenSavedPageSplit(
    workspace::SavedTarget target, std::optional<workspace::TabTarget> live,
    const GURL& partner) {
  if (!partner.SchemeIsHTTPOrHTTPS()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->EnsureSpaceHost(
      target.space_id.value(),
      base::BindOnce(
          [](base::WeakPtr<TangentContextMenus> menu, workspace::SavedTarget target,
             std::optional<workspace::TabTarget> live, GURL partner,
             workspace::Status status) {
            if (!menu || status != workspace::Status::kOk ||
                menu->view_->ActiveSpaceIdString() != target.space_id.value()) {
              return;
            }
            const auto page = menu->ResolveMultiTabItem(target.space_id.value(), target);
            if (!page || page->in_split || (live && live != page->live) ||
                !page->url.SchemeIsHTTPOrHTTPS()) {
              return;
            }
            PresentSplitCopies(menu->view_->viewport_id(), target.profile_key,
                               page->url, partner);
          },
          weak_factory_.GetWeakPtr(), target, live, partner));
}

void TangentContextMenus::ExecuteCommand(int command_id, int event_flags) {
  menu_command_executed_ = true;
  if (!history_actions_.empty() && command_id >= kHistoryBase &&
      command_id < kHistoryBase + kHistoryLimit) {
    const size_t index = command_id - kHistoryBase;
    if (index < history_actions_.size() && history_actions_[index]) {
      std::move(history_actions_[index]).Run();
    }
    return;
  }
  if (multi_tab_menu_ && command_id >= kMultiTabCopy) {
    ExecuteMultiTabCommand(command_id);
    return;
  }
  using FileAction = TangentDownloadsController::FileAction;
  if (command_id >= static_cast<int>(FileAction::kCopy) &&
      command_id <= static_cast<int>(FileAction::kTrash)) {
    if (download_action_) {
      std::move(download_action_).Run(static_cast<FileAction>(command_id));
    }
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
      } else if (resolved.node->is_url() && menu_saved_is_favorite_) {
        // Favorite tiles have no inline text field.
        EditSavedPage(command_id);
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
    case kSavedFolderMenuShare: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (!resolved || !space_id.is_valid() || !folder_id.is_valid()) {
        return;
      }
      std::vector<GURL> urls;
      for (const GURL& u :
           resolved.bridge->CollectFolderUrls(space_id, folder_id)) {
        if (IsShareable(u)) {
          urls.push_back(u);
        }
      }
      if (!urls.empty()) {
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                           [](base::WeakPtr<TangentContextMenus> menu,
                              std::vector<GURL> share_urls) {
                             if (menu) {
                               ShowTabLinksSharePicker(menu->view_->GetWidget(),
                                                       std::move(share_urls));
                             }
                           },
                           weak_factory_.GetWeakPtr(), std::move(urls)));
      }
      return;
    }
    case kSavedFolderMenuCopyAllLinks: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (!resolved || !space_id.is_valid() || !folder_id.is_valid()) {
        return;
      }
      std::string links;
      for (const GURL& u :
           resolved.bridge->CollectFolderUrls(space_id, folder_id)) {
        if (!links.empty()) {
          links += '\n';
        }
        links += TangentDisplayUrl(u);
      }
      if (!links.empty()) {
        ui::ScopedClipboardWriter(ui::ClipboardBuffer::kCopyPaste)
            .WriteText(base::UTF8ToUTF16(links));
      }
      return;
    }
    case kSavedFolderMenuNewNestedFolder: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (!resolved || !space_id.is_valid() || !folder_id.is_valid()) {
        return;
      }
      if (const auto created = resolved.bridge->CreateNestedFolder(
              space_id, folder_id, u"New Folder")) {
        view_->SyncSavedTabsToAllWindows();
        if (view_->gpui_handle_ &&
            menu_target_saved_->space_id.value() ==
                view_->ActiveSpaceIdString()) {
          BeginSavedFolderRenameGpuiMac(
              view_->gpui_handle_, created->AsLowercaseString(),
              menu_target_saved_->profile_key.value(),
              menu_target_saved_->space_id.value());
        }
      }
      return;
    }
    case kSavedFolderMenuDuplicate: {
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
        resolved.bridge->DuplicateFolder(space_id, folder_id);
        view_->SyncSavedTabsToAllWindows();
      }
      return;
    }
    case kSavedFolderMenuTurnIntoSpace: {
      if (!menu_target_saved_) {
        return;
      }
      TangentWorkspaceService* const service =
          TangentWorkspaceService::GetInstance();
      const auto resolved = service->Resolve(*menu_target_saved_);
      const base::Uuid source_space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      const auto source_space =
          service->FindSpace(menu_target_saved_->space_id.value());
      const auto info =
          resolved && source_space_id.is_valid() && folder_id.is_valid()
              ? resolved.bridge->GetFolderInfo(source_space_id, folder_id)
              : std::nullopt;
      if (!source_space || !info) {
        return;
      }
      const std::string new_space_id =
          base::Uuid::GenerateRandomV4().AsLowercaseString();
      const std::string new_space_name =
          info->title.empty() ? "Space" : base::UTF16ToUTF8(info->title);
      const std::string icon =
          info->icon.empty() ? source_space->icon : info->icon;
      const std::string profile_key = source_space->profile_key.value();
      const auto theme_colors = source_space->theme_colors;
      const double theme_grain = source_space->theme_grain;
      const int theme_appearance = source_space->theme_appearance;
      const double theme_translucency = source_space->theme_translucency;
      service->CreateDetachedSpace(
          new_space_id, profile_key, new_space_name, icon,
          base::BindOnce(
              [](base::WeakPtr<TangentBrowserView> view,
                 std::string profile_key, base::Uuid src_space,
                 base::Uuid folder_uuid, std::string dst_space_str,
                 std::string dst_name, std::vector<std::string> colors,
                 double grain, int appearance, double translucency,
                 workspace::Status status) {
                if (!view || status != workspace::Status::kOk) {
                  return;
                }
                TangentWorkspaceService::GetInstance()->SetSpaceTheme(
                    dst_space_str, std::move(colors), grain, appearance,
                    translucency);
                Profile* profile = FindLoadedSpaceProfile(
                    LoadedSpaceProfiles(view->browser()->GetProfile()),
                    profile_key);
                auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
                const base::Uuid dst_uuid =
                    base::Uuid::ParseLowercase(dst_space_str);
                if (bridge && dst_uuid.is_valid()) {
                  bridge->MoveFolderContentsToSpace(src_space, folder_uuid,
                                                    dst_uuid, dst_name);
                }
                view->SyncSavedTabsToAllWindows();
                view->HandleSpaceSelected(dst_space_str);
              },
              view_->weak_factory_.GetWeakPtr(), profile_key, source_space_id,
              folder_id, new_space_id, new_space_name, theme_colors,
              theme_grain, theme_appearance, theme_translucency));
      return;
    }
    case kSavedMenuCopyLink:
    case kSavedMenuShareMail:
    case kSavedMenuShareMessages:
    case kSavedMenuShareAirDrop:
    case kSavedMenuShare: {
      if (!menu_target_saved_) {
        return;
      }
      const auto target = *menu_target_saved_;
      const auto live = menu_target_saved_live_;
      const GURL url = SavedPageUrl(target, live);
      if (command_id == kSavedMenuCopyLink) {
        if (url.is_valid()) {
          ui::ScopedClipboardWriter(ui::ClipboardBuffer::kCopyPaste)
              .WriteText(base::UTF8ToUTF16(TangentDisplayUrl(url)));
        }
        return;
      }
      if (IsShareable(url)) {
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                [](base::WeakPtr<TangentContextMenus> menu, int command,
                   workspace::SavedTarget target,
                   std::optional<workspace::TabTarget> live, GURL url) {
                  if (!menu || SavedPageUrl(target, live) != url) {
                    return;
                  }
                  for (const auto& item : kShareItems) {
                    if (item.command == command) {
                      ShareLink(item.service, url);
                      return;
                    }
                  }
                  ShowTabLinksSharePicker(menu->view_->GetWidget(), {url});
                },
                weak_factory_.GetWeakPtr(), command_id, target, live, url));
      }
      return;
    }
    case kSavedMenuToggleMute: {
      if (menu_target_saved_live_) {
        if (const auto live = TangentWorkspaceService::GetInstance()->Resolve(
                *menu_target_saved_live_)) {
          if (!TangentContentEngine::ToggleMuted(live.contents)) {
            live.contents->SetAudioMuted(!live.contents->IsAudioMuted());
          }
          view_->SyncTabsToAllWindows();
        }
      }
      return;
    }
    case kSavedMenuCustomize:
    case kSavedMenuEditUrl:
      EditSavedPage(command_id);
      return;
    case kSavedMenuResetUrl: {
      if (!menu_target_saved_ || !menu_target_saved_live_) {
        return;
      }
      auto* service = TangentWorkspaceService::GetInstance();
      const auto resolved = service->Resolve(*menu_target_saved_);
      const auto live = service->Resolve(*menu_target_saved_live_);
      if (resolved && live && resolved.node->url().is_valid()) {
        live.contents->GetController().LoadURL(
            resolved.node->url(), content::Referrer(),
            ui::PAGE_TRANSITION_TYPED, std::string());
      }
      return;
    }
    case kSavedMenuUpdateUrlToCurrent: {
      if (!menu_target_saved_ || !menu_target_saved_live_) {
        return;
      }
      auto* service = TangentWorkspaceService::GetInstance();
      const auto resolved = service->Resolve(*menu_target_saved_);
      const auto live = service->Resolve(*menu_target_saved_live_);
      const base::Uuid space_uuid =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid saved_uuid =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (resolved && live && space_uuid.is_valid() && saved_uuid.is_valid()) {
        const GURL current = SavedPageUrl(*menu_target_saved_, menu_target_saved_live_);
        if (current.is_valid() && current == live.contents->GetLastCommittedURL() &&
            resolved.bridge->SetNodeUrl(space_uuid, saved_uuid, current)) {
          view_->SyncSavedTabsToAllWindows();
        }
      }
      return;
    }
    case kSavedMenuAddToFavorites: {
      if (menu_target_saved_) {
        view_->saved_tabs_->SetFavorite(*menu_target_saved_, /*favorite=*/true);
      }
      return;
    }
    case kSavedMenuOpenInSplit: {
      if (!menu_target_saved_) {
        return;
      }
      auto* service = TangentWorkspaceService::GetInstance();
      const auto& saved = *menu_target_saved_;
      const workspace::TabTarget shown{
          saved.profile_key, workspace::TabId(service->DisplayedTabId(view_->viewport_id()))};
      // A standalone Today page can partner an unloaded Saved row, too.
      // Otherwise ask for a URL, as the single Favorite menu does.
      if (!menu_saved_is_favorite_ &&
          ResolveMultiTabItem(saved.space_id.value(), shown)) {
        OpenSidebarSplit(saved.space_id.value(), {shown, saved});
      } else {
        EditSavedPage(command_id);
      }
      return;
    }
    case kSavedMenuDuplicate: {
      if (!menu_target_saved_ ||
          menu_target_saved_->space_id.value() != view_->ActiveSpaceIdString()) {
        return;
      }
      const auto url = SavedPageUrl(*menu_target_saved_, menu_target_saved_live_);
      if (url.is_valid()) {
        TangentWorkspaceService::GetInstance()->OpenFavoriteFallthroughTab(
            workspace::ViewportId(view_->viewport_id()), url, true);
      }
      return;
    }
    case kSavedMenuUnload: {
      if (menu_target_saved_) {
        view_->saved_tabs_->Unload(*menu_target_saved_);
      }
      return;
    }
    case kSavedMenuRemove: {
      if (menu_target_saved_) {
        view_->saved_tabs_->Remove(*menu_target_saved_);
      }
      return;
    }
    case kSavedMenuRemoveFavorite: {
      if (menu_target_saved_) {
        view_->saved_tabs_->Remove(*menu_target_saved_);
      }
      return;
    }
    case kSavedMenuEditPinned:
    case kSavedMenuMove:
    case kSavedFolderMenuMove:
    case kTabMenuMove:
    case kSpaceMenuExport:
      return;  // Parents of submenus; no direct action.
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
    case kTabMenuShare: {
      const auto target = resolve_menu_tab();
      if (target && IsShareable(target.contents->GetVisibleURL())) {
        const GURL url = target.contents->GetVisibleURL();
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                           [](base::WeakPtr<TangentContextMenus> menu,
                              GURL share_url) {
                             if (menu) {
                               ShowTabLinksSharePicker(menu->view_->GetWidget(),
                                                       {share_url});
                             }
                           },
                           weak_factory_.GetWeakPtr(), url));
      }
      return;
    }
    case kTabMenuToggleMute: {
      const auto target = resolve_menu_tab();
      if (target) {
        if (!TangentContentEngine::ToggleMuted(target.contents)) {
          target.contents->SetAudioMuted(!target.contents->IsAudioMuted());
        }
        view_->SyncTabsToAllWindows();
      }
      return;
    }
    case kTabMenuDuplicate: {
      const auto target = resolve_menu_tab();
      if (target && target.host) {
        const int idx =
            target.host->tab_strip_model()->GetIndexOfWebContents(
                target.contents);
        if (idx != TabStripModel::kNoTab) {
          chrome::DuplicateTabAt(target.host, idx);
        }
      }
      return;
    }
    case kTabMenuClose:
      if (resolve_menu_tab()) {
        view_->HandleTabClosed(*menu_target_tab_);
      }
      return;
    case kTabMenuArchiveBelow: {
      for (const auto& below_target : menu_tabs_below_) {
        if (TangentWorkspaceService::GetInstance()->Resolve(below_target)) {
          view_->HandleTabClosed(below_target);
        }
      }
      return;
    }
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
    case kSplitMenuCloseBoth: {
      std::vector<workspace::TabTarget> panes;
      for (const auto& pane : menu_target_split_panes_) {
        if (pane) {
          panes.push_back(*pane);
        }
      }
      TangentWorkspaceService::GetInstance()->CloseSplitTabs(
          view_->viewport_id(), panes);
      return;
    }
    case kSplitMenuPane0:
    case kSplitMenuPane1:
    case browser_view_internal::kSplitMenuPane2:
    case browser_view_internal::kSplitMenuPane3:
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
    case kSpaceMenuShare: {
      TangentWorkspaceService* const service =
          TangentWorkspaceService::GetInstance();
      const auto space = service->FindSpace(menu_target_space_id_);
      if (!space) {
        return;
      }
      std::vector<GURL> urls;
      Profile* profile = FindLoadedSpaceProfile(
          LoadedSpaceProfiles(view_->browser()->GetProfile()),
          space->profile_key.value());
      if (auto* bridge = TangentSavedTabBridge::GetForProfile(profile)) {
        const base::Uuid space_uuid =
            base::Uuid::ParseLowercase(menu_target_space_id_);
        if (space_uuid.is_valid()) {
          for (const auto& row : bridge->RowsForSpace(space_uuid)) {
            if (!row.is_folder && IsShareable(row.url)) {
              urls.push_back(row.url);
            }
          }
        }
      }
      if (Browser* host = service->SpaceHostBrowser(menu_target_space_id_)) {
        TabStripModel* strip = host->tab_strip_model();
        for (int i = 0; i < strip->count(); ++i) {
          if (content::WebContents* wc = strip->GetWebContentsAt(i)) {
            const GURL u = wc->GetVisibleURL();
            if (IsShareable(u)) {
              urls.push_back(u);
            }
          }
        }
      }
      if (!urls.empty()) {
        base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                           [](base::WeakPtr<TangentContextMenus> menu,
                              std::vector<GURL> share_urls) {
                             if (menu) {
                               ShowTabLinksSharePicker(menu->view_->GetWidget(),
                                                       std::move(share_urls));
                             }
                           },
                           weak_factory_.GetWeakPtr(), std::move(urls)));
      }
      return;
    }
    case kSpaceMenuManageSpaces:
      // Opens Tangent's Library (which hosts the Spaces manager & overview).
      WindowRunCommandGpuiMac(view_->gpui_handle_, 56001);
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
          command_id < kSplitMenuPaneBase + 4 * kSplitMenuPaneStride) {
        const int offset = command_id - kSplitMenuPaneBase;
        ExecuteSplitPaneCommand(offset / kSplitMenuPaneStride,
                                offset % kSplitMenuPaneStride);
        return;
      }
      auto export_it = menu_export_space_targets_.find(command_id);
      if (export_it != menu_export_space_targets_.end()) {
        const auto source_space =
            TangentWorkspaceService::GetInstance()->FindSpace(
                menu_target_space_id_);
        if (source_space) {
          Profile* profile = FindLoadedSpaceProfile(
              LoadedSpaceProfiles(view_->browser()->GetProfile()),
              source_space->profile_key.value());
          auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
          const base::Uuid src_uuid =
              base::Uuid::ParseLowercase(menu_target_space_id_);
          const base::Uuid dst_uuid =
              base::Uuid::ParseLowercase(export_it->second.id.value());
          if (bridge && src_uuid.is_valid() && dst_uuid.is_valid()) {
            bridge->ExportSpaceToFolder(src_uuid, source_space->name, dst_uuid,
                                        export_it->second.name);
            view_->SyncSavedTabsToAllWindows();
          }
        }
        return;
      }
      auto move_it = menu_move_space_targets_.find(command_id);
      if (move_it != menu_move_space_targets_.end()) {
        TangentWorkspaceService* const service =
            TangentWorkspaceService::GetInstance();
        const std::string& dst_space_id = move_it->second.id.value();
        switch (menu_move_kind_) {
          case MoveMenuKind::kLiveTab:
            if (menu_target_tab_) {
              if (const auto resolved = service->Resolve(*menu_target_tab_);
                  resolved && resolved.space_id.has_value()) {
                service->MoveTabSelection(view_->viewport_id(),
                                          resolved.space_id->value(),
                                          dst_space_id, {*menu_target_tab_});
              }
            }
            break;
          case MoveMenuKind::kSavedTab:
            if (menu_target_saved_) {
              service->MoveTabSelection(
                  view_->viewport_id(), menu_target_saved_->space_id.value(),
                  dst_space_id, {*menu_target_saved_});
            }
            break;
          case MoveMenuKind::kFavorite:
            if (menu_target_saved_) {
              workspace::SavedTarget dst_target = *menu_target_saved_;
              dst_target.space_id = workspace::SpaceId(dst_space_id);
              view_->saved_tabs_->SetFavorite(std::move(dst_target),
                                              /*favorite=*/false);
            }
            break;
          case MoveMenuKind::kSavedFolder:
            if (menu_target_saved_) {
              const auto resolved = service->Resolve(*menu_target_saved_);
              const base::Uuid src_uuid = base::Uuid::ParseLowercase(
                  menu_target_saved_->space_id.value());
              const base::Uuid folder_uuid = base::Uuid::ParseLowercase(
                  menu_target_saved_->saved_id.value());
              const base::Uuid dst_uuid =
                  base::Uuid::ParseLowercase(dst_space_id);
              if (resolved && src_uuid.is_valid() && folder_uuid.is_valid() &&
                  dst_uuid.is_valid()) {
                resolved.bridge->MoveFolderToSpace(
                    src_uuid, folder_uuid, dst_uuid, move_it->second.name);
                view_->SyncSavedTabsToAllWindows();
              }
            }
            break;
          case MoveMenuKind::kNone:
            break;
        }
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
