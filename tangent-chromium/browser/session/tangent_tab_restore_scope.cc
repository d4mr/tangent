// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_tab_restore_scope.h"

#include <optional>
#include <vector>

#include "chrome/browser/sessions/tab_restore_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_live_tab_context.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/core/tab_restore_service.h"
#include "components/sessions/core/tab_restore_types.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tangent_headless_registry.h"

namespace tangent {

namespace {

// Most-recent matching Tab entry, or null. Entries are already ordered
// newest-first by the service.
const sessions::tab_restore::Tab* FindScopedTab(
    sessions::TabRestoreService* service,
    const std::string& space_id) {
  if (!service || space_id.empty()) {
    return nullptr;
  }
  for (const auto& entry : service->entries()) {
    if (entry->type != sessions::tab_restore::Type::TAB) {
      continue;
    }
    const auto& tab = static_cast<const sessions::tab_restore::Tab&>(*entry);
    auto tagged = tab.extra_data.find(kClosedTabSpaceKey);
    if (tagged != tab.extra_data.end() && tagged->second == space_id) {
      return &tab;
    }
  }
  return nullptr;
}

}  // namespace

bool BrowserRecordsClosedTabs(Browser* browser) {
  if (!browser) {
    return false;
  }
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

bool HasRestorableClosedTabForSpace(Profile* profile,
                                    const std::string& space_id) {
  return FindScopedTab(TabRestoreServiceFactory::GetForProfile(profile),
                       space_id) != nullptr;
}

bool RestoreMostRecentClosedTabForSpace(Profile* profile,
                                        const std::string& space_id,
                                        Browser* host) {
  sessions::TabRestoreService* service =
      TabRestoreServiceFactory::GetForProfile(profile);
  const sessions::tab_restore::Tab* tab = FindScopedTab(service, space_id);
  if (!tab || !host) {
    return false;
  }
  sessions::LiveTabContext* context = BrowserLiveTabContext::From(host);
  if (!context) {
    return false;
  }
  const std::optional<std::vector<sessions::LiveTab*>> restored =
      service->RestoreEntryById(context, tab->id,
                                WindowOpenDisposition::NEW_FOREGROUND_TAB);
  return restored.has_value() && !restored->empty();
}

}  // namespace tangent
