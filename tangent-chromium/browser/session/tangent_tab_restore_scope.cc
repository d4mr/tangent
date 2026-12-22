// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_tab_restore_scope.h"

#include <algorithm>
#include <memory>
#include <optional>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sessions/tab_restore_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_live_tab_context.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/content/content_live_tab.h"
#include "components/sessions/core/tab_restore_service.h"
#include "components/sessions/core/tab_restore_types.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

namespace {

using sessions::tab_restore::Entry;
using sessions::tab_restore::Tab;
using sessions::tab_restore::Type;
using sessions::tab_restore::Window;
using Tabs = std::vector<std::unique_ptr<Tab>>;

const std::string& SpaceTag(const Tab& tab) {
  static const base::NoDestructor<std::string> kUntagged;
  auto tagged = tab.extra_data.find(kClosedTabSpaceKey);
  return tagged == tab.extra_data.end() ? *kUntagged : tagged->second;
}

// The tag every tab in `tabs` carries ("" when none is tagged), or nullopt
// when they disagree: their restore would have to split across hosts.
std::optional<std::string> AgreedSpaceTag(const Tabs& tabs) {
  if (tabs.empty()) {
    return std::nullopt;
  }
  const std::string& tag = SpaceTag(*tabs.front());
  for (const auto& tab : tabs) {
    if (SpaceTag(*tab) != tag) {
      return std::nullopt;
    }
  }
  return tag;
}

const Tabs* TabsOf(const Entry& entry) {
  switch (entry.type) {
    case Type::TAB:
      return nullptr;
    case Type::WINDOW:
      return &static_cast<const Window&>(entry).tabs;
    case Type::GROUP:
      return &static_cast<const sessions::tab_restore::Group&>(entry).tabs;
    case Type::SPLIT:
      return &static_cast<const sessions::tab_restore::Split&>(entry).tabs;
  }
  return nullptr;
}

bool IsAppWindow(const Entry& entry) {
  return entry.type == Type::WINDOW &&
         !static_cast<const Window&>(entry).app_name.empty();
}

std::optional<ClosedEntrySelection> SelectWholeEntry(
    const Entry& entry,
    ClosedEntrySpaceResolver resolve_space,
    AppWindowEntries app_windows) {
  ClosedEntrySelection selection;
  if (IsAppWindow(entry)) {
    if (app_windows == AppWindowEntries::kSkip) {
      return std::nullopt;
    }
    selection.restore_ids = {entry.id};
    selection.app_window = true;
    return selection;
  }
  std::optional<std::string> tag;
  if (entry.type == Type::TAB) {
    tag = SpaceTag(static_cast<const Tab&>(entry));
    selection.restore_ids = {entry.id};
  } else if (entry.type == Type::WINDOW) {
    const Tabs& tabs = *TabsOf(entry);
    tag = AgreedSpaceTag(tabs);
    for (const auto& tab : tabs) {
      selection.restore_ids.push_back(tab->id);
    }
  } else {
    tag = AgreedSpaceTag(*TabsOf(entry));
    selection.restore_ids = {entry.id};
  }
  if (!tag) {
    return std::nullopt;
  }
  selection.space_id = resolve_space(*tag);
  if (selection.space_id.empty()) {
    return std::nullopt;
  }
  return selection;
}

// The viewport a restore presents in: `requested` while it is registered,
// else the most recently focused regular viewport. An Incognito viewport is
// sealed to its own space and never shows a restored tab.
std::string PresentationViewport(const std::string& requested) {
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    if (!context.viewport_browser ||
        context.viewport_browser->GetProfile()->IsOffTheRecord()) {
      continue;
    }
    if (requested.empty() || context.viewport_id == requested) {
      return context.viewport_id;
    }
  }
  return std::string();
}

void SelectRestoredTab(const std::string& viewport_id,
                       workspace::TabTarget target) {
  TangentWorkspaceService::GetInstance()->SelectTab(
      viewport_id, std::move(target),
      base::BindOnce([](workspace::TabSelectionOutcome outcome) {
        if (outcome != workspace::TabSelectionOutcome::kSelected) {
          LOG(WARNING) << "tangent-diag: restored tab stays in its space "
                          "host; selecting it failed outcome="
                       << static_cast<int>(outcome);
        }
      }));
}

// Original TabStripModel index recorded for `id` in `entries`, if present.
// `RestoreEntryById(..., NEW_FOREGROUND_TAB)` always forces the restored tab
// onto the end of the strip (discarding `tab.tabstrip_index` whenever
// disposition != UNKNOWN), so we read the original index before restoring and
// move the restored tab/split/group back into place inside its space host.
std::optional<int> OriginalTabstripIndex(
    const sessions::TabRestoreService::Entries& entries,
    SessionID id) {
  for (const auto& entry : entries) {
    if (entry->id == id || entry->original_id == id) {
      if (entry->type == Type::TAB) {
        const int idx = static_cast<const Tab&>(*entry).tabstrip_index;
        return idx >= 0 ? std::optional<int>(idx) : std::nullopt;
      }
      if (const Tabs* tabs = TabsOf(*entry); tabs && !tabs->empty()) {
        const int idx = tabs->front()->tabstrip_index;
        return idx >= 0 ? std::optional<int>(idx) : std::nullopt;
      }
      return std::nullopt;
    }
    if (const Tabs* tabs = TabsOf(*entry)) {
      for (const auto& tab : *tabs) {
        if (tab->id == id || tab->original_id == id) {
          return tab->tabstrip_index >= 0
                     ? std::optional<int>(tab->tabstrip_index)
                     : std::nullopt;
        }
      }
    }
  }
  return std::nullopt;
}

// Routes freshly restored tab(s) back to their recorded `target_index` through
// `TangentWorkspaceService` (the single TabStripModel write gateway).
void RestorePositionInHost(const std::string& space_id,
                           Browser* host,
                           const std::vector<sessions::LiveTab*>& restored,
                           int target_index) {
  if (!host || target_index < 0 || restored.empty()) {
    return;
  }
  std::vector<content::WebContents*> contents;
  contents.reserve(restored.size());
  for (sessions::LiveTab* live : restored) {
    if (live) {
      contents.push_back(
          &static_cast<sessions::ContentLiveTab*>(live)->GetWebContents());
    }
  }
  if (!contents.empty()) {
    TangentWorkspaceService::GetInstance()->RestoreTabPositionsInHost(
        space_id, host, contents, target_index);
  }
}

void RestoreIntoSpaceHost(ClosedEntrySelection selection,
                          std::string viewport_id,
                          workspace::Status status) {
  if (status != workspace::Status::kOk) {
    LOG(ERROR) << "tangent-diag: closed entry not restored; preparing space "
               << selection.space_id
               << " host failed status=" << static_cast<int>(status);
    return;
  }
  Browser* host =
      TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
          selection.space_id);
  sessions::LiveTabContext* context =
      host ? BrowserLiveTabContext::From(host) : nullptr;
  sessions::TabRestoreService* service =
      host ? TabRestoreServiceFactory::GetForProfile(host->GetProfile())
           : nullptr;
  if (!context || !service) {
    LOG(ERROR) << "tangent-diag: closed entry not restored; space "
               << selection.space_id << " has no host";
    return;
  }
  content::WebContents* leading = nullptr;
  for (const SessionID id : selection.restore_ids) {
    const std::optional<int> target_index =
        OriginalTabstripIndex(service->entries(), id);
    const std::optional<std::vector<sessions::LiveTab*>> restored =
        service->RestoreEntryById(context, id,
                                  ui::mojom::WindowOpenDisposition::kNewForegroundTab);
    if (restored && !restored->empty()) {
      if (target_index.has_value()) {
        RestorePositionInHost(selection.space_id, host, *restored,
                              *target_index);
      }
      if (!leading && restored->front()) {
        leading = &static_cast<sessions::ContentLiveTab*>(restored->front())
                       ->GetWebContents();
      }
    }
  }
  if (!leading) {
    LOG(WARNING) << "tangent-diag: closed entry restored nothing (it left "
                    "the journal while its host was prepared)";
    return;
  }
  PresentRestoredTab(
      host->GetProfile(), selection.space_id,
      workspace::TabTarget{
          workspace::ProfileKey(ProfileRuntimeKey(host->GetProfile())),
          workspace::TabId(
              TangentTabId::GetOrCreate(leading).AsLowercaseString())},
      viewport_id);
}

void RestoreSelection(Profile* profile,
                      ClosedEntrySelection selection,
                      std::string viewport_id) {
  if (selection.app_window) {
    // An app window is a window of its own; Chromium restores it as one.
    TabRestoreServiceFactory::GetForProfile(profile)->RestoreEntryById(
        nullptr, selection.restore_ids.front(),
        ui::mojom::WindowOpenDisposition::kUnknown);
    return;
  }
  const std::string space_id = selection.space_id;
  TangentWorkspaceService::GetInstance()->EnsureSpaceHost(
      space_id, base::BindOnce(&RestoreIntoSpaceHost, std::move(selection),
                               std::move(viewport_id)));
}

}  // namespace

std::string ResolveRestoreSpace(const std::string& profile_key,
                                const std::string& tag,
                                const std::string& fallback_space) {
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  for (const std::string* candidate : {&tag, &fallback_space}) {
    if (candidate->empty()) {
      continue;
    }
    const std::optional<workspace::SpaceRecord> space =
        workspace->FindSpace(*candidate);
    if (space && space->lifetime == workspace::SpaceLifetime::kDurable &&
        space->profile_key.value() == profile_key) {
      return *candidate;
    }
  }
  return std::string();
}

void ShowSpaceForRestore(
    Profile* profile,
    const std::string& space_id,
    const std::string& viewport_id,
    base::OnceCallback<void(std::string viewport_id)> shown) {
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  std::string viewport = PresentationViewport(viewport_id);
  if (viewport.empty()) {
    // The new viewport registers while its window is built; what `shown` does
    // is queued ahead of its yielding startup selection.
    BrowserWindowInterface* window = chrome::OpenEmptyWindow(
        profile, /*should_trigger_session_restore=*/false);
    Browser* browser = window ? BrowserForInterface(window) : nullptr;
    viewport = browser ? DisplayContextRegistry::GetInstance()
                             ->ForViewport(browser)
                             .viewport_id
                       : std::string();
    if (viewport.empty()) {
      LOG(ERROR) << "tangent-diag: restored tab stays in its space host; no "
                    "viewport could be opened to show it";
      std::move(shown).Run(std::string());
      return;
    }
  }
  if (workspace->CommittedSpaceId(viewport) == space_id) {
    std::move(shown).Run(viewport);
    return;
  }
  workspace->SelectSpace(
      viewport, space_id,
      base::BindOnce(
          [](std::string viewport,
             base::OnceCallback<void(std::string)> shown,
             workspace::SelectionOutcome outcome) {
            const bool ok = outcome == workspace::SelectionOutcome::kCommitted;
            if (!ok) {
              LOG(WARNING) << "tangent-diag: restored tab stays in its space "
                              "host; switching to its space failed outcome="
                           << static_cast<int>(outcome);
            }
            std::move(shown).Run(ok ? viewport : std::string());
          },
          viewport, std::move(shown)));
}

void PresentRestoredTab(Profile* profile,
                        const std::string& space_id,
                        workspace::TabTarget target,
                        const std::string& viewport_id) {
  ShowSpaceForRestore(
      profile, space_id, viewport_id,
      base::BindOnce(
          [](workspace::TabTarget target, std::string viewport) {
            if (!viewport.empty()) {
              SelectRestoredTab(viewport, std::move(target));
            }
          },
          std::move(target)));
}

bool BrowserRecordsClosedTabs(BrowserWindowInterface* window) {
  if (!window) {
    return false;
  }
  Browser* browser = BrowserForInterface(window);
  switch (GetInternalBrowserRole(browser->GetSessionID().id())) {
    case InternalBrowserRole::kNone:
      return true;
    case InternalBrowserRole::kSpace:
      // CloseAllTabs is how a closing window empties its strip; a user close
      // removes one tab and never sets it.
      return !browser->tab_strip_model()->closing_all();
    default:
      return false;
  }
}

void PopulateClosedTabSpace(content::WebContents* contents,
                            std::map<std::string, std::string>* extra_data) {
  if (!contents || !extra_data) {
    return;
  }
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* owner = tab ? tab->GetBrowserWindowInterface()
                                      : nullptr;
  if (!owner) {
    return;
  }
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(owner->GetSessionID().id());
  if (!info || info->role != InternalBrowserRole::kSpace ||
      info->space_id.empty()) {
    return;
  }
  (*extra_data)[kClosedTabSpaceKey] = info->space_id;
}

void PopulateClosedTabExtraData(
    content::WebContents* contents,
    std::map<std::string, std::string>* extra_data) {
  TangentTabId::PopulateExtraData(contents, extra_data);
  PopulateClosedTabSpace(contents, extra_data);
}

std::optional<ClosedEntrySelection> SelectNewestClosedEntry(
    const sessions::TabRestoreService::Entries& entries,
    ClosedEntrySpaceResolver resolve_space,
    AppWindowEntries app_windows) {
  for (const auto& entry : entries) {
    if (std::optional<ClosedEntrySelection> selection =
            SelectWholeEntry(*entry, resolve_space, app_windows)) {
      return selection;
    }
  }
  return std::nullopt;
}

std::optional<ClosedEntrySelection> SelectClosedEntryById(
    const sessions::TabRestoreService::Entries& entries,
    SessionID id,
    ClosedEntrySpaceResolver resolve_space) {
  for (const auto& entry : entries) {
    if (entry->id == id || entry->original_id == id) {
      return SelectWholeEntry(*entry, resolve_space,
                              AppWindowEntries::kRestore);
    }
    const Tabs* tabs = TabsOf(*entry);
    if (!tabs) {
      continue;
    }
    for (const auto& tab : *tabs) {
      if (tab->id != id && tab->original_id != id) {
        continue;
      }
      if (IsAppWindow(*entry)) {
        // Chromium restores an app window whole, whichever tab is named.
        return SelectWholeEntry(*entry, resolve_space,
                                AppWindowEntries::kRestore);
      }
      ClosedEntrySelection selection;
      selection.restore_ids = {id};
      selection.space_id = resolve_space(SpaceTag(*tab));
      if (selection.space_id.empty()) {
        return std::nullopt;
      }
      return selection;
    }
  }
  return std::nullopt;
}

void RestoreClosedEntry(Profile* profile,
                        SessionID id,
                        const std::string& viewport_id) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  sessions::TabRestoreService* service =
      TabRestoreServiceFactory::GetForProfile(profile);
  if (!service) {
    return;
  }
  if (!service->IsLoaded()) {
    // The app-level TabRestorer loads before it calls here; any other
    // caller starts the load so the next request finds the journal.
    LOG(WARNING) << "tangent-diag: closed entry not restored; the journal "
                    "is still loading";
    service->LoadTabsFromLastSession();
    return;
  }
  const std::string viewport = PresentationViewport(viewport_id);
  const std::string fallback_space =
      viewport.empty()
          ? std::string()
          : TangentWorkspaceService::GetInstance()->CommittedSpaceId(viewport);
  const std::string profile_key = ProfileRuntimeKey(profile);
  const auto resolve = [&](const std::string& tag) {
    return ResolveRestoreSpace(profile_key, tag, fallback_space);
  };
  std::optional<ClosedEntrySelection> selection =
      id.is_valid() ? SelectClosedEntryById(service->entries(), id, resolve)
                    : SelectNewestClosedEntry(service->entries(), resolve,
                                              AppWindowEntries::kRestore);
  if (!selection) {
    LOG(WARNING) << "tangent-diag: closed entry not restored; it has no "
                    "space of profile "
                 << profile_key << " to restore into";
    return;
  }
  RestoreSelection(profile, std::move(*selection), viewport);
}

bool RestoreMostRecentClosedEntryForSpace(const std::string& viewport_id) {
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  const std::string space_id = workspace->CommittedSpaceId(viewport_id);
  Browser* host = workspace->CommittedSpaceBrowser(viewport_id);
  sessions::TabRestoreService* service =
      host ? TabRestoreServiceFactory::GetForProfile(host->GetProfile())
           : nullptr;
  if (space_id.empty() || !service) {
    return false;
  }
  if (!service->IsLoaded()) {
    service->LoadTabsFromLastSession();
    return false;
  }
  std::optional<ClosedEntrySelection> selection = SelectNewestClosedEntry(
      service->entries(),
      [&](const std::string& tag) {
        return tag == space_id ? space_id : std::string();
      },
      AppWindowEntries::kSkip);
  if (!selection) {
    return false;
  }
  RestoreSelection(host->GetProfile(), std::move(*selection), viewport_id);
  return true;
}

bool AdmitRestoredTabIdentity(
    BrowserWindowInterface* destination,
    content::WebContents* contents,
    const std::map<std::string, std::string>& extra_data) {
  auto persisted = extra_data.find(std::string(TangentTabId::kExtraDataKey));
  if (persisted == extra_data.end()) {
    return false;
  }
  const base::Uuid uuid = base::Uuid::ParseLowercase(persisted->second);
  if (destination && uuid.is_valid() &&
      GetInternalBrowserRole(destination->GetSessionID().id()) !=
          InternalBrowserRole::kFavoritesHost) {
    const TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(destination->GetProfile());
    if (bridge && bridge->ready() &&
        std::ranges::any_of(bridge->FavoriteRows(),
                            [&](const TangentSavedTabBridge::Row& row) {
                              return row.tab_id == uuid;
                            })) {
      LOG(ERROR) << "Tangent tab restore refused a favorite's identity "
                    "outside the favorites host uuid="
                 << uuid.AsLowercaseString();
      return false;
    }
  }
  if (!TangentTabId::RestoreFromExtraData(contents, extra_data)) {
    return false;
  }
  // An archive entry is a record of a tab that is gone. This one is back.
  TabArchiver::GetInstance()->OnTabIsBack(contents);
  return true;
}

}  // namespace tangent
