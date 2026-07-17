// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

#include <algorithm>
#include <utility>
#include <vector>

#include "base/check.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/tab_group_sync/tab_group_sync_service_factory.h"
#include "components/saved_tab_groups/internal/saved_tab_group_model.h"
#include "components/saved_tab_groups/internal/tab_group_sync_service_impl.h"
#include "tangent/browser/session/tangent_session_restore.h"
#include "tangent/browser/spaces/space_registry.h"
#include "base/strings/utf_string_conversions.h"
#include "url/gurl.h"

namespace tangent {
namespace {

const char kBridgeUserDataKey[] = "tangent-saved-tab-bridge";

}  // namespace

// static
TangentSavedTabBridge* TangentSavedTabBridge::GetForProfile(Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return nullptr;
  }
  auto* existing = static_cast<TangentSavedTabBridge*>(
      profile->GetUserData(kBridgeUserDataKey));
  if (existing) {
    return existing;
  }
  auto bridge = std::unique_ptr<TangentSavedTabBridge>(
      new TangentSavedTabBridge(profile));
  auto* result = bridge.get();
  profile->SetUserData(kBridgeUserDataKey, std::move(bridge));
  return result;
}

TangentSavedTabBridge::TangentSavedTabBridge(Profile* profile)
    : profile_(profile),
      service_(tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile)) {
  if (!service_) {
    state_ = State::kDestroyed;
    return;
  }
  service_->AddObserver(this);
}

TangentSavedTabBridge::~TangentSavedTabBridge() {
  if (service_) {
    service_->RemoveObserver(this);
  }
}

void TangentSavedTabBridge::AddObserver(Observer* observer) {
  observers_.AddObserver(observer);
  if (ready()) {
    observer->OnTangentSavedTabsChanged();
  } else if (state_ == State::kDestroyed) {
    observer->OnTangentSavedTabsDestroyed();
  }
}

void TangentSavedTabBridge::RemoveObserver(Observer* observer) {
  observers_.RemoveObserver(observer);
}

std::optional<tab_groups::SavedTabGroup>
TangentSavedTabBridge::GroupForSpace(const base::Uuid& space_id) const {
  GroupLookup lookup = LookupGroupForSpace(space_id);
  return lookup.state == LookupState::kFound ? std::move(lookup.group)
                                             : std::nullopt;
}

TangentSavedTabBridge::GroupLookup
TangentSavedTabBridge::LookupGroupForSpace(const base::Uuid& space_id) const {
  if (!ready() || !space_id.is_valid() || !service_) {
    return {};
  }
  GroupLookup result;
  for (const tab_groups::SavedTabGroup* group : service_->ReadAllGroups()) {
    if (!group || group->tangent_space_id() != space_id) {
      continue;
    }
    // Duplicate groups claiming one space are corrupt input. Fail closed
    // instead of choosing based on service ordering.
    if (result.state == LookupState::kFound) {
      return GroupLookup{LookupState::kConflict, std::nullopt};
    }
    result.state = LookupState::kFound;
    result.group = *group;
  }
  return result;
}

std::optional<TangentSavedTabBridge::Row>
TangentSavedTabBridge::RowForSavedId(const base::Uuid& space_id,
                                     const base::Uuid& saved_id) const {
  GroupLookup lookup = LookupGroupForSpace(space_id);
  if (lookup.state == LookupState::kConflict) {
    return std::nullopt;
  }
  std::optional<tab_groups::SavedTabGroup> group = std::move(lookup.group);
  const tab_groups::SavedTabGroupTab* tab =
      group ? group->GetTab(saved_id) : nullptr;
  return tab ? std::optional<Row>(Row{group->saved_guid(), *tab})
             : std::nullopt;
}

std::optional<TangentSavedTabBridge::Row>
TangentSavedTabBridge::RowForTabId(const base::Uuid& space_id,
                                   const base::Uuid& tab_id) const {
  GroupLookup lookup = LookupGroupForSpace(space_id);
  if (lookup.state == LookupState::kConflict) {
    return std::nullopt;
  }
  std::optional<tab_groups::SavedTabGroup> group = std::move(lookup.group);
  if (!group) {
    return std::nullopt;
  }
  const tab_groups::SavedTabGroupTab* match = nullptr;
  for (const tab_groups::SavedTabGroupTab& tab : group->saved_tabs()) {
    if (tab.tangent_tab_id() != tab_id) {
      continue;
    }
    if (match) {
      return std::nullopt;
    }
    match = &tab;
  }
  return match ? std::optional<Row>(Row{group->saved_guid(), *match})
               : std::nullopt;
}

std::optional<base::Uuid> TangentSavedTabBridge::AddRow(
    const base::Uuid& space_id,
    const std::string& space_name,
    const GURL& url,
    const std::u16string& title,
    std::optional<size_t> position,
    const base::Uuid& tab_id) {
  if (!ready() || !space_id.is_valid() || !tab_id.is_valid() ||
      !url.is_valid() || !service_ || !model()) {
    return std::nullopt;
  }
  GroupLookup lookup = LookupGroupForSpace(space_id);
  if (lookup.state == LookupState::kConflict) {
    return std::nullopt;
  }
  std::optional<tab_groups::SavedTabGroup> group = std::move(lookup.group);
  for (const tab_groups::SavedTabGroup* candidate : service_->ReadAllGroups()) {
    if (!candidate) {
      continue;
    }
    for (const tab_groups::SavedTabGroupTab& candidate_tab :
         candidate->saved_tabs()) {
      if (candidate_tab.tangent_tab_id() != tab_id) {
        continue;
      }
      return candidate->tangent_space_id() == space_id
                 ? std::optional<base::Uuid>(candidate_tab.saved_tab_guid())
                 : std::nullopt;
    }
  }
  if (group && group->is_shared_tab_group()) {
    // Tangent local metadata is intentionally not written to the shared-data
    // bridge. Backing groups cannot be shared until that storage is extended.
    return std::nullopt;
  }
  const base::Uuid saved_id = base::Uuid::GenerateRandomV4();
  if (!group) {
    const base::Uuid group_id = base::Uuid::GenerateRandomV4();
    tab_groups::SavedTabGroupTab tab(
        url, title, group_id, /*position=*/0, saved_id,
        /*local_tab_id=*/std::nullopt, /*creator_cache_guid=*/std::nullopt,
        /*last_updater_cache_guid=*/std::nullopt,
        /*creation_time=*/std::nullopt, /*update_time=*/std::nullopt,
        /*favicon=*/std::nullopt, /*is_pending_ntp=*/false, tab_id,
        /*tangent_unloaded_favorite=*/std::nullopt);
    tab_groups::SavedTabGroup new_group(
        base::UTF8ToUTF16(space_name), tab_groups::TabGroupColorId::kGrey,
        std::vector<tab_groups::SavedTabGroupTab>{std::move(tab)},
        /*position=*/std::nullopt, group_id);
    new_group.SetTangentSpaceId(space_id);
    service_->AddGroup(std::move(new_group));
    return saved_id;
  }
  const size_t insertion =
      std::min(position.value_or(group->saved_tabs().size()),
               group->saved_tabs().size());
  tab_groups::SavedTabGroupTab tab(
      url, title, group->saved_guid(), insertion, saved_id,
      /*local_tab_id=*/std::nullopt, /*creator_cache_guid=*/std::nullopt,
      /*last_updater_cache_guid=*/std::nullopt,
      /*creation_time=*/std::nullopt, /*update_time=*/std::nullopt,
      /*favicon=*/std::nullopt, /*is_pending_ntp=*/false, tab_id,
      /*tangent_unloaded_favorite=*/std::nullopt);
  model()->AddTabToGroupLocally(group->saved_guid(), std::move(tab));
  return saved_id;
}

bool TangentSavedTabBridge::SetUnloadedFavorite(
    const base::Uuid& space_id,
    const base::Uuid& saved_id,
    std::optional<bool> favorite) {
  std::optional<Row> row = RowForSavedId(space_id, saved_id);
  if (!row || !model() ||
      row->tab.tangent_unloaded_favorite() == favorite) {
    return row.has_value();
  }
  if (!model()->SetTangentUnloadedFavorite(row->group_id, saved_id,
                                            favorite)) {
    return false;
  }
  NotifyChanged();
  return true;
}

bool TangentSavedTabBridge::RemoveRow(const base::Uuid& space_id,
                                      const base::Uuid& saved_id) {
  std::optional<Row> row = RowForSavedId(space_id, saved_id);
  if (!row || !model()) {
    return false;
  }
  model()->RemoveTabFromGroupLocally(row->group_id, saved_id);
  return true;
}

bool TangentSavedTabBridge::BeginUnload(const base::Uuid& space_id,
                                        const base::Uuid& saved_id,
                                        const base::Uuid& tab_id,
                                        bool favorite) {
  std::optional<Row> row = RowForSavedId(space_id, saved_id);
  if (!row || row->tab.tangent_tab_id() != tab_id) {
    return false;
  }
  pending_unloads_[tab_id] = PendingUnload{space_id, saved_id, favorite};
  return true;
}

void TangentSavedTabBridge::CommitUnload(const base::Uuid& tab_id) {
  auto pending = pending_unloads_.find(tab_id);
  if (pending == pending_unloads_.end()) {
    return;
  }
  const PendingUnload intent = pending->second;
  pending_unloads_.erase(pending);
  SetUnloadedFavorite(intent.space_id, intent.saved_id, intent.favorite);
}

void TangentSavedTabBridge::CancelUnload(const base::Uuid& tab_id) {
  pending_unloads_.erase(tab_id);
}

void TangentSavedTabBridge::OnInitialized() {
  state_ = State::kReady;
  MigrateLegacyMetadata();
  NotifyChanged();
}

void TangentSavedTabBridge::OnWillBeDestroyed() {
  pending_unloads_.clear();
  service_ = nullptr;
  state_ = State::kDestroyed;
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsDestroyed();
  }
}

void TangentSavedTabBridge::OnTabGroupAdded(
    const tab_groups::SavedTabGroup& group,
    tab_groups::TriggerSource source) {
  NormalizeGroup(group);
  NotifyChanged();
}
void TangentSavedTabBridge::OnTabGroupUpdated(
    const tab_groups::SavedTabGroup& group,
    tab_groups::TriggerSource source) {
  NormalizeGroup(group);
  NotifyChanged();
}
void TangentSavedTabBridge::OnTabGroupRemoved(
    const base::Uuid& sync_id,
    tab_groups::TriggerSource source) {
  NotifyChanged();
}
void TangentSavedTabBridge::OnTabGroupMigrated(
    const tab_groups::SavedTabGroup& new_group,
    const base::Uuid& old_sync_id,
    tab_groups::TriggerSource source) {
  // Sharing strips Tangent's local metadata. Do not silently retarget the
  // space; the now-shared group is no longer a valid Tangent backing group.
  NotifyChanged();
}
void TangentSavedTabBridge::OnTabGroupsReordered(
    tab_groups::TriggerSource source) {
  NotifyChanged();
}

tab_groups::SavedTabGroupModel* TangentSavedTabBridge::model() const {
  if (!service_) {
    return nullptr;
  }
  return static_cast<tab_groups::TabGroupSyncServiceImpl*>(service_)->GetModel();
}

void TangentSavedTabBridge::MigrateLegacyMetadata() {
  if (!ready() || !model()) {
    return;
  }
  const std::string profile_key = profile_->GetBaseName().AsUTF8Unsafe();
  const std::vector<SavedTabMigrationRecord> migration_records =
      TangentSessionRestoreCoordinator::GetInstance()
          ->SavedTabMigrationRecords(profile_key);
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key != profile_key) {
      continue;
    }
    const base::Uuid space_id = base::Uuid::ParseLowercase(
        SpaceRegistry::IdToString(space.id));
    GroupLookup lookup = LookupGroupForSpace(space_id);
    if (lookup.state == LookupState::kConflict) {
      continue;
    }
    std::optional<tab_groups::SavedTabGroup> group = std::move(lookup.group);
    if (!group) {
      base::Uuid legacy_id;
      auto record = std::ranges::find_if(
          migration_records, [&](const SavedTabMigrationRecord& candidate) {
            return candidate.space_id == space_id;
          });
      if (record != migration_records.end()) {
        legacy_id = record->group_id;
      } else {
        legacy_id = base::Uuid::ParseLowercase(
            SpaceRegistry::GetInstance()->TakeLegacySavedGroupGuid(
                SpaceRegistry::IdToString(space.id)));
      }
      group = legacy_id.is_valid() ? service_->GetGroup(legacy_id)
                                   : std::nullopt;
      if (group && !group->is_shared_tab_group() &&
          model()->BindTangentSpaceId(group->saved_guid(), space_id)) {
        group = service_->GetGroup(group->saved_guid());
      } else {
        group.reset();
      }
    }
    if (!group || group->is_shared_tab_group()) {
      continue;
    }
    for (const tab_groups::SavedTabGroupTab& row : group->saved_tabs()) {
      auto record = std::ranges::find_if(
          migration_records, [&](const SavedTabMigrationRecord& candidate) {
            return candidate.space_id == space_id &&
                   candidate.group_id == group->saved_guid() &&
                   candidate.saved_id == row.saved_tab_guid();
          });
      const base::Uuid tab_id =
          row.tangent_tab_id().value_or(
              record != migration_records.end()
                  ? record->tab_id
                  : base::Uuid::GenerateRandomV4());
      if (!model()->BindTangentTabId(group->saved_guid(),
                                     row.saved_tab_guid(), tab_id)) {
        continue;
      }
      if (!row.tangent_unloaded_favorite().has_value() &&
          record != migration_records.end() &&
          record->unloaded_favorite.has_value()) {
        model()->SetTangentUnloadedFavorite(
            group->saved_guid(), row.saved_tab_guid(),
            record->unloaded_favorite);
      }
    }
  }
  for (const tab_groups::SavedTabGroup* group : service_->ReadAllGroups()) {
    if (group && group->tangent_space_id().has_value()) {
      NormalizeGroup(*group);
    }
  }
}

void TangentSavedTabBridge::NormalizeGroup(
    const tab_groups::SavedTabGroup& group) {
  if (!ready() || !model() || group.is_shared_tab_group() ||
      !group.tangent_space_id().has_value()) {
    return;
  }
  const base::Uuid group_id = group.saved_guid();
  for (const tab_groups::SavedTabGroupTab& row : group.saved_tabs()) {
    if (!row.tangent_tab_id().has_value()) {
      model()->BindTangentTabId(group_id, row.saved_tab_guid(),
                                base::Uuid::GenerateRandomV4());
    }
  }
}

void TangentSavedTabBridge::NotifyChanged() {
  if (!ready()) {
    return;
  }
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsChanged();
  }
}

}  // namespace tangent
