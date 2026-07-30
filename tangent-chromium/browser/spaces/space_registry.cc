// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/spaces/space_registry.h"

#include <algorithm>
#include <cstdio>
#include <set>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

namespace {

constexpr size_t kMaxPersistenceAttempts = 4;
constexpr size_t kMaxCatalogBytes = 4 * 1024 * 1024;
constexpr size_t kMaxSpaces = 512;
constexpr size_t kMaxSpaceNameBytes = 1024;
constexpr size_t kMaxProfileKeyBytes = 255;
constexpr size_t kMaxIconBytes = 1024;
constexpr size_t kMaxThemeColors = 4;
constexpr size_t kMaxThemeColorBytes = 64;
constexpr std::array<base::TimeDelta, kMaxPersistenceAttempts - 1>
    kPersistenceRetryDelays = {
        base::Milliseconds(100),
        base::Seconds(1),
        base::Seconds(10),
};
constexpr std::array<base::TimeDelta, 4> kProfileDeletionRetryDelays = {
    base::Milliseconds(100),
    base::Seconds(1),
    base::Seconds(10),
    base::Minutes(1),
};

std::string UuidToString(const std::array<uint8_t, 16>& id) {
  char buffer[37];
  snprintf(buffer, sizeof(buffer),
           "%02x%02x%02x%02x-%02x%02x-%02x%02x-%02x%02x-"
           "%02x%02x%02x%02x%02x%02x",
           id[0], id[1], id[2], id[3], id[4], id[5], id[6], id[7], id[8], id[9],
           id[10], id[11], id[12], id[13], id[14], id[15]);
  return std::string(buffer);
}

std::optional<std::array<uint8_t, 16>> UuidFromString(
    const std::string& uuid_string) {
  if (!base::Uuid::ParseLowercase(uuid_string).is_valid()) {
    return std::nullopt;
  }
  std::string hex;
  hex.reserve(32);
  for (char c : uuid_string) {
    if (c != '-') {
      hex.push_back(c);
    }
  }
  if (hex.size() != 32) {
    return std::nullopt;
  }
  std::array<uint8_t, 16> id{};
  if (!base::HexStringToSpan(hex, id)) {
    return std::nullopt;
  }
  return id;
}

std::string ProfileDeletionTarget(
    std::string_view deleted_key,
    const workspace::WorkspaceSnapshot& snapshot,
    const std::vector<std::string>& available_profile_keys) {
  const std::set<std::string> available(available_profile_keys.begin(),
                                        available_profile_keys.end());
  if (deleted_key != chrome::kInitialProfile &&
      available.contains(chrome::kInitialProfile)) {
    return chrome::kInitialProfile;
  }
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    if (space.profile_key.value() != deleted_key &&
        available.contains(space.profile_key.value())) {
      return space.profile_key.value();
    }
  }
  auto target = std::ranges::find_if(
      available_profile_keys, [&](const std::string& profile_key) {
        return profile_key != deleted_key;
      });
  return target == available_profile_keys.end() ? std::string() : *target;
}

SpaceRegistry::LoadedCatalog ParseCatalog(const std::string& contents,
                                          bool* structurally_valid) {
  *structurally_valid = false;
  SpaceRegistry::LoadedCatalog catalog;
  if (contents.size() > kMaxCatalogBytes) {
    return catalog;
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(contents, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return catalog;
  }
  const base::DictValue& root = parsed->GetDict();
  if (const base::Value* active = root.Find("active_space")) {
    if (!active->is_string()) {
      return catalog;
    }
    auto id = UuidFromString(active->GetString());
    if (!id) {
      return catalog;
    }
    catalog.startup_active_space_id = UuidToString(*id);
  }
  const base::ListValue* spaces = root.FindList("spaces");
  if (!spaces || spaces->size() > kMaxSpaces) {
    return catalog;
  }
  std::set<std::string> ids;
  for (const base::Value& entry : *spaces) {
    if (!entry.is_dict()) {
      return {};
    }
    const base::DictValue& dict = entry.GetDict();
    const std::string* id_string = dict.FindString("id");
    const std::string* name = dict.FindString("name");
    const std::string* profile_key = dict.FindString("profile");
    const base::Value* icon_value = dict.Find("icon");
    if (!id_string || !name || !profile_key || profile_key->empty() ||
        name->size() > kMaxSpaceNameBytes ||
        profile_key->size() > kMaxProfileKeyBytes ||
        (icon_value && (!icon_value->is_string() ||
                        icon_value->GetString().size() > kMaxIconBytes))) {
      return {};
    }
    auto id = UuidFromString(*id_string);
    const std::string canonical_id = id ? UuidToString(*id) : std::string();
    if (!id || canonical_id.empty() || !ids.insert(canonical_id).second) {
      return {};
    }

    Space space;
    space.id = *id;
    space.name = *name;
    space.icon = icon_value ? icon_value->GetString() : std::string();
    space.profile_key = *profile_key;
    if (const base::Value* theme_value = dict.Find("theme")) {
      if (!theme_value->is_dict()) {
        return {};
      }
      const base::DictValue& theme = theme_value->GetDict();
      if (const base::Value* colors_value = theme.Find("colors")) {
        if (!colors_value->is_list() ||
            colors_value->GetList().size() > kMaxThemeColors) {
          return {};
        }
        for (const base::Value& color : colors_value->GetList()) {
          if (!color.is_string() ||
              color.GetString().size() > kMaxThemeColorBytes) {
            return {};
          }
          space.theme_colors.push_back(color.GetString());
        }
      }
      const auto read_double = [&](const char* key, double fallback,
                                   double* out) {
        const base::Value* value = theme.Find(key);
        if (!value) {
          *out = fallback;
          return true;
        }
        if (!value->is_double() && !value->is_int()) {
          return false;
        }
        *out = value->is_double() ? value->GetDouble() : value->GetInt();
        return true;
      };
      double appearance = 0.0;
      if (!read_double("grain", 0.0, &space.theme_grain) ||
          !read_double("appearance", 0.0, &appearance) ||
          !read_double("translucency", 0.0, &space.theme_translucency) ||
          !read_double("sidebar_glass", 0.0, &space.theme_sidebar_glass) ||
          !read_double("palette_glass", 0.0, &space.theme_palette_glass)) {
        return {};
      }
      // Appearance is a two-value wire enum. Validate the double while it is
      // still representable so hostile finite JSON cannot reach an undefined
      // floating-to-integral conversion.
      if (appearance != 0.0 && appearance != 1.0) {
        return {};
      }
      space.theme_appearance = static_cast<int>(appearance);
      space.theme_translucency = std::clamp(space.theme_translucency, 0.0, 1.0);
      space.theme_sidebar_glass =
          std::clamp(space.theme_sidebar_glass, 0.0, 1.0);
      space.theme_palette_glass =
          std::clamp(space.theme_palette_glass, 0.0, 1.0);
    }
    catalog.spaces.push_back(std::move(space));
  }
  *structurally_valid = true;
  return catalog;
}

bool ParsedCatalogMatchesSnapshot(
    const SpaceRegistry::LoadedCatalog& parsed,
    const workspace::WorkspaceSnapshot& snapshot,
    std::string_view startup_active_space_id) {
  if (parsed.startup_active_space_id != startup_active_space_id ||
      parsed.spaces.size() != snapshot.spaces.size()) {
    return false;
  }
  for (size_t index = 0; index < snapshot.spaces.size(); ++index) {
    const Space& loaded = parsed.spaces[index];
    const workspace::SpaceRecord& expected = snapshot.spaces[index];
    if (UuidToString(loaded.id) != expected.id.value() ||
        loaded.profile_key != expected.profile_key.value() ||
        loaded.name != expected.name || loaded.icon != expected.icon ||
        loaded.theme_colors != expected.theme_colors ||
        loaded.theme_grain != expected.theme_grain ||
        loaded.theme_appearance != expected.theme_appearance ||
        loaded.theme_translucency != expected.theme_translucency ||
        loaded.theme_sidebar_glass != expected.theme_sidebar_glass ||
        loaded.theme_palette_glass != expected.theme_palette_glass) {
      return false;
    }
  }
  return true;
}

}  // namespace

ProfileDeletionRebindQueue::ProfileDeletionRebindQueue(Operation operation)
    : operation_(std::move(operation)) {}

ProfileDeletionRebindQueue::~ProfileDeletionRebindQueue() = default;

void ProfileDeletionRebindQueue::Start(std::vector<std::string> space_ids,
                                       std::string profile_key) {
  for (const std::string& space_id : space_ids) {
    auto [it, inserted] =
        pending_.try_emplace(space_id, Pending{profile_key, 0});
    if (!inserted && it->second.profile_key != profile_key) {
      it->second = Pending{profile_key, 0};
    }
  }
  SchedulePump(base::TimeDelta());
}

void ProfileDeletionRebindQueue::Pump() {
  if (in_flight_ || pending_.empty()) {
    return;
  }
  const auto& [space_id, pending] = *pending_.begin();
  in_flight_ = true;
  operation_.Run(
      space_id, pending.profile_key,
      base::BindOnce(&ProfileDeletionRebindQueue::OnComplete,
                     weak_factory_.GetWeakPtr(), space_id,
                     pending.profile_key));
}

void ProfileDeletionRebindQueue::OnComplete(std::string space_id,
                                            std::string profile_key,
                                            Result result) {
  in_flight_ = false;
  auto found = pending_.find(space_id);
  if (found == pending_.end() || found->second.profile_key != profile_key) {
    SchedulePump(base::TimeDelta());
    return;
  }
  if (result == Result::kCommitted ||
      result == Result::kTerminalFailure) {
    if (result == Result::kTerminalFailure) {
      LOG(ERROR) << "Tangent spaces: terminal profile-deletion rebind "
                    "failure for space "
                 << space_id << "; continuing queued recovery";
    }
    pending_.erase(found);
    SchedulePump(base::TimeDelta());
    return;
  }
  const size_t failure = found->second.failures++;
  SchedulePump(kProfileDeletionRetryDelays[std::min(
      failure, kProfileDeletionRetryDelays.size() - 1)]);
}

void ProfileDeletionRebindQueue::SchedulePump(base::TimeDelta delay) {
  if (in_flight_ || retry_timer_.IsRunning()) {
    return;
  }
  retry_timer_.Start(FROM_HERE, delay,
                     base::BindOnce(&ProfileDeletionRebindQueue::Pump,
                                    weak_factory_.GetWeakPtr()));
}

Space::Space() = default;
Space::~Space() = default;
Space::Space(const Space&) = default;
Space& Space::operator=(const Space&) = default;

// static
std::string SpaceRegistry::IdToString(const std::array<uint8_t, 16>& id) {
  return UuidToString(id);
}

// static
SpaceRegistry* SpaceRegistry::GetInstance() {
  static base::NoDestructor<SpaceRegistry> instance;
  return instance.get();
}

// static
std::unique_ptr<SpaceRegistry> SpaceRegistry::CreateForTesting(
    base::FilePath storage_path,
    WriteCallback write_callback) {
  return std::unique_ptr<SpaceRegistry>(
      new SpaceRegistry(std::move(storage_path), std::move(write_callback)));
}

SpaceRegistry::SpaceRegistry() : SpaceRegistry(base::FilePath(), {}) {}

SpaceRegistry::SpaceRegistry(base::FilePath storage_path,
                             WriteCallback write_callback)
    : storage_path_for_testing_(std::move(storage_path)),
      write_callback_for_testing_(std::move(write_callback)) {
  Load();
}

SpaceRegistry::~SpaceRegistry() = default;

SpaceRegistry::LoadedCatalog SpaceRegistry::TakeLoadedCatalogForHydration() {
  return LoadedCatalog{std::move(loaded_spaces_), startup_active_space_id_};
}

// static
SpaceRegistry::LoadedCatalog SpaceRegistry::ParseCatalogForTesting(
    const std::string& contents,
    bool* structurally_valid) {
  return ParseCatalog(contents, structurally_valid);
}

// static
std::string SpaceRegistry::ProfileDeletionTargetForTesting(
    std::string_view deleted_key,
    const workspace::WorkspaceSnapshot& snapshot,
    const std::vector<std::string>& available_profile_keys) {
  return ProfileDeletionTarget(deleted_key, snapshot, available_profile_keys);
}

void SpaceRegistry::UpdateProfileKeepAlives() {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager) {
    return;  // Early startup / unit tests; retried on the next mutation.
  }
  if (!profile_manager_observation_.IsObserving()) {
    // Lazy registration (GetInstance can run before a ProfileManager exists).
    // NoDestructor means no destructor-side Remove; the observation ends in
    // OnProfileManagerDestroying instead.
    profile_manager_observation_.Observe(manager);
  }
  const std::set<std::string>& referenced = projected_profile_keys_;
  // Release pins for profiles no space references anymore, so an orphaned
  // profile can unload normally once its windows close.
  std::erase_if(profile_keep_alives_, [&](const auto& entry) {
    return !referenced.count(entry.first);
  });
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return;
  }
  for (const std::string& profile_key : referenced) {
    if (profile_keep_alives_.count(profile_key)) {
      continue;
    }
    Profile* profile =
        manager->GetProfileByPath(user_data_dir.Append(profile_key));
    if (!profile) {
      continue;  // Not loaded yet; acquired in OnProfileAdded when it loads.
    }
    // kAppWindow is the closest existing origin for "an embedder surface (the
    // space rail) needs this profile"; the origin only affects metrics.
    if (std::unique_ptr<ScopedProfileKeepAlive> keep_alive =
            ScopedProfileKeepAlive::TryAcquire(
                profile, ProfileKeepAliveOrigin::kAppWindow)) {
      VLOG(1) << "Tangent spaces: keep-alive acquired for profile "
              << profile_key;
      profile_keep_alives_[profile_key] = std::move(keep_alive);
    }
  }
}

void SpaceRegistry::OnProfileAdded(Profile* profile) {
  // A referenced profile may have just finished loading (e.g. the transplant
  // controller reloading a space's profile that had been destroyed when its
  // last window closed): pin it now.
  UpdateProfileKeepAlives();
}

void SpaceRegistry::OnProfileMarkedForPermanentDeletion(Profile* profile) {
  // The user deleted the profile from Chrome's own UI: release our pin FIRST
  // so the deletion proceeds.
  const std::string deleted_key = profile->GetBaseName().AsUTF8Unsafe();
  profile_keep_alives_.erase(deleted_key);

  // Profile-deletion rebind (docs/tab-model.md, "Profile binding and
  // lifetime"): spaces still bound to the deleted key re-bind to the default
  // profile. Without this, stale profile_key values linger forever: switches
  // to those spaces try to load a profile directory that no longer exists.
  const workspace::WorkspaceSnapshot snapshot =
      TangentWorkspaceService::GetInstance()->CatalogSnapshot();
  std::vector<std::string> available_profile_keys;
  if (ProfileManager* manager =
          g_browser_process ? g_browser_process->profile_manager() : nullptr) {
    for (ProfileAttributesEntry* entry :
         manager->GetProfileAttributesStorage().GetAllProfilesAttributes()) {
      if (!entry || entry->IsOmitted() || entry->IsSigninRequired()) {
        continue;
      }
      available_profile_keys.push_back(
          entry->GetPath().BaseName().AsUTF8Unsafe());
    }
  }
  const std::string target_key =
      ProfileDeletionTarget(deleted_key, snapshot, available_profile_keys);
  if (target_key.empty()) {
    LOG(ERROR) << "Tangent spaces: profile '" << deleted_key
               << "' deleted with no surviving regular profile";
    return;
  }
  std::vector<std::string> rebound_space_ids;
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    if (space.profile_key.value() != deleted_key) {
      continue;
    }
    rebound_space_ids.push_back(space.id.value());
    VLOG(1) << "Tangent spaces: profile '" << deleted_key << "' deleted; space "
            << space.id.value() << " re-bound to '" << target_key << "'";
  }
  if (rebound_space_ids.empty()) {
    return;
  }
  // Runtime rebind through the workspace service (moves the binding and
  // re-presents affected viewports, falling back to checked Landing) —
  // DEFERRED: this notification fires inside the profile-deletion flow, and
  // host retirement walks Browsers that are mid-teardown right now.
  if (!profile_deletion_rebind_queue_) {
    profile_deletion_rebind_queue_ =
        std::make_unique<ProfileDeletionRebindQueue>(base::BindRepeating(
            [](const std::string& space_id, const std::string& profile_key,
               ProfileDeletionRebindQueue::Completion completion) {
              TangentWorkspaceService::GetInstance()->RebindSpaceProfile(
                  space_id, profile_key,
                  base::BindOnce(
                      [](ProfileDeletionRebindQueue::Completion completion,
                         workspace::RebindSpaceProfileResult result) {
                        using QueueResult =
                            ProfileDeletionRebindQueue::Result;
                        if (result.status == workspace::Status::kOk &&
                            result.profile_binding_committed) {
                          std::move(completion).Run(QueueResult::kCommitted);
                          return;
                        }
                        switch (result.status) {
                          case workspace::Status::kInvalidArgument:
                          case workspace::Status::kAlreadyExists:
                          case workspace::Status::kNotFound:
                          case workspace::Status::kProfileMismatch:
                            std::move(completion).Run(
                                QueueResult::kTerminalFailure);
                            return;
                          case workspace::Status::kOk:
                          case workspace::Status::kHostConflict:
                          case workspace::Status::kClaimedByOtherViewport:
                          case workspace::Status::kSpaceBusy:
                          case workspace::Status::kStaleRequest:
                          case workspace::Status::kInvalidStage:
                          case workspace::Status::kProfileLoadFailed:
                          case workspace::Status::kHostPreparationFailed:
                          case workspace::Status::kPresentationFailed:
                          case workspace::Status::kPersistenceFailed:
                            std::move(completion).Run(
                                QueueResult::kRetryableFailure);
                            return;
                        }
                      },
                      std::move(completion)));
            }));
  }
  profile_deletion_rebind_queue_->Start(std::move(rebound_space_ids),
                                        target_key);
}

void SpaceRegistry::OnProfileManagerDestroying() {
  // Shutdown: drop every pin while the ProfileManager can still process the
  // releases (the actual RemoveKeepAlive is a posted task that no-ops safely
  // during shutdown), and end the observation — the manager's observer list
  // CHECKs emptiness on destruction. Removal during this notification is
  // supported by base::ObserverList.
  profile_keep_alives_.clear();
  profile_manager_observation_.Reset();
}

void SpaceRegistry::ProjectSnapshot(
    const workspace::WorkspaceSnapshot& snapshot) {
  projected_profile_keys_.clear();
  std::set<std::string> catalog_ids;
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    projected_profile_keys_.insert(space.profile_key.value());
    catalog_ids.insert(space.id.value());
  }
  for (const workspace::ViewportRecord& viewport : snapshot.viewports) {
    if (viewport.focused && viewport.committed_space_id) {
      startup_active_space_id_ = viewport.committed_space_id->value();
      break;
    }
  }
  if (!catalog_ids.contains(startup_active_space_id_)) {
    startup_active_space_id_ = snapshot.spaces.empty()
                                   ? std::string()
                                   : snapshot.spaces.front().id.value();
  }
  UpdateProfileKeepAlives();
  if (snapshot.revision == synchronously_persisted_revision_) {
    pending_snapshot_.reset();
    persistence_attempts_ = 1;
    persistence_receipt_ = {PersistenceStatus::kClean, snapshot.revision, 1,
                            std::string()};
    return;
  }
  pending_snapshot_ = std::make_unique<workspace::WorkspaceSnapshot>(snapshot);
  persistence_attempts_ = 0;
  persistence_receipt_ = {PersistenceStatus::kDirty, snapshot.revision, 0,
                          std::string()};
  if (persistence_retry_timer_.IsRunning()) {
    persistence_retry_timer_.Stop();
    persistence_write_pending_ = false;
  }
  if (persistence_write_pending_) {
    return;
  }
  ScheduleFlush(base::TimeDelta());
}

bool SpaceRegistry::PersistSnapshotNow(
    const workspace::WorkspaceSnapshot& snapshot,
    std::string* error) {
  const std::string previous_active_space_id = startup_active_space_id_;
  std::set<std::string> candidate_profile_keys;
  std::set<std::string> catalog_ids;
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    candidate_profile_keys.insert(space.profile_key.value());
    catalog_ids.insert(space.id.value());
  }
  // The startup hint is historical focus, not catalog order. A synchronous
  // catalog commit while the app is deactivated must preserve the previous
  // valid choice exactly like ProjectSnapshot's write-behind path.
  std::string candidate_active_space_id =
      catalog_ids.contains(previous_active_space_id) ? previous_active_space_id
                                                     : std::string();
  for (const workspace::ViewportRecord& viewport : snapshot.viewports) {
    if (viewport.focused && viewport.committed_space_id) {
      candidate_active_space_id = viewport.committed_space_id->value();
      break;
    }
  }
  if (!catalog_ids.contains(candidate_active_space_id)) {
    candidate_active_space_id = snapshot.spaces.empty()
                                    ? std::string()
                                    : snapshot.spaces.front().id.value();
  }

  // Save serializes startup_active_space_id_; expose the candidate only for
  // the duration of this checked write and restore the previous durable
  // metadata if the write is rejected.
  startup_active_space_id_ = std::move(candidate_active_space_id);
  if (!Save(snapshot, error)) {
    startup_active_space_id_ = previous_active_space_id;
    persistence_receipt_ = {PersistenceStatus::kFailed, snapshot.revision, 1,
                            *error};
    return false;
  }

  if (persistence_retry_timer_.IsRunning()) {
    persistence_retry_timer_.Stop();
  }
  persistence_write_pending_ = false;
  pending_snapshot_.reset();
  projected_profile_keys_ = std::move(candidate_profile_keys);
  synchronously_persisted_revision_ = snapshot.revision;
  persistence_attempts_ = 1;
  persistence_receipt_ = {PersistenceStatus::kClean, snapshot.revision, 1,
                          std::string()};
  UpdateProfileKeepAlives();
  return true;
}

void SpaceRegistry::ScheduleFlush(base::TimeDelta delay) {
  persistence_write_pending_ = true;
  if (delay.is_zero()) {
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&SpaceRegistry::FlushPendingSnapshot,
                                  weak_factory_.GetWeakPtr()));
    return;
  }
  persistence_retry_timer_.Start(
      FROM_HERE, delay,
      base::BindOnce(&SpaceRegistry::FlushPendingSnapshot,
                     weak_factory_.GetWeakPtr()));
}

void SpaceRegistry::FlushPendingSnapshot() {
  persistence_write_pending_ = false;
  if (!pending_snapshot_) {
    return;
  }
  ++persistence_attempts_;
  std::string error;
  if (Save(*pending_snapshot_, &error)) {
    persistence_receipt_ = {PersistenceStatus::kClean,
                            pending_snapshot_->revision, persistence_attempts_,
                            std::string()};
    pending_snapshot_.reset();
    return;
  }

  persistence_receipt_ = {persistence_attempts_ < kMaxPersistenceAttempts
                              ? PersistenceStatus::kRetrying
                              : PersistenceStatus::kFailed,
                          pending_snapshot_->revision, persistence_attempts_,
                          error};
  if (persistence_attempts_ < kMaxPersistenceAttempts) {
    ScheduleFlush(kPersistenceRetryDelays[persistence_attempts_ - 1]);
    return;
  }
  // Retain pending_snapshot_: a later projection retries the newest complete
  // catalog instead of forgetting a permanently failed creation.
  LOG(ERROR) << "Tangent spaces persistence failed after "
             << persistence_attempts_ << " attempts: " << error;
}

base::FilePath SpaceRegistry::StoragePath() const {
  if (!storage_path_for_testing_.empty()) {
    return storage_path_for_testing_;
  }
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return base::FilePath();
  }
  return user_data_dir.Append("TangentSpaces.json");
}

void SpaceRegistry::Load() {
  // Read on the UI thread, before anything asks for a space.
  base::FilePath path = StoragePath();
  if (path.empty()) {
    return;
  }
  std::string contents;
  if (!base::ReadFileToStringWithMaxSize(path, &contents, kMaxCatalogBytes)) {
    if (base::PathExists(path)) {
      durable_authority_unestablished_ = true;
      LOG(ERROR) << "tangent-diag: TangentSpaces.json exceeds "
                 << kMaxCatalogBytes
                 << " bytes or could not be read; preserving the existing "
                    "storage object and blocking replacement until restart";
    }
    return;  // First run only when the storage object is genuinely absent.
  }
  bool structurally_valid = false;
  LoadedCatalog catalog = ParseCatalog(contents, &structurally_valid);
  if (!structurally_valid) {
    durable_authority_unestablished_ = true;
    LOG(ERROR) << "tangent-diag: TangentSpaces.json structurally invalid; "
                  "using an empty in-memory startup projection and blocking "
                  "replacement of the durable object until restart";
    loaded_spaces_.clear();
    startup_active_space_id_.clear();
    return;
  }
  loaded_spaces_ = std::move(catalog.spaces);
  startup_active_space_id_ = std::move(catalog.startup_active_space_id);
}

bool SpaceRegistry::Save(const workspace::WorkspaceSnapshot& snapshot,
                         std::string* error) {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    *error = "storage path is unavailable";
    return false;
  }
  if (durable_authority_unestablished_) {
    *error =
        "the existing catalog authority could not be established at startup; "
        "replacement is blocked until restart";
    return false;
  }

  base::ListValue spaces;
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    base::DictValue entry;
    entry.Set("id", space.id.value());
    entry.Set("name", space.name);
    entry.Set("icon", space.icon);
    entry.Set("profile", space.profile_key.value());
    base::ListValue theme_colors;
    for (const std::string& color : space.theme_colors) {
      theme_colors.Append(color);
    }
    base::DictValue theme;
    theme.Set("colors", std::move(theme_colors));
    theme.Set("grain", space.theme_grain);
    theme.Set("appearance", space.theme_appearance);
    theme.Set("translucency", space.theme_translucency);
    theme.Set("sidebar_glass", space.theme_sidebar_glass);
    theme.Set("palette_glass", space.theme_palette_glass);
    entry.Set("theme", std::move(theme));
    spaces.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set("spaces", std::move(spaces));
  if (!startup_active_space_id_.empty()) {
    root.Set("active_space", startup_active_space_id_);
  }

  std::optional<std::string> json =
      base::WriteJsonWithOptions(root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (!json) {
    *error = "catalog serialization failed";
    return false;
  }
  // The atomic write is the catalog transaction's durable receipt. Verify the
  // exact bytes through the startup parser before they can replace the prior
  // file: a successful rename must never persist a representation that a
  // fresh process would discard wholesale.
  bool structurally_valid = false;
  LoadedCatalog parsed = ParseCatalog(*json, &structurally_valid);
  if (!structurally_valid ||
      !ParsedCatalogMatchesSnapshot(parsed, snapshot,
                                    startup_active_space_id_)) {
    *error = "serialized catalog does not round-trip through startup loader";
    return false;
  }
  const bool written =
      write_callback_for_testing_
          ? write_callback_for_testing_.Run(path, *json)
          : base::ImportantFileWriter::WriteFileAtomically(path, *json);
  if (!written) {
    *error = "atomic write failed for " + path.AsUTF8Unsafe();
    return false;
  }
  return true;
}

}  // namespace tangent
