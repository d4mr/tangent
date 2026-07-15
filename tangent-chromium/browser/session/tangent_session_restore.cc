// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_restore.h"

#include <algorithm>
#include <map>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/pickle.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "content/public/browser/dom_storage_context.h"
#include "content/public/browser/session_storage_namespace.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/session/tangent_session_store.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "ui/base/page_transition_types.h"
#include "url/gurl.h"

namespace tangent {

namespace {

std::vector<sessions::SerializedNavigationEntry> DecodeNavigations(
    const proto::TabSnapshot& tab) {
  std::vector<sessions::SerializedNavigationEntry> navigations;
  navigations.reserve(tab.navigations_size());
  bool decode_failed = false;
  for (const proto::NavigationSnapshot& saved : tab.navigations()) {
    base::Pickle pickle =
        base::Pickle::WithData(base::as_byte_span(saved.pickle()));
    base::PickleIterator iterator(pickle);
    sessions::SerializedNavigationEntry navigation;
    if (!navigation.ReadFromPickle(&iterator)) {
      decode_failed = true;
      navigations.clear();
      break;
    }
    navigation.set_index(saved.original_index());
    navigations.push_back(std::move(navigation));
  }
  if (!decode_failed && !navigations.empty()) {
    return navigations;
  }

  const GURL fallback(tab.fallback_url());
  if (!fallback.is_valid()) {
    return {};
  }
  sessions::SerializedNavigationEntry navigation;
  navigation.set_index(0);
  navigation.set_virtual_url(fallback);
  navigation.set_title(base::UTF8ToUTF16(tab.fallback_title()));
  navigation.set_transition_type(ui::PAGE_TRANSITION_RELOAD);
  navigation.set_is_restored(true);
  navigations.push_back(std::move(navigation));
  return navigations;
}

int SelectedNavigation(
    const proto::TabSnapshot& tab,
    const std::vector<sessions::SerializedNavigationEntry>& navigations) {
  auto exact = std::ranges::find_if(navigations, [&](const auto& navigation) {
    return navigation.index() == tab.selected_navigation_index();
  });
  if (exact != navigations.end()) {
    return static_cast<int>(exact - navigations.begin());
  }
  return std::clamp(tab.selected_navigation_index(), 0,
                    static_cast<int>(navigations.size()) - 1);
}

}  // namespace

TangentSessionRestoreCoordinator::TangentSessionRestoreCoordinator() = default;
TangentSessionRestoreCoordinator::~TangentSessionRestoreCoordinator() = default;

// static
TangentSessionRestoreCoordinator*
TangentSessionRestoreCoordinator::GetInstance() {
  static base::NoDestructor<TangentSessionRestoreCoordinator> coordinator;
  return coordinator.get();
}

void TangentSessionRestoreCoordinator::EnsureLoaded() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (loaded_) {
    return;
  }
  loaded_ = true;
  std::optional<proto::WorkspaceSnapshot> latest =
      TangentSessionStore::GetInstance()->LoadLatest();
  if (latest && latest->migration_state() == "authoritative") {
    snapshot_ = std::move(latest);
  }
}

bool TangentSessionRestoreCoordinator::OwnsRegularSession(Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureLoaded();
  return profile && !profile->IsOffTheRecord() && snapshot_.has_value();
}

bool TangentSessionRestoreCoordinator::RestoreProfileInto(Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!browser || !OwnsRegularSession(browser->profile())) {
    return false;
  }
  const std::string profile_key =
      browser->profile()->GetBaseName().AsUTF8Unsafe();
  if (!restored_profiles_.insert(profile_key).second) {
    return true;
  }
  bool restore_succeeded = false;
  base::ScopedClosureRunner allow_retry(base::BindOnce(
      [](std::set<std::string>* restored_profiles,
         const std::string& profile_key, bool* restore_succeeded) {
        if (!*restore_succeeded) {
          restored_profiles->erase(profile_key);
        }
      },
      &restored_profiles_, profile_key, &restore_succeeded));

  std::map<std::string, const proto::TabSnapshot*> tabs_by_id;
  for (const proto::TabSnapshot& tab : snapshot_->tabs()) {
    if (tab.profile_key() == profile_key) {
      tabs_by_id.emplace(tab.tab_uuid(), &tab);
    }
  }
  std::vector<const proto::TabSnapshot*> ordered_tabs;
  for (const proto::SpaceSnapshot& space : snapshot_->spaces()) {
    if (space.profile_key() != profile_key) {
      continue;
    }
    for (const std::string& tab_id : space.ordered_tab_uuids()) {
      auto tab = tabs_by_id.find(tab_id);
      if (tab != tabs_by_id.end()) {
        ordered_tabs.push_back(tab->second);
      }
    }
  }

  std::string selected_tab_id;
  for (const proto::ViewportSnapshot& viewport : snapshot_->viewports()) {
    auto tab = tabs_by_id.find(viewport.selected_tab_uuid());
    if (tab != tabs_by_id.end()) {
      selected_tab_id = viewport.selected_tab_uuid();
      break;
    }
  }

  const bool preserve_existing_selection = !browser->tab_strip_model()->empty();
  bool selected_any = false;
  for (const proto::TabSnapshot* tab : ordered_tabs) {
    const base::Uuid tab_id = base::Uuid::ParseLowercase(tab->tab_uuid());
    if (!tab_id.is_valid() ||
        TangentTabId::FindByUuid(browser->profile(), tab_id)) {
      continue;
    }
    std::vector<sessions::SerializedNavigationEntry> navigations =
        DecodeNavigations(*tab);
    if (navigations.empty()) {
      continue;
    }

    scoped_refptr<content::SessionStorageNamespace> storage_namespace;
    if (!tab->session_storage_namespace_id().empty()) {
      storage_namespace =
          browser->profile()
              ->GetDefaultStoragePartition()
              ->GetDOMStorageContext()
              ->RecreateSessionStorage(tab->session_storage_namespace_id());
    }
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab->tab_uuid());
    const bool select =
        !preserve_existing_selection && !selected_any &&
        (selected_tab_id.empty() || selected_tab_id == tab->tab_uuid());
    selected_any = selected_any || select;
    content::WebContents* contents = chrome::AddRestoredTab(
        browser, navigations, browser->tab_strip_model()->count(),
        SelectedNavigation(*tab, navigations), tab->extension_app_id(),
        /*group=*/std::nullopt, select, tab->pinned(), base::TimeTicks(),
        base::Time::FromDeltaSinceWindowsEpoch(
            base::Microseconds(tab->last_active_time_micros())),
        storage_namespace.get(), sessions::SerializedUserAgentOverride(),
        extra_data, /*from_session_restore=*/true,
        /*is_active_browser=*/std::nullopt);
    if (!contents || !TangentTabId::Restore(contents, tab_id)) {
      return false;
    }
  }
  if (!preserve_existing_selection && !selected_any &&
      !browser->tab_strip_model()->empty()) {
    browser->tab_strip_model()->ActivateTabAt(0);
  }
  restore_succeeded = true;
  return true;
}

bool OwnsRegularSession(Profile* profile) {
  return TangentSessionRestoreCoordinator::GetInstance()->OwnsRegularSession(
      profile);
}

bool RestoreTangentProfileInto(Browser* browser) {
  return TangentSessionRestoreCoordinator::GetInstance()->RestoreProfileInto(
      browser);
}

}  // namespace tangent
