// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_closed_tab_journal.h"

#include <algorithm>
#include <deque>
#include <map>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/memory/ref_counted.h"
#include "base/no_destructor.h"
#include "base/pickle.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/dom_storage_context.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/session_storage_namespace.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/session/tangent_workspace_model.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "ui/base/page_transition_types.h"
#include "url/gurl.h"

namespace tangent {

namespace {

class RuntimeClosedTabState {
 public:
  static RuntimeClosedTabState* GetInstance() {
    static base::NoDestructor<RuntimeClosedTabState> state;
    return state.get();
  }

  void RetainStorage(const std::string& closed_entry_id,
                     scoped_refptr<content::SessionStorageNamespace> storage) {
    if (storage) {
      std::erase(storage_order_, closed_entry_id);
      storage_order_.push_front(closed_entry_id);
      storage_by_entry_[closed_entry_id] = std::move(storage);
      while (storage_order_.size() > kMaxRuntimeEntries) {
        storage_by_entry_.erase(storage_order_.back());
        storage_order_.pop_back();
      }
    }
  }

  scoped_refptr<content::SessionStorageNamespace> StorageFor(
      const std::string& closed_entry_id) const {
    auto storage = storage_by_entry_.find(closed_entry_id);
    return storage == storage_by_entry_.end() ? nullptr : storage->second;
  }

  void Erase(const std::string& closed_entry_id) {
    storage_by_entry_.erase(closed_entry_id);
    std::erase(storage_order_, closed_entry_id);
  }

 private:
  friend class base::NoDestructor<RuntimeClosedTabState>;

  RuntimeClosedTabState() = default;
  ~RuntimeClosedTabState() = default;

  static constexpr size_t kMaxRuntimeEntries = 100;

  std::map<std::string, scoped_refptr<content::SessionStorageNamespace>>
      storage_by_entry_;
  std::deque<std::string> storage_order_;
};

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

void RecordHistoricalTabClosing(TabStripModel* tab_strip_model,
                                content::WebContents* contents,
                                int model_index) {
  if (!tab_strip_model || !contents) {
    return;
  }
  scoped_refptr<content::SessionStorageNamespace> storage(
      contents->GetController().GetDefaultSessionStorageNamespace());
  std::optional<proto::ClosedEntrySnapshot> closed =
      TangentWorkspaceModel::GetInstance()->RecordClosedTab(
          tab_strip_model, contents, model_index, "historical");
  if (closed) {
    RuntimeClosedTabState::GetInstance()->RetainStorage(
        closed->closed_entry_uuid(), std::move(storage));
  }
}

bool MaybeRestoreMostRecentClosedTab(BrowserWindowInterface* browser) {
  if (!browser) {
    return false;
  }
  Browser* source = browser->GetBrowserForMigrationOnly();
  if (!source) {
    return false;
  }
  DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(source);
  if (context.viewport_id.empty()) {
    context = DisplayContextRegistry::GetInstance()->ForOwner(source);
  }
  if (context.viewport_id.empty() || !context.profile) {
    return false;
  }

  // From this point Tangent owns the command. Every failure is a handled
  // no-op; falling through to Chromium would violate the active context and
  // can reopen a native-profile tab behind a foreign-profile space.
  Browser* owner = context.owner_browser;
  if (!owner || owner->profile() != context.profile ||
      context.space_id.empty()) {
    return true;
  }
  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(context.space_id);
  if (!space || space->profile_key != context.profile_key) {
    return true;
  }

  TangentWorkspaceModel* workspace = TangentWorkspaceModel::GetInstance();
  std::optional<proto::ClosedEntrySnapshot> closed =
      workspace->MostRecentClosedEntry(context.profile_key, context.space_id);
  if (!closed) {
    return true;
  }
  const proto::TabSnapshot& tab = closed->tab();
  const base::Uuid tab_id = base::Uuid::ParseLowercase(tab.tab_uuid());
  if (!tab_id.is_valid()) {
    return true;
  }
  if (TangentTabId::FindByUuid(context.profile, tab_id)) {
    if (workspace->RemoveClosedEntry(closed->closed_entry_uuid())) {
      RuntimeClosedTabState::GetInstance()->Erase(closed->closed_entry_uuid());
    }
    return true;
  }
  std::vector<sessions::SerializedNavigationEntry> navigations =
      DecodeNavigations(tab);
  if (navigations.empty()) {
    return true;
  }

  RuntimeClosedTabState* runtime = RuntimeClosedTabState::GetInstance();
  scoped_refptr<content::SessionStorageNamespace> storage =
      runtime->StorageFor(closed->closed_entry_uuid());
  if (!storage && !tab.session_storage_namespace_id().empty()) {
    storage = context.profile->GetDefaultStoragePartition()
                  ->GetDOMStorageContext()
                  ->RecreateSessionStorage(tab.session_storage_namespace_id());
  }

  std::map<std::string, std::string> extra_data;
  extra_data.emplace(std::string(TangentTabId::kExtraDataKey), tab.tab_uuid());
  const int physical_index =
      std::min(static_cast<int>(closed->original_index()),
               owner->tab_strip_model()->count());
  content::WebContents* contents = chrome::AddRestoredTab(
      owner, navigations, physical_index, SelectedNavigation(tab, navigations),
      tab.extension_app_id(), /*group=*/std::nullopt, /*select=*/true,
      tab.pinned(), base::TimeTicks(),
      base::Time::FromDeltaSinceWindowsEpoch(
          base::Microseconds(tab.last_active_time_micros())),
      storage.get(), sessions::SerializedUserAgentOverride(), extra_data,
      /*from_session_restore=*/false, /*is_active_browser=*/true);
  if (!contents || !TangentTabId::Restore(contents, tab_id)) {
    return true;
  }

  SpaceTabEntry restored;
  restored.tab_id = tab_id;
  restored.session_id = sessions::SessionTabHelper::IdForTab(contents).id();
  restored.pinned = tab.pinned();
  restored.saved_guid = base::Uuid::ParseLowercase(tab.saved_guid());
  SpaceTabRegistry::RestoreEntry(context.profile_key, context.space_id,
                                 std::move(restored), closed->original_index());

  if (!tab.opener_tab_uuid().empty()) {
    const base::Uuid opener_id =
        base::Uuid::ParseLowercase(tab.opener_tab_uuid());
    content::WebContents* opener =
        TangentTabId::FindByUuid(context.profile, opener_id);
    const int restored_index =
        owner->tab_strip_model()->GetIndexOfWebContents(contents);
    if (opener && restored_index != TabStripModel::kNoTab) {
      owner->tab_strip_model()->SetOpenerOfTabAt(
          restored_index, tabs::TabInterface::GetFromContents(opener));
    }
  }

  if (workspace->RemoveClosedEntry(closed->closed_entry_uuid())) {
    runtime->Erase(closed->closed_entry_uuid());
  }
  return true;
}

}  // namespace tangent
