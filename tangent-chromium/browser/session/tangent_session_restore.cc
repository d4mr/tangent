// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_restore.h"

#include <algorithm>
#include <map>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/check_op.h"
#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/raw_ptr.h"
#include "base/notreached.h"
#include "base/pickle.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/tab_group_sync/tab_group_sync_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/tabs/tab_group_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tab_groups/tab_group_color.h"
#include "components/tab_groups/tab_group_id.h"
#include "components/tab_groups/tab_group_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_group.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/dom_storage_context.h"
#include "content/public/browser/session_storage_namespace.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/session/tangent_session_store.h"
#include "tangent/browser/session/tangent_workspace_model.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/workspace_restore_plan.h"
#include "third_party/blink/public/common/user_agent/user_agent_metadata.h"
#include "ui/base/page_transition_types.h"
#include "url/gurl.h"

namespace tangent {

namespace {

std::vector<sessions::SerializedNavigationEntry>
DecodeNavigations(const proto::TabSnapshot &tab) {
  std::vector<sessions::SerializedNavigationEntry> navigations;
  navigations.reserve(tab.navigations_size());
  bool decode_failed = false;
  for (const proto::NavigationSnapshot &saved : tab.navigations()) {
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
    const proto::TabSnapshot &tab,
    const std::vector<sessions::SerializedNavigationEntry> &navigations) {
  auto exact = std::ranges::find_if(navigations, [&](const auto &navigation) {
    return navigation.index() == tab.selected_navigation_index();
  });
  if (exact != navigations.end()) {
    return static_cast<int>(exact - navigations.begin());
  }
  return std::clamp(tab.selected_navigation_index(), 0,
                    static_cast<int>(navigations.size()) - 1);
}

workspace::RestoreTabLifecycle
RestoreLifecycleOf(const proto::TabSnapshot &tab) {
  switch (tab.lifecycle()) {
  case proto::TAB_LIFECYCLE_UNSPECIFIED:
    return workspace::RestoreTabLifecycle::kLegacyUnspecified;
  case proto::TAB_LIFECYCLE_LIVE:
    return workspace::RestoreTabLifecycle::kLive;
  case proto::TAB_LIFECYCLE_SAVED_UNLOADED:
    return workspace::RestoreTabLifecycle::kSavedUnloaded;
  case proto::TAB_LIFECYCLE_CLOSED:
    return workspace::RestoreTabLifecycle::kClosed;
  default:
    NOTREACHED();
  }
}

} // namespace

TangentSessionRestoreCoordinator::TangentSessionRestoreCoordinator() = default;
TangentSessionRestoreCoordinator::~TangentSessionRestoreCoordinator() = default;

// static
TangentSessionRestoreCoordinator *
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
  TangentSessionStore *store = TangentSessionStore::GetInstance();
  cutover_active_ = store->HasAuthoritativeCutover();
  std::optional<proto::WorkspaceSnapshot> latest = store->LoadLatest();
  if (latest) {
    migration_snapshot_ = *latest;
  }
  if (latest && latest->migration_state() == "authoritative") {
    snapshot_ = std::move(latest);
    // Migration compatibility: authoritative generations written before the
    // marker landed establish the same monotonic cutover after their first
    // successful read.
    cutover_active_ = store->MarkAuthoritativeCutover();
  }
}

std::vector<SavedTabMigrationRecord>
TangentSessionRestoreCoordinator::SavedTabMigrationRecords(
    const std::string &profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureLoaded();
  std::vector<SavedTabMigrationRecord> records;
  if (!migration_snapshot_) {
    return records;
  }
  std::map<std::string, base::Uuid> group_by_space;
  for (const proto::SpaceSnapshot &space : migration_snapshot_->spaces()) {
    if (space.profile_key() != profile_key) {
      continue;
    }
    const base::Uuid space_id = base::Uuid::ParseLowercase(space.space_uuid());
    const base::Uuid group_id =
        base::Uuid::ParseLowercase(space.saved_group_guid());
    if (space_id.is_valid() && group_id.is_valid()) {
      group_by_space.emplace(space.space_uuid(), group_id);
    }
  }
  for (const proto::TabSnapshot &tab : migration_snapshot_->tabs()) {
    if (tab.profile_key() != profile_key || tab.saved_guid().empty()) {
      continue;
    }
    auto group = group_by_space.find(tab.space_uuid());
    const base::Uuid space_id = base::Uuid::ParseLowercase(tab.space_uuid());
    const base::Uuid saved_id = base::Uuid::ParseLowercase(tab.saved_guid());
    const base::Uuid tab_id = base::Uuid::ParseLowercase(tab.tab_uuid());
    if (group == group_by_space.end() || !space_id.is_valid() ||
        !saved_id.is_valid() || !tab_id.is_valid()) {
      continue;
    }
    const std::optional<bool> favorite =
        tab.lifecycle() == proto::TAB_LIFECYCLE_SAVED_UNLOADED
            ? std::optional<bool>(tab.pinned())
            : std::nullopt;
    records.push_back(SavedTabMigrationRecord{
        profile_key, space_id, group->second, saved_id, tab_id, favorite});
  }
  return records;
}

bool TangentSessionRestoreCoordinator::OwnsRegularSession(Profile *profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureLoaded();
  return profile && !profile->IsOffTheRecord() && cutover_active_;
}

bool TangentSessionRestoreCoordinator::HasRestoredProfile(Profile *profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return false;
  }
  EnsureLoaded();
  return restored_profiles_.contains(profile->GetBaseName().AsUTF8Unsafe());
}

bool TangentSessionRestoreCoordinator::RestoreProfileIntoSpaceHosts(
    Profile *profile, SpaceHostResolver resolve_host) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !resolve_host || !OwnsRegularSession(profile) || !snapshot_) {
    return false;
  }
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  if (!restored_profiles_.insert(profile_key).second) {
    return true;
  }
  bool restore_succeeded = false;
  base::ScopedClosureRunner allow_retry(base::BindOnce(
      [](std::set<std::string> *restored_profiles,
         const std::string &profile_key, bool *restore_succeeded) {
        if (!*restore_succeeded) {
          restored_profiles->erase(profile_key);
        }
      },
      &restored_profiles_, profile_key, &restore_succeeded));

  std::string validation_error;
  if (!TangentWorkspaceModel::ValidateSnapshotForTesting(*snapshot_,
                                                         &validation_error)) {
    return false;
  }

  std::map<std::string, const proto::TabSnapshot *> tabs_by_id;
  std::map<std::string, bool> materialize_by_id;
  std::vector<workspace::RestoreTabRecord> restore_tabs;
  restore_tabs.reserve(snapshot_->tabs_size());
  for (const proto::TabSnapshot &tab : snapshot_->tabs()) {
    const base::Uuid saved_guid = base::Uuid::ParseLowercase(tab.saved_guid());
    const bool has_navigation_recovery =
        tab.navigations_size() > 0 || GURL(tab.fallback_url()).is_valid();
    std::optional<bool> materialize = workspace::PlanTabMaterialization(
        RestoreLifecycleOf(tab), saved_guid.is_valid(),
        has_navigation_recovery);
    if (!materialize) {
      return false;
    }
    restore_tabs.push_back(
        {tab.tab_uuid(), tab.profile_key(), tab.space_uuid(), *materialize});
    materialize_by_id.emplace(tab.tab_uuid(), *materialize);
    if (tab.profile_key() == profile_key &&
        !tabs_by_id.emplace(tab.tab_uuid(), &tab).second) {
      return false;
    }
  }

  std::vector<workspace::RestoreSpaceRecord> restore_spaces;
  restore_spaces.reserve(snapshot_->spaces_size());
  for (const proto::SpaceSnapshot &space : snapshot_->spaces()) {
    std::vector<std::string> ordered_ids(space.ordered_tab_uuids().begin(),
                                         space.ordered_tab_uuids().end());
    restore_spaces.push_back(
        {space.space_uuid(), space.profile_key(), std::move(ordered_ids)});
  }
  std::optional<std::vector<workspace::RestorePlacement>> placement_plan =
      workspace::PlanProfileRestore(profile_key, restore_spaces, restore_tabs);
  if (!placement_plan) {
    return false;
  }

  struct PreparedTab {
    raw_ptr<const proto::TabSnapshot> source = nullptr;
    base::Uuid tab_id;
    std::vector<sessions::SerializedNavigationEntry> navigations;
    int selected_navigation = 0;
    std::optional<tab_groups::TabGroupId> group_id;
    sessions::SerializedUserAgentOverride user_agent;
  };
  struct PreparedGroup {
    raw_ptr<const proto::TabGroupSnapshot> source = nullptr;
    tab_groups::TabGroupId runtime_id = tab_groups::TabGroupId::GenerateNew();
  };
  struct PreparedSplit {
    raw_ptr<const proto::SplitSnapshot> source = nullptr;
    split_tabs::SplitTabId runtime_id = split_tabs::SplitTabId::GenerateNew();
  };
  struct PreparedSpace {
    raw_ptr<const proto::SpaceSnapshot> source = nullptr;
    raw_ptr<Browser> host = nullptr;
    std::vector<PreparedTab> tabs;
    std::vector<PreparedGroup> groups;
    std::vector<PreparedSplit> splits;
    std::map<std::string, tab_groups::TabGroupId> group_ids;
    std::string active_tab_id;
  };

  std::vector<PreparedSpace> prepared_spaces;
  std::set<Browser *> resolved_hosts;
  for (const proto::SpaceSnapshot &space : snapshot_->spaces()) {
    if (space.profile_key() != profile_key) {
      continue;
    }
    std::vector<const proto::TabSnapshot *> live_tabs;
    for (const workspace::RestorePlacement &placement : *placement_plan) {
      if (placement.space_id != space.space_uuid()) {
        continue;
      }
      auto tab = tabs_by_id.find(placement.tab_id);
      if (tab == tabs_by_id.end() || !materialize_by_id.at(placement.tab_id)) {
        return false;
      }
      live_tabs.push_back(tab->second);
    }
    if (live_tabs.empty()) {
      continue;
    }

    Browser *host = resolve_host.Run(space.space_uuid(), profile);
    const InternalBrowserInfo *host_info =
        host ? GetInternalBrowserInfo(host->session_id().id()) : nullptr;
    if (!host || host->profile() != profile ||
        !resolved_hosts.insert(host).second || !host_info ||
        host_info->role != InternalBrowserRole::kSpace ||
        host_info->space_id != space.space_uuid() ||
        !host->tab_strip_model()->empty()) {
      // Authoritative restore constructs an empty final host. Merging with a
      // preexisting live model would choose between two authorities.
      return false;
    }

    PreparedSpace prepared;
    prepared.source = &space;
    prepared.host = host;
    workspace::NativeRestoreSpaceRecord native;
    for (const proto::TabGroupSnapshot &group : space.tab_groups()) {
      PreparedGroup prepared_group;
      prepared_group.source = &group;
      if (!prepared.group_ids
               .emplace(group.restore_id(), prepared_group.runtime_id)
               .second) {
        return false;
      }
      prepared.groups.push_back(std::move(prepared_group));
      native.groups.push_back({group.restore_id()});
    }
    for (const proto::TabSnapshot *tab : live_tabs) {
      native.tabs.push_back(workspace::NativeRestoreTabRecord{
          tab->tab_uuid(), tab->pinned(), tab->group_restore_id(),
          tab->opener_tab_uuid()});

      PreparedTab prepared_tab;
      prepared_tab.source = tab;
      prepared_tab.tab_id = base::Uuid::ParseLowercase(tab->tab_uuid());
      prepared_tab.navigations = DecodeNavigations(*tab);
      if (!prepared_tab.tab_id.is_valid() || prepared_tab.navigations.empty()) {
        return false;
      }
      prepared_tab.selected_navigation =
          SelectedNavigation(*tab, prepared_tab.navigations);
      if (!tab->group_restore_id().empty()) {
        auto group = prepared.group_ids.find(tab->group_restore_id());
        if (group == prepared.group_ids.end()) {
          return false;
        }
        prepared_tab.group_id = group->second;
      }
      prepared_tab.user_agent.ua_string_override = tab->user_agent_override();
      if (tab->has_user_agent_metadata_override()) {
        if (tab->user_agent_override().empty()) {
          return false;
        }
        prepared_tab.user_agent.opaque_ua_metadata_override =
            tab->user_agent_metadata_override();
        if (!blink::UserAgentMetadata::Demarshal(
                prepared_tab.user_agent.opaque_ua_metadata_override)) {
          return false;
        }
      }
      prepared.tabs.push_back(std::move(prepared_tab));
    }
    for (const proto::SplitSnapshot &split : space.splits()) {
      native.splits.push_back(
          {split.primary_tab_uuid(), split.secondary_tab_uuid()});
      PreparedSplit prepared_split;
      prepared_split.source = &split;
      prepared.splits.push_back(std::move(prepared_split));
    }
    prepared.active_tab_id = space.active_tab_uuid();
    if (prepared.active_tab_id.empty() && snapshot_->schema_version() < 3) {
      auto viewport = std::ranges::find_if(
          snapshot_->viewports(), [&](const proto::ViewportSnapshot &value) {
            return value.displayed_space_uuid() == space.space_uuid() &&
                   !value.selected_tab_uuid().empty();
          });
      prepared.active_tab_id = viewport == snapshot_->viewports().end()
                                   ? live_tabs.front()->tab_uuid()
                                   : viewport->selected_tab_uuid();
    }
    native.active_tab_id = prepared.active_tab_id;
    if (!workspace::PlanNativeRestore(native)) {
      return false;
    }
    prepared_spaces.push_back(std::move(prepared));
  }

  TangentWorkspaceModel *workspace_model = TangentWorkspaceModel::GetInstance();
  workspace_model->BeginRestoreBatch();
  base::ScopedClosureRunner finish_restore(
      base::BindOnce(&TangentWorkspaceModel::EndRestoreBatch,
                     base::Unretained(workspace_model)));

  // Pass one creates every page directly in its final host. Group membership
  // is supplied at insertion, matching Chromium's stock restore path.
  for (PreparedSpace &space : prepared_spaces) {
    TabStripModel *model = space.host->tab_strip_model();
    for (PreparedTab &tab : space.tabs) {
      const proto::TabSnapshot &source = *tab.source;
      scoped_refptr<content::SessionStorageNamespace> storage_namespace;
      if (!source.session_storage_namespace_id().empty()) {
        storage_namespace =
            profile->GetDefaultStoragePartition()
                ->GetDOMStorageContext()
                ->RecreateSessionStorage(source.session_storage_namespace_id());
      }
      std::map<std::string, std::string> extra_data;
      extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                         source.tab_uuid());
      content::WebContents *contents = chrome::AddRestoredTab(
          space.host, tab.navigations, model->count(), tab.selected_navigation,
          source.extension_app_id(), tab.group_id,
          /*select=*/false, source.pinned(), base::TimeTicks(),
          base::Time::FromDeltaSinceWindowsEpoch(
              base::Microseconds(source.last_active_time_micros())),
          storage_namespace.get(), tab.user_agent, extra_data,
          /*from_session_restore=*/true,
          /*is_active_browser=*/false);
      CHECK(contents);
      const base::Uuid *restored_id = TangentTabId::Get(contents);
      CHECK(restored_id);
      CHECK_EQ(*restored_id, tab.tab_id);
    }
    CHECK_EQ(model->count(), static_cast<int>(space.tabs.size()));
    for (size_t index = 0; index < space.tabs.size(); ++index) {
      const base::Uuid *id = TangentTabId::Get(model->GetWebContentsAt(index));
      CHECK(id);
      CHECK_EQ(*id, space.tabs[index].tab_id);
    }
  }

  // Pass two installs native topology only after every referenced tab exists.
  for (PreparedSpace &space : prepared_spaces) {
    TabStripModel *model = space.host->tab_strip_model();
    const auto index_for_id = [&](std::string_view tab_id) {
      const base::Uuid id = base::Uuid::ParseLowercase(tab_id);
      content::WebContents *contents = TangentTabId::FindInModel(model, id);
      CHECK(contents);
      const int index = model->GetIndexOfWebContents(contents);
      CHECK_NE(index, TabStripModel::kNoTab);
      return index;
    };

    for (const PreparedSplit &split : space.splits) {
      const int primary = index_for_id(split.source->primary_tab_uuid());
      const int secondary = index_for_id(split.source->secondary_tab_uuid());
      CHECK_EQ(primary + 1, secondary);
      const split_tabs::SplitTabLayout layout =
          split.source->layout() == proto::SPLIT_LAYOUT_STACKED
              ? split_tabs::SplitTabLayout::kStacked
              : split_tabs::SplitTabLayout::kSideBySide;
      model->RestoreSplit(
          split.runtime_id, {primary, secondary},
          split_tabs::SplitTabVisualData(layout, split.source->ratio()));
    }

    tab_groups::TabGroupSyncService *group_service =
        tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile);
    for (const PreparedGroup &group : space.groups) {
      const tab_groups::TabGroupColorId color =
          static_cast<tab_groups::TabGroupColorId>(group.source->color());
      model->ChangeTabGroupVisuals(group.runtime_id,
                                   tab_groups::TabGroupVisualData(
                                       base::UTF8ToUTF16(group.source->title()),
                                       color, group.source->collapsed()));
      if (group_service && !group.source->saved_guid().empty()) {
        group_service->ConnectLocalTabGroup(
            base::Uuid::ParseLowercase(group.source->saved_guid()),
            group.runtime_id,
            tab_groups::OpeningSource::kConnectOnSessionRestore);
      }
    }

    model->ActivateTabAt(index_for_id(space.active_tab_id));
    for (const PreparedTab &tab : space.tabs) {
      if (tab.source->opener_tab_uuid().empty()) {
        continue;
      }
      const int child = index_for_id(tab.source->tab_uuid());
      const int opener = index_for_id(tab.source->opener_tab_uuid());
      model->SetOpenerOfTabAt(child, model->GetTabAtIndex(opener));
    }

    // Final assertions are deliberately against Chromium's authorities, not
    // against the prepared snapshot alone.
    CHECK_EQ(model->count(), static_cast<int>(space.tabs.size()));
    const base::Uuid *active_id =
        TangentTabId::Get(model->GetActiveWebContents());
    CHECK(active_id);
    CHECK_EQ(active_id->AsLowercaseString(), space.active_tab_id);
    for (size_t index = 0; index < space.tabs.size(); ++index) {
      const PreparedTab &tab = space.tabs[index];
      CHECK_EQ(index_for_id(tab.source->tab_uuid()), static_cast<int>(index));
      CHECK_EQ(model->IsTabPinned(index), tab.source->pinned());
      CHECK(model->GetTabGroupForTab(index) == tab.group_id);
      tabs::TabInterface *opener = model->GetOpenerOfTabAt(index);
      if (tab.source->opener_tab_uuid().empty()) {
        CHECK(!opener);
      } else {
        CHECK(opener);
        CHECK_EQ(TangentTabId::Get(opener->GetContents())->AsLowercaseString(),
                 tab.source->opener_tab_uuid());
      }
    }
    for (const PreparedGroup &group : space.groups) {
      const TabGroup *restored =
          model->group_model()->GetTabGroup(group.runtime_id);
      CHECK(restored);
      CHECK_EQ(restored->visual_data()->title(),
               base::UTF8ToUTF16(group.source->title()));
      CHECK_EQ(restored->visual_data()->color(),
               static_cast<tab_groups::TabGroupColorId>(group.source->color()));
      CHECK_EQ(restored->visual_data()->is_collapsed(),
               group.source->collapsed());
    }
    for (const PreparedSplit &split : space.splits) {
      split_tabs::SplitTabData *restored =
          model->GetSplitData(split.runtime_id);
      CHECK(restored);
      const std::vector<tabs::TabInterface *> members = restored->ListTabs();
      CHECK_EQ(members.size(), 2u);
      const base::Uuid *primary_id =
          TangentTabId::Get(members[0]->GetContents());
      const base::Uuid *secondary_id =
          TangentTabId::Get(members[1]->GetContents());
      CHECK(primary_id);
      CHECK(secondary_id);
      CHECK_EQ(primary_id->AsLowercaseString(),
               split.source->primary_tab_uuid());
      CHECK_EQ(secondary_id->AsLowercaseString(),
               split.source->secondary_tab_uuid());
      const split_tabs::SplitTabLayout expected_layout =
          split.source->layout() == proto::SPLIT_LAYOUT_STACKED
              ? split_tabs::SplitTabLayout::kStacked
              : split_tabs::SplitTabLayout::kSideBySide;
      CHECK_EQ(restored->visual_data()->split_layout(), expected_layout);
      CHECK_EQ(restored->visual_data()->split_ratio(), split.source->ratio());
    }
  }
  restore_succeeded = true;
  return true;
}

bool OwnsRegularSession(Profile *profile) {
  return TangentSessionRestoreCoordinator::GetInstance()->OwnsRegularSession(
      profile);
}

bool HasRestoredTangentProfile(Profile *profile) {
  return TangentSessionRestoreCoordinator::GetInstance()->HasRestoredProfile(
      profile);
}

bool RestoreTangentProfileIntoSpaceHosts(
    Profile *profile,
    TangentSessionRestoreCoordinator::SpaceHostResolver resolve_host) {
  return TangentSessionRestoreCoordinator::GetInstance()
      ->RestoreProfileIntoSpaceHosts(profile, std::move(resolve_host));
}

} // namespace tangent
