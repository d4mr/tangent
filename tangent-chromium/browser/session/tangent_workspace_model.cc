// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_workspace_model.h"

#include <algorithm>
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
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/common/chrome_paths.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/session_constants.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/session_storage_namespace.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/session/tangent_session_store.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {

namespace {

constexpr base::TimeDelta kMutationCoalesceDelay = base::Milliseconds(250);
constexpr size_t kMaxNavigationStateSize =
    std::numeric_limits<uint16_t>::max() - 1024;
constexpr size_t kMaxClosedEntries = 100;

Profile* ProfileForKey(std::string_view profile_key) {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager || profile_key.empty()) {
    return nullptr;
  }
  return manager->GetProfileByPath(
      manager->user_data_dir().AppendASCII(profile_key));
}

void CaptureNavigations(content::WebContents* contents,
                        proto::TabSnapshot* tab) {
  content::NavigationController& controller = contents->GetController();
  const int current_index = controller.GetCurrentEntryIndex();
  tab->set_selected_navigation_index(current_index);
  const int min_index =
      std::max(current_index - sessions::gMaxPersistNavigationCount, 0);
  const int max_index =
      std::min(current_index + sessions::gMaxPersistNavigationCount,
               controller.GetEntryCount());
  const int pending_index = controller.GetPendingEntryIndex();
  for (int index = min_index; index < max_index; ++index) {
    content::NavigationEntry* entry = index == pending_index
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
    proto::NavigationSnapshot* navigation = tab->add_navigations();
    navigation->set_original_index(index);
    navigation->set_pickle(pickle.AsStringView());
  }

  content::SessionStorageNamespace* storage =
      controller.GetDefaultSessionStorageNamespace();
  if (storage) {
    tab->set_session_storage_namespace_id(storage->id());
  }
}

void CaptureLiveTab(content::WebContents* contents, proto::TabSnapshot* tab) {
  if (!contents) {
    return;
  }
  tab->set_last_active_time_micros(contents->GetLastActiveTime()
                                       .ToDeltaSinceWindowsEpoch()
                                       .InMicroseconds());
  tab->set_extension_app_id(apps::GetAppIdForWebContents(contents));
  tab->set_fallback_url(contents->GetVisibleURL().spec());
  tab->set_fallback_title(base::UTF16ToUTF8(contents->GetTitle()));
  CaptureNavigations(contents, tab);
}

bool SameOrderedTabIds(const proto::SpaceSnapshot& left,
                       const proto::SpaceSnapshot& right) {
  if (left.ordered_tab_uuids_size() != right.ordered_tab_uuids_size()) {
    return false;
  }
  for (int index = 0; index < left.ordered_tab_uuids_size(); ++index) {
    if (left.ordered_tab_uuids(index) != right.ordered_tab_uuids(index)) {
      return false;
    }
  }
  return true;
}

bool SameSplits(const proto::SpaceSnapshot& left,
                const proto::SpaceSnapshot& right) {
  if (left.splits_size() != right.splits_size()) {
    return false;
  }
  for (int index = 0; index < left.splits_size(); ++index) {
    const proto::SplitSnapshot& left_split = left.splits(index);
    const proto::SplitSnapshot& right_split = right.splits(index);
    if (left_split.primary_tab_uuid() != right_split.primary_tab_uuid() ||
        left_split.secondary_tab_uuid() != right_split.secondary_tab_uuid() ||
        left_split.ratio() != right_split.ratio() ||
        left_split.active_pane() != right_split.active_pane()) {
      return false;
    }
  }
  return true;
}

bool SameArchive(const proto::SpaceSnapshot& left,
                 const proto::SpaceSnapshot& right) {
  if (left.archive_size() != right.archive_size()) {
    return false;
  }
  for (int index = 0; index < left.archive_size(); ++index) {
    const proto::ArchiveSnapshot& left_entry = left.archive(index);
    const proto::ArchiveSnapshot& right_entry = right.archive(index);
    if (left_entry.url() != right_entry.url() ||
        left_entry.title() != right_entry.title() ||
        left_entry.favicon_png() != right_entry.favicon_png()) {
      return false;
    }
  }
  return true;
}

}  // namespace

TangentWorkspaceModel::TangentWorkspaceModel() = default;
TangentWorkspaceModel::~TangentWorkspaceModel() = default;

// static
TangentWorkspaceModel* TangentWorkspaceModel::GetInstance() {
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
TangentWorkspaceModel::RecordClosedTab(TabStripModel* tab_strip_model,
                                       content::WebContents* contents,
                                       int model_index,
                                       std::string_view reason) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!tab_strip_model || !contents || model_index < 0 ||
      model_index >= tab_strip_model->count()) {
    return std::nullopt;
  }
  EnsureStoreLoaded();

  Profile* profile = Profile::FromBrowserContext(contents->GetBrowserContext());
  if (!profile || profile->IsOffTheRecord()) {
    return std::nullopt;
  }
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents);
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();

  std::string original_space_id;
  std::optional<std::pair<SpaceTabEntry, size_t>> extracted;
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key != profile_key) {
      continue;
    }
    SpaceTabRegistry* partition =
        SpaceTabRegistry::ForSpace(SpaceRegistry::IdToString(space.id));
    auto entry = std::ranges::find_if(partition->entries(),
                                      [&](const SpaceTabEntry& candidate) {
                                        return candidate.tab_id == tab_id;
                                      });
    if (entry == partition->entries().end()) {
      continue;
    }
    // Closing a saved materialization is an unload, not a user-deleted tab.
    // Its placeholder must remain in the live partition and must not appear
    // in the reopen journal.
    if (entry->saved_guid.is_valid()) {
      return std::nullopt;
    }
    original_space_id = SpaceRegistry::IdToString(space.id);
    extracted = partition->ExtractForClose(tab_id);
    break;
  }
  if (!extracted) {
    // A tab can be opened and closed within the same task, before deferred
    // reconciliation has filed it into the space registry. Resolve that race
    // from the owner Browser's active display context; never guess from a
    // profile-global "first space" fallback.
    for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
      if (window->IsDeleteScheduled() ||
          window->GetTabStripModel() != tab_strip_model) {
        continue;
      }
      Browser* owner = window->GetBrowserForMigrationOnly();
      if (!owner) {
        break;
      }
      DisplayContext context =
          DisplayContextRegistry::GetInstance()->ForOwner(owner);
      std::optional<Space> context_space =
          SpaceRegistry::GetInstance()->FindSpace(context.space_id);
      if (context.profile != profile || !context_space ||
          context_space->profile_key != profile_key) {
        break;
      }
      original_space_id = context.space_id;
      SpaceTabEntry provisional;
      provisional.tab_id = tab_id;
      provisional.session_id =
          sessions::SessionTabHelper::IdForTab(contents).id();
      provisional.pinned = tab_strip_model->IsTabPinned(model_index);
      extracted.emplace(std::move(provisional),
                        static_cast<size_t>(model_index));
      break;
    }
    if (!extracted) {
      return std::nullopt;
    }
  }

  proto::ClosedEntrySnapshot closed;
  closed.set_closed_entry_uuid(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  closed.set_original_space_uuid(original_space_id);
  closed.set_original_index(static_cast<uint32_t>(extracted->second));
  closed.set_closed_at_micros(
      base::Time::Now().ToDeltaSinceWindowsEpoch().InMicroseconds());
  closed.set_reason(std::string(reason));

  proto::TabSnapshot* tab = closed.mutable_tab();
  tab->set_tab_uuid(tab_id.AsLowercaseString());
  tab->set_profile_key(profile_key);
  tab->set_space_uuid(original_space_id);
  tab->set_pinned(extracted->first.pinned);
  CaptureLiveTab(contents, tab);
  if (tabs::TabInterface* opener =
          tab_strip_model->GetOpenerOfTabAt(model_index)) {
    if (const base::Uuid* opener_id =
            TangentTabId::Get(opener->GetContents())) {
      tab->set_opener_tab_uuid(opener_id->AsLowercaseString());
    }
  }

  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot& entry) {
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
      closed_entries_, [&](const proto::ClosedEntrySnapshot& candidate) {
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
  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot& entry) {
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
  std::erase_if(closed_entries_, [&](const proto::ClosedEntrySnapshot& entry) {
    return entry.original_space_uuid() == space_id;
  });
}

bool TangentWorkspaceModel::MaybeImportShadowPlacement(Profile* profile) {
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
  for (const proto::SpaceSnapshot& saved_space : loaded_snapshot_->spaces()) {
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
    for (const std::string& tab_id_string : saved_space.ordered_tab_uuids()) {
      const base::Uuid tab_id = base::Uuid::ParseLowercase(tab_id_string);
      if (!tab_id.is_valid()) {
        return false;
      }
      auto saved_tab = std::ranges::find_if(
          loaded_snapshot_->tabs(), [&](const proto::TabSnapshot& tab) {
            return tab.tab_uuid() == tab_id_string &&
                   tab.space_uuid() == saved_space.space_uuid() &&
                   tab.profile_key() == profile_key;
          });
      if (saved_tab == loaded_snapshot_->tabs().end()) {
        return false;
      }

      content::WebContents* contents =
          TangentTabId::FindByUuid(profile, tab_id);
      if (!contents && saved_tab->saved_guid().empty()) {
        // Chromium may still be creating lazy-restored tabs. Do not install a
        // partial partition; the next reconciliation retries atomically.
        return false;
      }
      SpaceTabEntry entry;
      entry.tab_id = tab_id;
      entry.session_id =
          contents ? sessions::SessionTabHelper::IdForTab(contents).id() : 0;
      entry.pinned = saved_tab->pinned();
      entry.saved_guid = base::Uuid::ParseLowercase(saved_tab->saved_guid());
      restore.entries.push_back(std::move(entry));
    }
    for (const proto::SplitSnapshot& saved_split : saved_space.splits()) {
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
    for (const proto::ArchiveSnapshot& saved_archive : saved_space.archive()) {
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

  for (PartitionRestore& restore : restores) {
    SpaceTabRegistry::ForSpace(restore.space_id)
        ->ReplacePartitionForRestore(std::move(restore.entries),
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

bool TangentWorkspaceModel::HasPendingShadowImport(Profile* profile) {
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
  for (const proto::SpaceSnapshot& space : loaded_snapshot_->spaces()) {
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

  for (const proto::SpaceSnapshot& saved_space : loaded_snapshot_->spaces()) {
    auto live_space = std::ranges::find_if(
        live.spaces(), [&](const proto::SpaceSnapshot& candidate) {
          return candidate.space_uuid() == saved_space.space_uuid();
        });
    if (live_space == live.spaces().end() ||
        live_space->profile_key() != saved_space.profile_key() ||
        !SameOrderedTabIds(*live_space, saved_space) ||
        !SameSplits(*live_space, saved_space) ||
        !SameArchive(*live_space, saved_space)) {
      return false;
    }
  }

  for (const proto::TabSnapshot& saved_tab : loaded_snapshot_->tabs()) {
    auto live_tab = std::ranges::find_if(
        live.tabs(), [&](const proto::TabSnapshot& candidate) {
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

void TangentWorkspaceModel::FlushForShutdown() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EnsureStoreLoaded();
  coalesce_timer_.Stop();
  WriteNow();
}

void TangentWorkspaceModel::WriteNow() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!AreShadowImportsComplete()) {
    // Never replace the last coherent shadow generation with Chromium's
    // transient startup topology (all restored tabs physically in space 1).
    // The final profile import schedules another coalesced write.
    dirty_during_write_ = true;
    return;
  }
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
  } else if (migration_state_ == "legacy") {
    // The just-written legacy shadow was checksummed and atomically replaced.
    // Persist the state transition in a second generation before any future
    // release is allowed to disable Chromium restore.
    migration_state_ = "shadow_valid";
    dirty_during_write_ = true;
  }
  if (dirty_during_write_) {
    dirty_during_write_ = false;
    WriteNow();
  }
}

proto::WorkspaceSnapshot TangentWorkspaceModel::CaptureSnapshotForTesting()
    const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return CaptureSnapshot();
}

proto::WorkspaceSnapshot TangentWorkspaceModel::CaptureSnapshot() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  proto::WorkspaceSnapshot snapshot;
  snapshot.set_clean_shutdown(false);
  snapshot.set_migration_state(migration_state_);

  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    const std::string space_id = SpaceRegistry::IdToString(space.id);
    SpaceTabRegistry* partition = SpaceTabRegistry::ForSpace(space_id);
    proto::SpaceSnapshot* output_space = snapshot.add_spaces();
    output_space->set_space_uuid(space_id);
    output_space->set_name(space.name);
    output_space->set_icon(space.icon);
    output_space->set_profile_key(space.profile_key);
    output_space->set_saved_group_guid(space.saved_group_guid);
    output_space->mutable_theme()->set_grain(space.theme_grain);
    output_space->mutable_theme()->set_appearance(space.theme_appearance);
    for (const std::string& color : space.theme_colors) {
      output_space->mutable_theme()->add_colors(color);
    }

    Profile* profile = ProfileForKey(space.profile_key);
    for (const SpaceTabEntry& entry : partition->entries()) {
      if (!entry.tab_id.is_valid()) {
        continue;
      }
      const std::string tab_id = entry.tab_id.AsLowercaseString();
      output_space->add_ordered_tab_uuids(tab_id);
      proto::TabSnapshot* tab = snapshot.add_tabs();
      tab->set_tab_uuid(tab_id);
      tab->set_profile_key(space.profile_key);
      tab->set_space_uuid(space_id);
      tab->set_pinned(entry.pinned);
      if (entry.saved_guid.is_valid()) {
        tab->set_saved_guid(entry.saved_guid.AsLowercaseString());
      }
      CaptureLiveTab(TangentTabId::FindByUuid(profile, entry.tab_id), tab);
    }

    for (const SpaceSplit& split : partition->splits()) {
      if (!split.primary.is_valid() || !split.secondary.is_valid()) {
        continue;
      }
      proto::SplitSnapshot* output_split = output_space->add_splits();
      output_split->set_primary_tab_uuid(split.primary.AsLowercaseString());
      output_split->set_secondary_tab_uuid(split.secondary.AsLowercaseString());
      output_split->set_ratio(split.ratio);
      output_split->set_active_pane(split.active);
    }
    for (const ArchivedTab& archived : partition->archived()) {
      proto::ArchiveSnapshot* output_archive = output_space->add_archive();
      output_archive->set_url(archived.url);
      output_archive->set_title(archived.title);
      output_archive->set_favicon_png(
          base::as_string_view(base::span(archived.favicon_png)));
    }
  }

  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    proto::ViewportSnapshot* viewport = snapshot.add_viewports();
    viewport->set_viewport_uuid(context.viewport_id);
    viewport->set_displayed_space_uuid(context.space_id);
    if (const base::Uuid* tab_id = TangentTabId::Get(context.contents)) {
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
  for (const proto::ClosedEntrySnapshot& closed : closed_entries_) {
    std::optional<Space> original_space =
        SpaceRegistry::GetInstance()->FindSpace(closed.original_space_uuid());
    if (!original_space ||
        original_space->profile_key != closed.tab().profile_key() ||
        closed.tab().space_uuid() != closed.original_space_uuid() ||
        !base::Uuid::ParseLowercase(closed.closed_entry_uuid()).is_valid() ||
        !base::Uuid::ParseLowercase(closed.tab().tab_uuid()).is_valid()) {
      // Deleted/rebound spaces invalidate their closed-tab history. Never let
      // a stale value record block persistence of the live workspace.
      continue;
    }
    *snapshot.add_closed_entries() = closed;
  }
  return snapshot;
}

// static
bool TangentWorkspaceModel::ValidateSnapshotForTesting(
    const proto::WorkspaceSnapshot& snapshot,
    std::string* error) {
  auto fail = [&](std::string message) {
    if (error) {
      *error = std::move(message);
    }
    return false;
  };

  std::map<std::string, const proto::SpaceSnapshot*> spaces;
  for (const proto::SpaceSnapshot& space : snapshot.spaces()) {
    if (!base::Uuid::ParseLowercase(space.space_uuid()).is_valid() ||
        !spaces.emplace(space.space_uuid(), &space).second) {
      return fail("invalid or duplicate space UUID");
    }
  }

  std::map<std::string, const proto::TabSnapshot*> tabs;
  for (const proto::TabSnapshot& tab : snapshot.tabs()) {
    if (!base::Uuid::ParseLowercase(tab.tab_uuid()).is_valid() ||
        !tabs.emplace(tab.tab_uuid(), &tab).second) {
      return fail("invalid or duplicate tab UUID");
    }
    auto space = spaces.find(tab.space_uuid());
    if (space == spaces.end() ||
        space->second->profile_key() != tab.profile_key()) {
      return fail("tab references missing or cross-profile space");
    }
  }

  std::set<std::string> ordered_tabs;
  for (const proto::SpaceSnapshot& space : snapshot.spaces()) {
    for (const std::string& tab_id : space.ordered_tab_uuids()) {
      auto tab = tabs.find(tab_id);
      if (tab == tabs.end() ||
          tab->second->space_uuid() != space.space_uuid() ||
          !ordered_tabs.insert(tab_id).second) {
        return fail("space order has missing, foreign, or duplicate tab");
      }
    }
    for (const proto::SplitSnapshot& split : space.splits()) {
      const auto contains_member = [&](const std::string& tab_id) {
        return std::ranges::find(space.ordered_tab_uuids(), tab_id) !=
               space.ordered_tab_uuids().end();
      };
      if (split.primary_tab_uuid() == split.secondary_tab_uuid() ||
          !contains_member(split.primary_tab_uuid()) ||
          !contains_member(split.secondary_tab_uuid())) {
        return fail("split members must be distinct tabs in one space");
      }
    }
  }
  if (ordered_tabs.size() != static_cast<size_t>(snapshot.tabs_size())) {
    return fail("tab table contains unowned tab");
  }

  std::set<std::string> closed_entry_ids;
  std::set<std::string> closed_tab_ids;
  for (const proto::ClosedEntrySnapshot& closed : snapshot.closed_entries()) {
    const proto::TabSnapshot& tab = closed.tab();
    auto space = spaces.find(closed.original_space_uuid());
    if (!base::Uuid::ParseLowercase(closed.closed_entry_uuid()).is_valid() ||
        !closed_entry_ids.insert(closed.closed_entry_uuid()).second) {
      return fail("invalid or duplicate closed-entry UUID");
    }
    if (!base::Uuid::ParseLowercase(tab.tab_uuid()).is_valid() ||
        tabs.contains(tab.tab_uuid()) ||
        !closed_tab_ids.insert(tab.tab_uuid()).second) {
      return fail("closed tab UUID is invalid, live, or duplicated");
    }
    if (space == spaces.end() || tab.space_uuid() != space->first ||
        tab.profile_key() != space->second->profile_key()) {
      return fail("closed tab references missing or cross-profile space");
    }
  }
  return true;
}

}  // namespace tangent
