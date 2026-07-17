// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_workspace_model.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <map>
#include <set>
#include <string>
#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/pickle.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/apps/app_service/web_contents_app_id_utils.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/tab_group_sync/tab_group_sync_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_group_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/common/chrome_paths.h"
#include "components/saved_tab_groups/public/saved_tab_group.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/session_constants.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tab_groups/tab_group_color.h"
#include "components/tab_groups/tab_group_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_group.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/session_storage_namespace.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_session_store.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/workspace_restore_plan.h"
#include "third_party/blink/public/common/user_agent/user_agent_metadata.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {

namespace {

constexpr base::TimeDelta kMutationCoalesceDelay = base::Milliseconds(250);
constexpr size_t kMaxNavigationStateSize =
    std::numeric_limits<uint16_t>::max() - 1024;
constexpr size_t kMaxClosedEntries = 100;

Profile *ProfileForKey(std::string_view profile_key) {
  ProfileManager *manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager || profile_key.empty()) {
    return nullptr;
  }
  return manager->GetProfileByPath(
      manager->user_data_dir().AppendASCII(profile_key));
}

Browser *SpaceHostFor(Profile *profile, std::string_view space_id) {
  return profile && !space_id.empty()
             ? TangentPresenterManager::GetInstance()->GetSpaceBrowser(
                   std::string(space_id), profile)
             : nullptr;
}

void CaptureNavigations(content::WebContents *contents,
                        proto::TabSnapshot *tab) {
  content::NavigationController &controller = contents->GetController();
  const int current_index = controller.GetCurrentEntryIndex();
  tab->set_selected_navigation_index(current_index);
  const int min_index =
      std::max(current_index - sessions::gMaxPersistNavigationCount, 0);
  const int max_index =
      std::min(current_index + sessions::gMaxPersistNavigationCount,
               controller.GetEntryCount());
  const int pending_index = controller.GetPendingEntryIndex();
  for (int index = min_index; index < max_index; ++index) {
    content::NavigationEntry *entry = index == pending_index
                                          ? controller.GetPendingEntry()
                                          : controller.GetEntryAtIndex(index);
    if (!entry || entry->IsInitialEntry()) {
      continue;
    }
    sessions::SerializedNavigationEntry serialized =
        sessions::ContentSerializedNavigationBuilder::FromNavigationEntry(
            index, entry);
    base::Pickle pickle;
    serialized.WriteToPickle(kMaxNavigationStateSize, &pickle);
    proto::NavigationSnapshot *navigation = tab->add_navigations();
    navigation->set_original_index(index);
    navigation->set_pickle(pickle.AsStringView());
  }

  content::SessionStorageNamespace *storage =
      controller.GetDefaultSessionStorageNamespace();
  if (storage) {
    tab->set_session_storage_namespace_id(storage->id());
  }
}

void CaptureLiveTab(content::WebContents *contents, proto::TabSnapshot *tab) {
  if (!contents) {
    return;
  }
  tab->set_last_active_time_micros(contents->GetLastActiveTime()
                                       .ToDeltaSinceWindowsEpoch()
                                       .InMicroseconds());
  tab->set_extension_app_id(apps::GetAppIdForWebContents(contents));
  tab->set_fallback_url(contents->GetVisibleURL().spec());
  tab->set_fallback_title(base::UTF16ToUTF8(contents->GetTitle()));
  const blink::UserAgentOverride &user_agent = contents->GetUserAgentOverride();
  if (!user_agent.ua_string_override.empty()) {
    tab->set_user_agent_override(user_agent.ua_string_override);
    std::optional<std::string> metadata =
        blink::UserAgentMetadata::Marshal(user_agent.ua_metadata_override);
    if (metadata) {
      tab->set_user_agent_metadata_override(*metadata);
    }
  }
  CaptureNavigations(contents, tab);
}

std::vector<std::string>
LiveOrderedTabIds(const proto::WorkspaceSnapshot &snapshot,
                  const proto::SpaceSnapshot &space) {
  std::vector<std::string> result;
  for (const std::string &tab_id : space.ordered_tab_uuids()) {
    auto tab = std::ranges::find_if(snapshot.tabs(),
                                    [&](const proto::TabSnapshot &candidate) {
                                      return candidate.tab_uuid() == tab_id;
                                    });
    if (tab == snapshot.tabs().end() ||
        tab->lifecycle() == proto::TAB_LIFECYCLE_SAVED_UNLOADED) {
      continue;
    }
    result.push_back(tab_id);
  }
  return result;
}

bool SameSplits(const proto::SpaceSnapshot &left,
                const proto::SpaceSnapshot &right) {
  if (left.splits_size() != right.splits_size()) {
    return false;
  }
  for (int index = 0; index < left.splits_size(); ++index) {
    const proto::SplitSnapshot &left_split = left.splits(index);
    const proto::SplitSnapshot &right_split = right.splits(index);
    if (left_split.primary_tab_uuid() != right_split.primary_tab_uuid() ||
        left_split.secondary_tab_uuid() != right_split.secondary_tab_uuid() ||
        left_split.ratio() != right_split.ratio() ||
        left_split.active_pane() != right_split.active_pane() ||
        left_split.layout() != right_split.layout()) {
      return false;
    }
  }
  return true;
}

struct LogicalTabGroup {
  std::vector<std::string> members;
  std::string title;
  uint32_t color = 0;
  bool collapsed = false;
  std::string saved_guid;

  friend bool operator==(const LogicalTabGroup &,
                         const LogicalTabGroup &) = default;
};

std::optional<std::vector<LogicalTabGroup>>
LogicalTabGroups(const proto::WorkspaceSnapshot &snapshot,
                 const proto::SpaceSnapshot &space) {
  std::map<std::string, size_t> group_index;
  std::vector<LogicalTabGroup> groups;
  groups.reserve(space.tab_groups_size());
  for (const proto::TabGroupSnapshot &group : space.tab_groups()) {
    if (group.restore_id().empty() ||
        !group_index.emplace(group.restore_id(), groups.size()).second) {
      return std::nullopt;
    }
    groups.push_back(LogicalTabGroup{{},
                                     group.title(),
                                     group.color(),
                                     group.collapsed(),
                                     group.saved_guid()});
  }
  for (const std::string &tab_id : space.ordered_tab_uuids()) {
    auto tab = std::ranges::find_if(snapshot.tabs(), [&](const auto &value) {
      return value.tab_uuid() == tab_id;
    });
    if (tab == snapshot.tabs().end() || tab->group_restore_id().empty()) {
      continue;
    }
    auto group = group_index.find(tab->group_restore_id());
    if (group == group_index.end()) {
      return std::nullopt;
    }
    groups[group->second].members.push_back(tab_id);
  }
  if (std::ranges::any_of(
          groups, [](const auto &group) { return group.members.empty(); })) {
    return std::nullopt;
  }
  std::ranges::sort(groups, {}, &LogicalTabGroup::members);
  return groups;
}

bool SameTabGroups(const proto::WorkspaceSnapshot &left_snapshot,
                   const proto::SpaceSnapshot &left,
                   const proto::WorkspaceSnapshot &right_snapshot,
                   const proto::SpaceSnapshot &right) {
  return LogicalTabGroups(left_snapshot, left) ==
         LogicalTabGroups(right_snapshot, right);
}

bool SameArchive(const proto::SpaceSnapshot &left,
                 const proto::SpaceSnapshot &right) {
  if (left.archive_size() != right.archive_size()) {
    return false;
  }
  for (int index = 0; index < left.archive_size(); ++index) {
    const proto::ArchiveSnapshot &left_entry = left.archive(index);
    const proto::ArchiveSnapshot &right_entry = right.archive(index);
    if (left_entry.url() != right_entry.url() ||
        left_entry.title() != right_entry.title() ||
        left_entry.favicon_png() != right_entry.favicon_png()) {
      return false;
    }
  }
  return true;
}

} // namespace

TangentWorkspaceModel::TangentWorkspaceModel() = default;
TangentWorkspaceModel::~TangentWorkspaceModel() = default;

// static
TangentWorkspaceModel *TangentWorkspaceModel::GetInstance() {
  static base::NoDestructor<TangentWorkspaceModel> model;
  return model.get();
}

void TangentWorkspaceModel::EnsureStoreLoaded() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (store_loaded_) {
    return;
  }
  store_loaded_ = true;
  std::optional<proto::WorkspaceSnapshot> latest =
      TangentSessionStore::GetInstance()->LoadLatest();
  if (latest && (latest->migration_state() == "legacy" ||
                 latest->migration_state() == "shadow_valid" ||
                 latest->migration_state() == "authoritative")) {
    migration_state_ = latest->migration_state();
    closed_entries_.assign(latest->closed_entries().begin(),
                           latest->closed_entries().end());
    if (closed_entries_.size() > kMaxClosedEntries) {
      closed_entries_.resize(kMaxClosedEntries);
    }
    loaded_snapshot_ = std::move(latest);
  }
}

std::optional<proto::ClosedEntrySnapshot>
TangentWorkspaceModel::RecordClosedTab(TabStripModel *tab_strip_model,
                                       content::WebContents *contents,
                                       int model_index,
                                       std::string_view reason) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!tab_strip_model || !contents || model_index < 0 ||
      model_index >= tab_strip_model->count()) {
    return std::nullopt;
  }
  EnsureStoreLoaded();

  Profile *profile = Profile::FromBrowserContext(contents->GetBrowserContext());
  if (!profile || profile->IsOffTheRecord()) {
    return std::nullopt;
  }
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents);
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();

  tabs::TabInterface *tab_interface =
      tabs::TabInterface::GetFromContents(contents);
  BrowserWindowInterface *owning_window =
      tab_interface ? tab_interface->GetBrowserWindowInterface() : nullptr;
  Browser *owner =
      owning_window ? owning_window->GetBrowserForMigrationOnly() : nullptr;
  if (!owner || owning_window->GetTabStripModel() != tab_strip_model) {
    return std::nullopt;
  }
  const InternalBrowserInfo *owner_info =
      GetInternalBrowserInfo(owner->session_id().id());
  if (!owner_info || owner_info->role != InternalBrowserRole::kSpace) {
    return std::nullopt;
  }
  const std::string &original_space_id = owner_info->space_id;
  std::optional<Space> original_space =
      SpaceRegistry::GetInstance()->FindSpace(original_space_id);
  if (!original_space || original_space->profile_key != profile_key) {
    return std::nullopt;
  }

  TangentSavedTabBridge *saved_bridge =
      TangentSavedTabBridge::GetForProfile(profile);
  if (saved_bridge &&
      saved_bridge->RowForTabId(base::Uuid::ParseLowercase(original_space_id),
                                tab_id)) {
    // Closing a saved materialization is an unload, not history. The binding
    // remains authoritative while the host no longer owns a WebContents.
    return std::nullopt;
  }

  proto::ClosedEntrySnapshot closed;
  closed.set_closed_entry_uuid(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  closed.set_original_space_uuid(original_space_id);
  closed.set_original_index(static_cast<uint32_t>(model_index));
  closed.set_closed_at_micros(
      base::Time::Now().ToDeltaSinceWindowsEpoch().InMicroseconds());
  closed.set_reason(std::string(reason));

  proto::TabSnapshot *tab = closed.mutable_tab();
  tab->set_tab_uuid(tab_id.AsLowercaseString());
  tab->set_profile_key(profile_key);
  tab->set_space_uuid(original_space_id);
  tab->set_pinned(tab_strip_model->IsTabPinned(model_index));
  tab->set_lifecycle(proto::TAB_LIFECYCLE_CLOSED);
  CaptureLiveTab(contents, tab);
  if (tabs::TabInterface *opener =
          tab_strip_model->GetOpenerOfTabAt(model_index)) {
    if (const base::Uuid *opener_id =
            TangentTabId::Get(opener->GetContents())) {
      tab->set_opener_tab_uuid(opener_id->AsLowercaseString());
    }
  }

  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot &entry) {
    return entry.tab().tab_uuid() == tab->tab_uuid();
  });
  closed_entries_.insert(closed_entries_.begin(), closed);
  if (closed_entries_.size() > kMaxClosedEntries) {
    closed_entries_.resize(kMaxClosedEntries);
  }

  // TabStripModel is still finishing the physical detach. Persist on the next
  // task so viewport selection and ownership have reached their final state;
  // the logical live->closed transfer above is already atomic.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([] {
        TangentWorkspaceModel::GetInstance()->NotifyMutation(
            WorkspaceMutationUrgency::kImmediate);
      }));
  return closed;
}

std::optional<proto::ClosedEntrySnapshot>
TangentWorkspaceModel::MostRecentClosedEntry(std::string_view profile_key,
                                             std::string_view space_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureStoreLoaded();
  auto entry = std::ranges::find_if(
      closed_entries_, [&](const proto::ClosedEntrySnapshot &candidate) {
        return candidate.tab().profile_key() == profile_key &&
               candidate.original_space_uuid() == space_id;
      });
  return entry == closed_entries_.end()
             ? std::nullopt
             : std::optional<proto::ClosedEntrySnapshot>(*entry);
}

bool TangentWorkspaceModel::RemoveClosedEntry(
    std::string_view closed_entry_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureStoreLoaded();
  const size_t old_size = closed_entries_.size();
  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot &entry) {
    return entry.closed_entry_uuid() == closed_entry_id;
  });
  if (closed_entries_.size() == old_size) {
    return false;
  }
  NotifyMutation(WorkspaceMutationUrgency::kImmediate);
  return true;
}

void TangentWorkspaceModel::RemoveClosedEntriesForSpace(
    std::string_view space_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureStoreLoaded();
  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot &entry) {
    return entry.original_space_uuid() == space_id;
  });
}

bool TangentWorkspaceModel::MaybeImportShadowPlacement(Profile *profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return false;
  }
  EnsureStoreLoaded();
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  if (imported_profiles_.contains(profile_key)) {
    return true;
  }
  if (!loaded_snapshot_ || migration_state_ == "legacy") {
    return false;
  }

  struct PartitionRestore {
    std::string space_id;
    std::vector<SpaceTabEntry> entries;
    std::vector<SpaceSplit> splits;
    std::vector<ArchivedTab> archived;
  };
  std::vector<PartitionRestore> restores;
  for (const proto::SpaceSnapshot &saved_space : loaded_snapshot_->spaces()) {
    if (saved_space.profile_key() != profile_key) {
      continue;
    }
    // A profile deletion between generations must not resurrect a removed or
    // rebound space. Shadow import fails closed against current metadata.
    std::optional<Space> live_space =
        SpaceRegistry::GetInstance()->FindSpace(saved_space.space_uuid());
    if (!live_space || live_space->profile_key != profile_key) {
      continue;
    }

    PartitionRestore restore;
    restore.space_id = saved_space.space_uuid();
    Browser *const host = SpaceHostFor(profile, restore.space_id);
    for (const std::string &tab_id_string : saved_space.ordered_tab_uuids()) {
      const base::Uuid tab_id = base::Uuid::ParseLowercase(tab_id_string);
      if (!tab_id.is_valid()) {
        return false;
      }
      auto saved_tab = std::ranges::find_if(
          loaded_snapshot_->tabs(), [&](const proto::TabSnapshot &tab) {
            return tab.tab_uuid() == tab_id_string &&
                   tab.space_uuid() == saved_space.space_uuid() &&
                   tab.profile_key() == profile_key;
          });
      if (saved_tab == loaded_snapshot_->tabs().end()) {
        return false;
      }

      if (saved_tab->lifecycle() == proto::TAB_LIFECYCLE_SAVED_UNLOADED) {
        // Unloaded rows are not live workspace entries. SavedTabGroup local
        // metadata is their sole runtime representation.
        continue;
      }

      content::WebContents *contents =
          host ? TangentTabId::FindInModel(host->tab_strip_model(), tab_id)
               : nullptr;
      if (!contents) {
        // Chromium may still be creating lazy-restored tabs. Do not install a
        // partial partition; the next reconciliation retries atomically.
        return false;
      }
      SpaceTabEntry entry;
      entry.tab_id = tab_id;
      entry.session_id =
          contents ? sessions::SessionTabHelper::IdForTab(contents).id() : 0;
      entry.pinned = saved_tab->pinned();
      restore.entries.push_back(std::move(entry));
    }
    for (const proto::SplitSnapshot &saved_split : saved_space.splits()) {
      SpaceSplit split;
      split.primary =
          base::Uuid::ParseLowercase(saved_split.primary_tab_uuid());
      split.secondary =
          base::Uuid::ParseLowercase(saved_split.secondary_tab_uuid());
      if (!split.primary.is_valid() || !split.secondary.is_valid() ||
          split.primary == split.secondary) {
        return false;
      }
      split.ratio = std::clamp(saved_split.ratio(), 0.1, 0.9);
      split.active = saved_split.active_pane() == 0 ? 0 : 1;
      restore.splits.push_back(std::move(split));
    }
    for (const proto::ArchiveSnapshot &saved_archive : saved_space.archive()) {
      ArchivedTab archived;
      archived.url = saved_archive.url();
      archived.title = saved_archive.title();
      base::span<const uint8_t> favicon =
          base::as_byte_span(saved_archive.favicon_png());
      archived.favicon_png.assign(favicon.begin(), favicon.end());
      restore.archived.push_back(std::move(archived));
    }
    restores.push_back(std::move(restore));
  }

  for (PartitionRestore &restore : restores) {
    SpaceTabRegistry *partition = SpaceTabRegistry::ForSpace(restore.space_id);
    partition->ReplacePartitionForRestore(std::move(restore.entries),
                                          std::move(restore.splits),
                                          std::move(restore.archived));
  }
  imported_profiles_.insert(profile_key);
  if (migration_state_ == "shadow_valid" && AreShadowImportsComplete()) {
    if (!ShadowPlacementMatchesLiveModel()) {
      LOG(ERROR) << "Tangent shadow session placement failed round-trip "
                    "verification; Chromium restore remains authoritative";
      return false;
    }

    // This transition is deliberately a separate durable generation. The
    // restore coordinator reads it only on the next process launch, so the
    // current launch continues using Chromium from beginning to end.
    migration_state_ = "authoritative";
    NotifyMutation(WorkspaceMutationUrgency::kImmediate);
  }
  return true;
}

bool TangentWorkspaceModel::HasPendingShadowImport(Profile *profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return false;
  }
  EnsureStoreLoaded();
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  return loaded_snapshot_.has_value() && migration_state_ != "legacy" &&
         !imported_profiles_.contains(profile_key);
}

bool TangentWorkspaceModel::AreShadowImportsComplete() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!loaded_snapshot_ || migration_state_ == "legacy") {
    return true;
  }
  for (const proto::SpaceSnapshot &space : loaded_snapshot_->spaces()) {
    if (!imported_profiles_.contains(space.profile_key())) {
      return false;
    }
  }
  return true;
}

bool TangentWorkspaceModel::ShadowPlacementMatchesLiveModel() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK(loaded_snapshot_);

  const proto::WorkspaceSnapshot live = CaptureSnapshot();
  if (live.spaces_size() != loaded_snapshot_->spaces_size() ||
      live.tabs_size() != loaded_snapshot_->tabs_size()) {
    return false;
  }

  for (const proto::SpaceSnapshot &saved_space : loaded_snapshot_->spaces()) {
    auto live_space = std::ranges::find_if(
        live.spaces(), [&](const proto::SpaceSnapshot &candidate) {
          return candidate.space_uuid() == saved_space.space_uuid();
        });
    if (live_space == live.spaces().end() ||
        live_space->profile_key() != saved_space.profile_key() ||
        LiveOrderedTabIds(live, *live_space) !=
            LiveOrderedTabIds(*loaded_snapshot_, saved_space) ||
        !SameSplits(*live_space, saved_space) ||
        !SameTabGroups(live, *live_space, *loaded_snapshot_, saved_space) ||
        !SameArchive(*live_space, saved_space)) {
      return false;
    }
  }

  for (const proto::TabSnapshot &saved_tab : loaded_snapshot_->tabs()) {
    auto live_tab = std::ranges::find_if(
        live.tabs(), [&](const proto::TabSnapshot &candidate) {
          return candidate.tab_uuid() == saved_tab.tab_uuid();
        });
    if (live_tab == live.tabs().end() ||
        live_tab->profile_key() != saved_tab.profile_key() ||
        live_tab->space_uuid() != saved_tab.space_uuid() ||
        live_tab->pinned() != saved_tab.pinned() ||
        live_tab->saved_guid() != saved_tab.saved_guid()) {
      return false;
    }
  }
  return true;
}

void TangentWorkspaceModel::NotifyMutation(WorkspaceMutationUrgency urgency) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (shutdown_snapshot_enqueued_) {
    return;
  }
  if (restore_batch_depth_ > 0) {
    dirty_during_restore_ = true;
    return;
  }
  EnsureStoreLoaded();
  if (write_in_flight_) {
    dirty_during_write_ = true;
  }
  if (urgency == WorkspaceMutationUrgency::kImmediate) {
    coalesce_timer_.Stop();
    WriteNow();
    return;
  }
  if (!coalesce_timer_.IsRunning()) {
    coalesce_timer_.Start(FROM_HERE, kMutationCoalesceDelay, this,
                          &TangentWorkspaceModel::WriteNow);
  }
}

void TangentWorkspaceModel::BeginRestoreBatch() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (restore_batch_depth_++ == 0 && coalesce_timer_.IsRunning()) {
    coalesce_timer_.Stop();
    dirty_during_restore_ = true;
  }
}

void TangentWorkspaceModel::EndRestoreBatch() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK(restore_batch_depth_ > 0);
  if (--restore_batch_depth_ != 0 || !dirty_during_restore_) {
    return;
  }
  dirty_during_restore_ = false;
  NotifyMutation(WorkspaceMutationUrgency::kImmediate);
}

void TangentWorkspaceModel::FlushForShutdown() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (shutdown_snapshot_enqueued_) {
    return;
  }
  EnsureStoreLoaded();
  coalesce_timer_.Stop();
  shutdown_snapshot_enqueued_ = true;
  dirty_during_write_ = false;

  // Do not route this through WriteNow's one-in-flight UI callback. The store
  // assigns a newer generation immediately and queues the atomic write behind
  // any existing write on its BLOCK_SHUTDOWN sequenced runner. Therefore a
  // quit inside the 250ms coalescing window, or while another generation is
  // in flight, still persists this exact pre-teardown state.
  proto::WorkspaceSnapshot snapshot = CaptureSnapshot();
  snapshot.set_clean_shutdown(true);
  std::string validation_error;
  if (!ValidateSnapshotForTesting(snapshot, &validation_error)) {
    LOG(ERROR) << "Tangent shutdown snapshot rejected: " << validation_error;
    return;
  }
  TangentSessionStore::GetInstance()->Write(std::move(snapshot));
}

void TangentWorkspaceModel::WriteNow() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (write_in_flight_) {
    dirty_during_write_ = true;
    return;
  }
  dirty_during_write_ = false;
  proto::WorkspaceSnapshot snapshot = CaptureSnapshot();
  std::string validation_error;
  if (!ValidateSnapshotForTesting(snapshot, &validation_error)) {
    LOG(ERROR) << "Tangent workspace snapshot rejected: " << validation_error;
    return;
  }
  write_in_flight_ = true;
  TangentSessionStore::GetInstance()->Write(
      std::move(snapshot),
      base::BindOnce(&TangentWorkspaceModel::OnWriteComplete,
                     weak_factory_.GetWeakPtr()));
}

void TangentWorkspaceModel::OnWriteComplete(bool success) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  write_in_flight_ = false;
  if (!success) {
    LOG(ERROR) << "Tangent workspace snapshot write failed";
  } else if (migration_state_ == "authoritative" &&
             !TangentSessionStore::GetInstance()->MarkAuthoritativeCutover()) {
    LOG(ERROR) << "Tangent authoritative cutover marker write failed";
  } else if (!shutdown_snapshot_enqueued_ && migration_state_ == "legacy") {
    // The just-written legacy shadow was checksummed and atomically replaced.
    // Persist the state transition in a second generation before any future
    // release is allowed to disable Chromium restore.
    migration_state_ = "shadow_valid";
    dirty_during_write_ = true;
  }
  if (!shutdown_snapshot_enqueued_ && dirty_during_write_) {
    dirty_during_write_ = false;
    WriteNow();
  }
}

proto::WorkspaceSnapshot
TangentWorkspaceModel::CaptureSnapshotForTesting() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return CaptureSnapshot();
}

proto::WorkspaceSnapshot TangentWorkspaceModel::CaptureSnapshot() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  proto::WorkspaceSnapshot snapshot;
  snapshot.set_clean_shutdown(false);
  snapshot.set_migration_state(migration_state_);

  for (const Space &space : SpaceRegistry::GetInstance()->spaces()) {
    const std::string space_id = SpaceRegistry::IdToString(space.id);
    SpaceTabRegistry *partition = SpaceTabRegistry::ForSpace(space_id);
    proto::SpaceSnapshot *output_space = snapshot.add_spaces();
    output_space->set_space_uuid(space_id);
    output_space->set_name(space.name);
    output_space->set_icon(space.icon);
    output_space->set_profile_key(space.profile_key);
    output_space->mutable_theme()->set_grain(space.theme_grain);
    output_space->mutable_theme()->set_appearance(space.theme_appearance);
    for (const std::string &color : space.theme_colors) {
      output_space->mutable_theme()->add_colors(color);
    }

    Profile *profile = ProfileForKey(space.profile_key);
    Browser *space_host = SpaceHostFor(profile, space_id);

    // Profiles and empty spaces load lazily. A post-legacy write must not wait
    // for every profile/host to open, nor may it erase an unopened space's
    // durable tabs. Preserve only a space that has no runtime authority yet.
    //
    // The old profile-wide gate preserved *every* space while any one shadow
    // import was pending. That silently discarded newly saved rows from a
    // fully constructed permanent host and made their Tangent UUID change on
    // every restart. Authority is per space: once its host exists, its model
    // and durable Saved records below must win, even while another lazy space
    // in the same profile still uses the validated recovery copy.
    //
    // This applies during shadow verification too. Globally blocking writes
    // until every referenced profile opens froze the session forever for a
    // lazily-used profile; overlaying its last validated partition is both
    // lossless and keeps the migration state honest (it remains shadow_valid
    // until the final profile actually imports and round-trips).
    if (loaded_snapshot_ && migration_state_ != "legacy" && !space_host) {
      auto saved_space = std::ranges::find_if(
          loaded_snapshot_->spaces(), [&](const proto::SpaceSnapshot &saved) {
            return saved.space_uuid() == space_id &&
                   saved.profile_key() == space.profile_key;
          });
      if (saved_space != loaded_snapshot_->spaces().end()) {
        std::set<std::string> copied_tabs;
        const auto copy_recovery_tab = [&](const std::string &tab_id,
                                           bool legacy_live_order) {
          auto saved_tab = std::ranges::find_if(
              loaded_snapshot_->tabs(), [&](const proto::TabSnapshot &tab) {
                return tab.tab_uuid() == tab_id &&
                       tab.space_uuid() == space_id &&
                       tab.profile_key() == space.profile_key;
              });
          CHECK(saved_tab != loaded_snapshot_->tabs().end());
          const bool unloaded =
              saved_tab->lifecycle() == proto::TAB_LIFECYCLE_SAVED_UNLOADED;
          if (unloaded) {
            output_space->add_saved_recovery_tab_uuids(tab_id);
          } else if (legacy_live_order) {
            output_space->add_ordered_tab_uuids(tab_id);
          }
          if (copied_tabs.insert(tab_id).second) {
            proto::TabSnapshot *normalized = snapshot.add_tabs();
            *normalized = *saved_tab;
            normalized->set_lifecycle(unloaded
                                          ? proto::TAB_LIFECYCLE_SAVED_UNLOADED
                                          : proto::TAB_LIFECYCLE_LIVE);
            if (unloaded) {
              normalized->clear_group_restore_id();
              normalized->clear_opener_tab_uuid();
            }
          }
        };
        for (const std::string &tab_id : saved_space->ordered_tab_uuids()) {
          copy_recovery_tab(tab_id, /*legacy_live_order=*/true);
        }
        for (const std::string &tab_id :
             saved_space->saved_recovery_tab_uuids()) {
          copy_recovery_tab(tab_id, /*legacy_live_order=*/false);
        }
        for (const proto::SplitSnapshot &split : saved_space->splits()) {
          *output_space->add_splits() = split;
        }
        for (const proto::TabGroupSnapshot &group : saved_space->tab_groups()) {
          *output_space->add_tab_groups() = group;
        }
        for (const proto::ArchiveSnapshot &archived : saved_space->archive()) {
          *output_space->add_archive() = archived;
        }
        output_space->set_active_tab_uuid(saved_space->active_tab_uuid());
        if (output_space->active_tab_uuid().empty() &&
            output_space->ordered_tab_uuids_size() > 0) {
          auto viewport = std::ranges::find_if(
              loaded_snapshot_->viewports(),
              [&](const proto::ViewportSnapshot &candidate) {
                if (candidate.displayed_space_uuid() != space_id ||
                    candidate.selected_tab_uuid().empty()) {
                  return false;
                }
                return std::ranges::find(output_space->ordered_tab_uuids(),
                                         candidate.selected_tab_uuid()) !=
                       output_space->ordered_tab_uuids().end();
              });
          output_space->set_active_tab_uuid(
              viewport == loaded_snapshot_->viewports().end()
                  ? output_space->ordered_tab_uuids(0)
                  : viewport->selected_tab_uuid());
        }
        continue;
      }
    }

    std::optional<tab_groups::SavedTabGroup> saved_group;
    TangentSavedTabBridge *saved_bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (saved_bridge) {
      saved_group =
          saved_bridge->GroupForSpace(base::Uuid::ParseLowercase(space_id));
      if (saved_group) {
        output_space->set_saved_group_guid(
            saved_group->saved_guid().AsLowercaseString());
      }
    }
    std::set<std::string> captured_tab_ids;
    TabStripModel *model = space_host ? space_host->tab_strip_model() : nullptr;
    for (int index = 0; model && index < model->count(); ++index) {
      content::WebContents *contents = model->GetWebContentsAt(index);
      if (!contents || contents->IsBeingDestroyed()) {
        continue;
      }
      const base::Uuid tab_uuid = TangentTabId::GetOrCreate(contents);
      const std::string tab_id = tab_uuid.AsLowercaseString();
      captured_tab_ids.insert(tab_id);
      output_space->add_ordered_tab_uuids(tab_id);
      proto::TabSnapshot *tab = snapshot.add_tabs();
      tab->set_tab_uuid(tab_id);
      tab->set_profile_key(space.profile_key);
      tab->set_space_uuid(space_id);
      tab->set_pinned(model->IsTabPinned(index));
      tab->set_lifecycle(proto::TAB_LIFECYCLE_LIVE);
      if (std::optional<tab_groups::TabGroupId> group_id =
              model->GetTabGroupForTab(index)) {
        tab->set_group_restore_id(group_id->ToString());
      }
      if (tabs::TabInterface *opener = model->GetOpenerOfTabAt(index)) {
        if (const base::Uuid *opener_id =
                TangentTabId::Get(opener->GetContents())) {
          tab->set_opener_tab_uuid(opener_id->AsLowercaseString());
        }
      }
      const tab_groups::SavedTabGroupTab *saved_row = nullptr;
      if (saved_group) {
        for (const tab_groups::SavedTabGroupTab &candidate :
             saved_group->saved_tabs()) {
          if (candidate.tangent_tab_id() == tab_uuid) {
            saved_row = &candidate;
            break;
          }
        }
      }
      if (saved_row) {
        tab->set_saved_guid(saved_row->saved_tab_guid().AsLowercaseString());
      }
      CaptureLiveTab(contents, tab);
    }

    if (model && model->GetActiveWebContents()) {
      if (const base::Uuid *active_id =
              TangentTabId::Get(model->GetActiveWebContents())) {
        output_space->set_active_tab_uuid(active_id->AsLowercaseString());
      }
    }

    // Saved placeholders are durable non-live metadata, not a second live tab
    // authority. Their recovery order is separate from host-owned live order.
    for (const tab_groups::SavedTabGroupTab &saved_row :
         saved_group ? saved_group->saved_tabs()
                     : std::vector<tab_groups::SavedTabGroupTab>()) {
      if (!saved_row.tangent_tab_id().has_value()) {
        continue;
      }
      const base::Uuid tab_uuid = *saved_row.tangent_tab_id();
      const std::string tab_id = tab_uuid.AsLowercaseString();
      if (!captured_tab_ids.insert(tab_id).second) {
        continue;
      }
      output_space->add_saved_recovery_tab_uuids(tab_id);
      proto::TabSnapshot *tab = snapshot.add_tabs();
      tab->set_tab_uuid(tab_id);
      tab->set_profile_key(space.profile_key);
      tab->set_space_uuid(space_id);
      tab->set_pinned(saved_row.tangent_unloaded_favorite().value_or(false));
      tab->set_saved_guid(saved_row.saved_tab_guid().AsLowercaseString());
      tab->set_lifecycle(proto::TAB_LIFECYCLE_SAVED_UNLOADED);
      tab->set_fallback_url(saved_row.url().spec());
      tab->set_fallback_title(base::UTF16ToUTF8(saved_row.title()));

      // SavedTabGroup owns the Saved row's URL/title/order. The Tangent
      // snapshot copies its payload only as recovery data so a damaged or
      // temporarily unavailable Chromium store cannot make an unloaded row
      // unrecoverable. This is a pure read; serialization never repairs the
      // live model.
      if (tab->fallback_url().empty() && loaded_snapshot_) {
        auto previous = std::ranges::find_if(
            loaded_snapshot_->tabs(), [&](const proto::TabSnapshot &prior) {
              return prior.tab_uuid() == tab_id &&
                     prior.space_uuid() == space_id &&
                     prior.saved_guid() ==
                         saved_row.saved_tab_guid().AsLowercaseString();
            });
        if (previous != loaded_snapshot_->tabs().end()) {
          tab->set_fallback_url(previous->fallback_url());
          tab->set_fallback_title(previous->fallback_title());
          tab->set_favicon_png(previous->favicon_png());
        }
      }
    }

    if (model && model->SupportsTabGroups()) {
      tab_groups::TabGroupSyncService *group_service =
          tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile);
      for (const tab_groups::TabGroupId &group_id :
           model->group_model()->ListTabGroups()) {
        const TabGroup *group = model->group_model()->GetTabGroup(group_id);
        if (!group || group->ListTabs().is_empty()) {
          continue;
        }
        const tab_groups::TabGroupVisualData *visual = group->visual_data();
        proto::TabGroupSnapshot *output_group = output_space->add_tab_groups();
        output_group->set_restore_id(group_id.ToString());
        output_group->set_title(base::UTF16ToUTF8(visual->title()));
        output_group->set_color(static_cast<uint32_t>(visual->color()));
        output_group->set_collapsed(visual->is_collapsed());
        if (group_service) {
          std::optional<tab_groups::SavedTabGroup> native_saved_group =
              group_service->GetGroup(group_id);
          if (native_saved_group) {
            output_group->set_saved_guid(
                native_saved_group->saved_guid().AsLowercaseString());
          }
        }
      }
    }

    std::set<split_tabs::SplitTabId> captured_splits;
    for (int index = 0; model && index < model->count(); ++index) {
      tabs::TabInterface *member = model->GetTabAtIndex(index);
      std::optional<split_tabs::SplitTabId> split_id = member->GetSplit();
      if (!split_id || !captured_splits.insert(*split_id).second) {
        continue;
      }
      split_tabs::SplitTabData *split = model->GetSplitData(*split_id);
      std::vector<tabs::TabInterface *> members =
          split ? split->ListTabs() : std::vector<tabs::TabInterface *>();
      if (!split || members.size() != 2 || !members[0]->GetContents() ||
          !members[1]->GetContents()) {
        continue;
      }
      const base::Uuid primary =
          TangentTabId::GetOrCreate(members[0]->GetContents());
      const base::Uuid secondary =
          TangentTabId::GetOrCreate(members[1]->GetContents());
      proto::SplitSnapshot *output_split = output_space->add_splits();
      output_split->set_primary_tab_uuid(primary.AsLowercaseString());
      output_split->set_secondary_tab_uuid(secondary.AsLowercaseString());
      output_split->set_ratio(split->visual_data()->split_ratio());
      output_split->set_active_pane(
          model->GetActiveWebContents() == members[1]->GetContents() ? 1 : 0);
      output_split->set_layout(split->visual_data()->split_layout() ==
                                       split_tabs::SplitTabLayout::kStacked
                                   ? proto::SPLIT_LAYOUT_STACKED
                                   : proto::SPLIT_LAYOUT_SIDE_BY_SIDE);
    }
    for (const ArchivedTab &archived : partition->archived()) {
      proto::ArchiveSnapshot *output_archive = output_space->add_archive();
      output_archive->set_url(archived.url);
      output_archive->set_title(archived.title);
      output_archive->set_favicon_png(
          base::as_string_view(base::span(archived.favicon_png)));
    }
  }

  for (const DisplayContext &context :
       DisplayContextRegistry::GetInstance()->All()) {
    proto::ViewportSnapshot *viewport = snapshot.add_viewports();
    viewport->set_viewport_uuid(context.viewport_id);
    viewport->set_displayed_space_uuid(context.space_id);
    if (const base::Uuid *tab_id = TangentTabId::Get(context.contents)) {
      viewport->set_selected_tab_uuid(tab_id->AsLowercaseString());
    }
    viewport->set_focus_rank(context.focused ? 1 : 0);
    if (context.viewport_browser && context.viewport_browser->window()) {
      const gfx::Rect bounds =
          context.viewport_browser->window()->GetRestoredBounds();
      viewport->set_x(bounds.x());
      viewport->set_y(bounds.y());
      viewport->set_width(bounds.width());
      viewport->set_height(bounds.height());
      viewport->set_show_state(static_cast<int32_t>(
          context.viewport_browser->window()->GetRestoredState()));
    }
  }
  // The live workspace wins any live-vs-closed identity race. Chromium calls
  // the historical-close hook immediately before detaching a TabModel; a
  // restore/reopen or aborted teardown can make that UUID live again before
  // the journal is compacted. Persisting both forms would invalidate the
  // entire snapshot and strand every unrelated workspace mutation. Compact
  // the value journal at serialization instead: malformed, duplicate, and
  // live-again records are stale history, never a reason to reject live state.
  std::set<std::string> live_tab_ids;
  for (const proto::TabSnapshot &tab : snapshot.tabs()) {
    live_tab_ids.insert(tab.tab_uuid());
  }
  std::set<std::string> closed_entry_ids;
  std::set<std::string> closed_tab_ids;
  for (const proto::ClosedEntrySnapshot &closed : closed_entries_) {
    std::optional<Space> original_space =
        SpaceRegistry::GetInstance()->FindSpace(closed.original_space_uuid());
    if (!original_space ||
        original_space->profile_key != closed.tab().profile_key() ||
        closed.tab().space_uuid() != closed.original_space_uuid() ||
        !base::Uuid::ParseLowercase(closed.closed_entry_uuid()).is_valid() ||
        !base::Uuid::ParseLowercase(closed.tab().tab_uuid()).is_valid() ||
        live_tab_ids.contains(closed.tab().tab_uuid()) ||
        !closed_entry_ids.insert(closed.closed_entry_uuid()).second ||
        !closed_tab_ids.insert(closed.tab().tab_uuid()).second) {
      // Deleted/rebound spaces invalidate their closed-tab history. Never let
      // stale or live-again value records block persistence of the workspace.
      continue;
    }
    // Schema-v2 shadow snapshots predate the explicit closed lifecycle and
    // could also carry the Saved association that was present while the tab
    // was live.  The closed journal is recovery data, not another lifecycle
    // authority: compact every retained record into the current canonical
    // CLOSED form before validating/writing the next generation.
    proto::ClosedEntrySnapshot normalized = closed;
    proto::TabSnapshot *normalized_tab = normalized.mutable_tab();
    normalized_tab->set_lifecycle(proto::TAB_LIFECYCLE_CLOSED);
    normalized_tab->clear_saved_guid();
    if (normalized_tab->has_user_agent_metadata_override() &&
        (normalized_tab->user_agent_override().empty() ||
         !blink::UserAgentMetadata::Demarshal(
             normalized_tab->user_agent_metadata_override()))) {
      normalized_tab->clear_user_agent_metadata_override();
    }
    *snapshot.add_closed_entries() = std::move(normalized);
  }
  return snapshot;
}

// static
bool TangentWorkspaceModel::ValidateSnapshotForTesting(
    const proto::WorkspaceSnapshot &snapshot, std::string *error) {
  auto fail = [&](std::string message) {
    if (error) {
      *error = std::move(message);
    }
    return false;
  };

  std::map<std::string, const proto::SpaceSnapshot *> spaces;
  for (const proto::SpaceSnapshot &space : snapshot.spaces()) {
    if (!base::Uuid::ParseLowercase(space.space_uuid()).is_valid() ||
        !spaces.emplace(space.space_uuid(), &space).second) {
      return fail("invalid or duplicate space UUID");
    }
  }

  std::map<std::string, const proto::TabSnapshot *> tabs;
  for (const proto::TabSnapshot &tab : snapshot.tabs()) {
    if (!base::Uuid::ParseLowercase(tab.tab_uuid()).is_valid() ||
        !tabs.emplace(tab.tab_uuid(), &tab).second) {
      return fail("invalid or duplicate tab UUID");
    }
    if ((!tab.saved_guid().empty() &&
         !base::Uuid::ParseLowercase(tab.saved_guid()).is_valid()) ||
        tab.lifecycle() == proto::TAB_LIFECYCLE_CLOSED ||
        (tab.has_user_agent_metadata_override() &&
         (tab.user_agent_override().empty() ||
          !blink::UserAgentMetadata::Demarshal(
              tab.user_agent_metadata_override())))) {
      return fail("tab recovery metadata is invalid");
    }
    auto space = spaces.find(tab.space_uuid());
    if (space == spaces.end() ||
        space->second->profile_key() != tab.profile_key()) {
      return fail("tab references missing or cross-profile space");
    }
  }

  const bool current_layout_schema =
      snapshot.schema_version() == 0 || snapshot.schema_version() >= 3;
  std::set<std::string> owned_tabs;
  for (const proto::SpaceSnapshot &space : snapshot.spaces()) {
    workspace::NativeRestoreSpaceRecord native;
    for (const std::string &tab_id : space.ordered_tab_uuids()) {
      auto tab = tabs.find(tab_id);
      if (tab == tabs.end() ||
          tab->second->space_uuid() != space.space_uuid() ||
          !owned_tabs.insert(tab_id).second) {
        return fail("space order has missing, foreign, or duplicate tab");
      }
      const bool unloaded =
          tab->second->lifecycle() == proto::TAB_LIFECYCLE_SAVED_UNLOADED;
      if (current_layout_schema &&
          tab->second->lifecycle() != proto::TAB_LIFECYCLE_LIVE) {
        return fail("live order contains a non-live tab");
      }
      if (!unloaded) {
        native.tabs.push_back(workspace::NativeRestoreTabRecord{
            tab_id, tab->second->pinned(), tab->second->group_restore_id(),
            tab->second->opener_tab_uuid()});
      }
    }
    for (const std::string &tab_id : space.saved_recovery_tab_uuids()) {
      auto tab = tabs.find(tab_id);
      if (tab == tabs.end() ||
          tab->second->space_uuid() != space.space_uuid() ||
          tab->second->lifecycle() != proto::TAB_LIFECYCLE_SAVED_UNLOADED ||
          !base::Uuid::ParseLowercase(tab->second->saved_guid()).is_valid() ||
          !tab->second->group_restore_id().empty() ||
          !tab->second->opener_tab_uuid().empty() ||
          !owned_tabs.insert(tab_id).second) {
        return fail("Saved recovery order contains invalid or live tab");
      }
    }
    for (const proto::TabGroupSnapshot &group : space.tab_groups()) {
      if (group.color() >=
              static_cast<uint32_t>(tab_groups::TabGroupColorId::kNumEntries) ||
          (!group.saved_guid().empty() &&
           !base::Uuid::ParseLowercase(group.saved_guid()).is_valid())) {
        return fail("tab group metadata is invalid");
      }
      native.groups.push_back({group.restore_id()});
    }
    for (const proto::SplitSnapshot &split : space.splits()) {
      if (!std::isfinite(split.ratio()) || split.ratio() < 0.1 ||
          split.ratio() > 0.9 ||
          (split.layout() != proto::SPLIT_LAYOUT_SIDE_BY_SIDE &&
           split.layout() != proto::SPLIT_LAYOUT_STACKED)) {
        return fail("split visual metadata is invalid");
      }
      native.splits.push_back(
          {split.primary_tab_uuid(), split.secondary_tab_uuid()});
    }
    native.active_tab_id = space.active_tab_uuid();
    if (current_layout_schema &&
        native.tabs.empty() != native.active_tab_id.empty()) {
      return fail("space active tab presence does not match live host");
    }
    if (!workspace::PlanNativeRestore(native)) {
      return fail("native tab relationships are invalid");
    }
  }
  if (owned_tabs.size() != static_cast<size_t>(snapshot.tabs_size())) {
    return fail("tab table contains unowned tab");
  }

  std::set<std::string> closed_entry_ids;
  std::set<std::string> closed_tab_ids;
  for (const proto::ClosedEntrySnapshot &closed : snapshot.closed_entries()) {
    const proto::TabSnapshot &tab = closed.tab();
    auto space = spaces.find(closed.original_space_uuid());
    if (!base::Uuid::ParseLowercase(closed.closed_entry_uuid()).is_valid() ||
        !closed_entry_ids.insert(closed.closed_entry_uuid()).second) {
      return fail("invalid or duplicate closed-entry UUID");
    }
    if (!base::Uuid::ParseLowercase(tab.tab_uuid()).is_valid() ||
        tabs.contains(tab.tab_uuid()) ||
        !closed_tab_ids.insert(tab.tab_uuid()).second ||
        tab.lifecycle() != proto::TAB_LIFECYCLE_CLOSED ||
        !tab.saved_guid().empty() ||
        (tab.has_user_agent_metadata_override() &&
         (tab.user_agent_override().empty() ||
          !blink::UserAgentMetadata::Demarshal(
              tab.user_agent_metadata_override())))) {
      return fail("closed tab UUID is invalid, live, or duplicated");
    }
    if (space == spaces.end() || tab.space_uuid() != space->first ||
        tab.profile_key() != space->second->profile_key()) {
      return fail("closed tab references missing or cross-profile space");
    }
  }
  return true;
}

} // namespace tangent
