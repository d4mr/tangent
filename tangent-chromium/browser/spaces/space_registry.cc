// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/spaces/space_registry.h"

#include <algorithm>
#include <cstdio>
#include <set>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/files/safe_base_name.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/sync/profile_recorder.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/production_backends.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent {

namespace {

constexpr size_t kMaxPersistenceAttempts = 4;
constexpr size_t kMaxCatalogBytes = 4 * 1024 * 1024;
constexpr size_t kMaxSpaces = 512;
constexpr size_t kMaxProfileKeyBytes = 255;
// The catalog's on-disk shape. A file without the key predates versioning and
// has exactly the version-1 shape. Bump only with a parser for the new shape.
constexpr int kCatalogSchemaVersion = 2;
constexpr char kSchemaVersionKey[] = "schema_version";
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
// Retryable failures per space before it ends terminal: one per delay, then
// the attempt after the last delay.
constexpr size_t kProfileDeletionMaxFailures =
    kProfileDeletionRetryDelays.size() + 1;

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

// The regular profiles a space can be rebound to: not omitted, not locked,
// and not already on their way out.
std::vector<std::string> AvailableProfileKeys() {
  std::vector<std::string> keys;
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager) {
    return keys;
  }
  for (ProfileAttributesEntry* entry :
       manager->GetProfileAttributesStorage().GetAllProfilesAttributes()) {
    if (!entry || entry->IsOmitted() || entry->IsSigninRequired() ||
        !IsProfileId(entry->GetPath().BaseName()) ||
        ProfileDeletionPending(entry->GetPath())) {
      continue;
    }
    keys.push_back(entry->GetPath().BaseName().AsUTF8Unsafe());
  }
  return keys;
}

// A recognized but incompatible schema must never trigger backup recovery.
SpaceRegistry::LoadedCatalog ParseCatalog(const std::string& contents,
                                          bool* structurally_valid,
                                          int* incompatible_schema = nullptr) {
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
  const base::Value* schema_version = root.Find(kSchemaVersionKey);
  if (schema_version &&
      (!schema_version->is_int() || schema_version->GetInt() < 1)) {
    return catalog;
  }
  const int version = schema_version ? schema_version->GetInt() : 1;
  if (version != kCatalogSchemaVersion) {
    if (incompatible_schema) {
      *incompatible_schema = version;
    }
    return catalog;
  }
  const bool has_active_space = root.Find("active_space") != nullptr;
  const auto* sync = root.FindDict("sync");
  if (sync) {
    catalog.recording = sync->Clone();
    if (catalog.recording.contains("orders"))
      return {};
  }
  if (root.size() != 2u + (has_active_space ? 1u : 0u) + (sync ? 1u : 0u) ||
      !root.Find("spaces")) {
    return catalog;
  }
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
    const std::string* icon = dict.FindString("icon");
    const base::DictValue* theme = dict.FindDict("theme");
    const auto* order = dict.FindString("order");
    if (dict.size() != (order ? 6u : 5u) || !id_string || !name || !icon ||
        !profile_key || !theme || profile_key->empty() ||
        !workspace::WorkspaceState::IsValidSpaceName(*name) ||
        profile_key->size() > kMaxProfileKeyBytes ||
        icon->size() > workspace::WorkspaceState::kMaxSpaceIconBytes ||
        !workspace::WorkspaceState::IsCanonicalSpaceIcon(*icon)) {
      return {};
    }
    std::optional<workspace::DurableProfileKey> durable_profile_key =
        workspace::DurableProfileKey::CreateExact(*profile_key);
    if (!durable_profile_key) {
      return {};
    }
    auto id = UuidFromString(*id_string);
    const std::string canonical_id = id ? UuidToString(*id) : std::string();
    if (!id || canonical_id.empty() || !ids.insert(canonical_id).second) {
      return {};
    }

    if (order) {
      if (order->empty() || order->back() == '0' ||
          order->find_first_not_of("0123456789abcdef") != std::string::npos)
        return {};
      catalog.recording.EnsureDict("orders")->Set(canonical_id, *order);
    }
    Space space(std::move(*durable_profile_key));
    space.id = *id;
    space.name = *name;
    space.icon = *icon;
    if (theme->size() != 4u) {
      return {};
    }
    const base::ListValue* colors = theme->FindList("colors");
    const base::Value* grain = theme->Find("grain");
    const base::Value* appearance = theme->Find("appearance");
    const base::Value* translucency = theme->Find("translucency");
    if (!colors ||
        colors->size() > workspace::WorkspaceState::kMaxThemeColors || !grain ||
        !grain->is_double() || !appearance || !appearance->is_int() ||
        !translucency || !translucency->is_double()) {
      return {};
    }
    for (const base::Value& color : *colors) {
      if (!color.is_string()) {
        return {};
      }
      space.theme_colors.push_back(color.GetString());
    }
    space.theme_grain = grain->GetDouble();
    space.theme_appearance = appearance->GetInt();
    space.theme_translucency = translucency->GetDouble();
    // The state's one theme rule, the same one every write passed.
    if (!workspace::WorkspaceState::IsValidSpaceTheme(
            space.theme_colors, space.theme_grain, space.theme_appearance,
            space.theme_translucency)) {
      return {};
    }
    catalog.spaces.push_back(std::move(space));
  }
  if (!catalog.startup_active_space_id.empty() &&
      !ids.contains(catalog.startup_active_space_id)) {
    return {};
  }
  if (const auto* orders = catalog.recording.FindDict("orders")) {
    if (orders->size() != catalog.spaces.size())
      return {};
    std::ranges::sort(catalog.spaces, {}, [orders](const Space& row) {
      auto id = UuidToString(row.id);
      return std::pair(*orders->FindString(id), id);
    });
  }
  catalog.outcome = SpaceRegistry::LoadOutcome::kLoaded;
  *structurally_valid = true;
  return catalog;
}

bool ParsedCatalogMatchesSnapshot(
    const SpaceRegistry::LoadedCatalog& parsed,
    const workspace::DurableCatalogSnapshot& snapshot,
    std::string_view startup_active_space_id) {
  if (parsed.startup_active_space_id != startup_active_space_id ||
      parsed.spaces.size() != snapshot.contents.spaces.size()) {
    return false;
  }
  for (size_t index = 0; index < snapshot.contents.spaces.size(); ++index) {
    const Space& loaded = parsed.spaces[index];
    const workspace::SpaceSeed& expected = snapshot.contents.spaces[index];
    if (UuidToString(loaded.id) != expected.id.value() ||
        loaded.profile_key.value() != expected.profile_key.value() ||
        loaded.name != expected.name || loaded.icon != expected.icon ||
        loaded.theme_colors != expected.theme_colors ||
        loaded.theme_grain != expected.theme_grain ||
        loaded.theme_appearance != expected.theme_appearance ||
        loaded.theme_translucency != expected.theme_translucency) {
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
        pending_.try_emplace(space_id, Pending{profile_key});
    if (!inserted && it->second.profile_key != profile_key) {
      it->second = Pending{profile_key};
    }
  }
  SchedulePump(base::TimeDelta());
}

void ProfileDeletionRebindQueue::Pump() {
  if (in_flight_ || pending_.empty()) {
    return;
  }
  // The due space that has waited longest; a space in backoff is skipped,
  // so one failing space never holds the rest behind it.
  const base::TimeTicks now = base::TimeTicks::Now();
  auto next = pending_.end();
  for (auto it = pending_.begin(); it != pending_.end(); ++it) {
    if (next == pending_.end() ||
        it->second.not_before < next->second.not_before) {
      next = it;
    }
  }
  if (next->second.not_before > now) {
    SchedulePump(next->second.not_before - now);
    return;
  }
  const std::string space_id = next->first;
  const std::string profile_key = next->second.profile_key;
  in_flight_ = true;
  operation_.Run(space_id, profile_key,
                 base::BindOnce(&ProfileDeletionRebindQueue::OnComplete,
                                weak_factory_.GetWeakPtr(), space_id,
                                profile_key));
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
  if (result == Result::kRetryableFailure &&
      ++found->second.failures >= kProfileDeletionMaxFailures) {
    result = Result::kTerminalFailure;
  }
  if (result == Result::kCommitted ||
      result == Result::kTerminalFailure) {
    if (result == Result::kTerminalFailure) {
      LOG(ERROR) << "Tangent spaces: terminal profile-deletion rebind "
                    "failure for space "
                 << space_id << " after " << found->second.failures
                 << " retryable failures; continuing queued recovery";
    }
    pending_.erase(found);
    SchedulePump(base::TimeDelta());
    return;
  }
  found->second.not_before =
      base::TimeTicks::Now() +
      kProfileDeletionRetryDelays[found->second.failures - 1];
  SchedulePump(base::TimeDelta());
}

void ProfileDeletionRebindQueue::SchedulePump(base::TimeDelta delay) {
  if (in_flight_) {
    return;
  }
  // A sooner pump replaces a later one: a new or due space must not wait
  // out another space's backoff.
  if (retry_timer_.IsRunning() &&
      retry_timer_.desired_run_time() <= base::TimeTicks::Now() + delay) {
    return;
  }
  retry_timer_.Start(FROM_HERE, delay,
                     base::BindOnce(&ProfileDeletionRebindQueue::Pump,
                                    weak_factory_.GetWeakPtr()));
}

Space::Space(workspace::DurableProfileKey profile_key)
    : profile_key(std::move(profile_key)) {}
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
  return LoadedCatalog{
      load_outcome_, std::move(loaded_spaces_), {}, startup_active_space_id_};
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
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(profile_key);
    Profile* profile =
        durable_profile
            ? manager->GetProfileByPath(
                  user_data_dir.Append(durable_profile->basename().path()))
            : nullptr;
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
  const std::string deleted_key = profile->GetBaseName().AsUTF8Unsafe();
  BookmarksOpened({}, deleted_key);

  // Peeks are retired BEFORE the pin is released (docs/peek.md, "Closing and
  // lifetime", step 1): parking an overlay and destroying a kPeek tab both need
  // this Profile, its favourites host, and the viewport presenters alive. After
  // the keep-alive drops they may not be.
  TangentWorkspaceService::GetInstance()->RetirePeeksForProfile(deleted_key);

  // The pin is NOT released here. A backstop rebind below moves a space out
  // of the deleted profile, saved folder included, and that folder is read
  // from this profile's BookmarkModel; the pin keeps the Profile alive until
  // the last space bound to it has moved, when UpdateProfileKeepAlives drops
  // it because no space references the key. Chromium's deletion does not
  // wait on this pin: it only delays destroying the Profile object.

  // Backstop rebind (docs/tab-model.md, "Profile binding and lifetime"). A
  // deletion that came through DivertProfileDeletion moved every bound space
  // before it started, so this finds none. Only a deletion that bypassed the
  // gateway (an ephemeral profile's cleanup) still has spaces bound here, and
  // they re-bind without their open tabs, which Chromium already closed.
  // Without it, stale profile_key values would linger: switches to those
  // spaces would try to load a profile directory that no longer exists.
  const workspace::WorkspaceSnapshot snapshot =
      TangentWorkspaceService::GetInstance()->CatalogSnapshot();
  const std::string target_key =
      ProfileDeletionTarget(deleted_key, snapshot, AvailableProfileKeys());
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

SpaceRegistry::PendingProfileDeletion::PendingProfileDeletion() = default;
SpaceRegistry::PendingProfileDeletion::PendingProfileDeletion(
    PendingProfileDeletion&&) = default;
SpaceRegistry::PendingProfileDeletion&
SpaceRegistry::PendingProfileDeletion::operator=(PendingProfileDeletion&&) =
    default;
SpaceRegistry::PendingProfileDeletion::~PendingProfileDeletion() = default;

bool SpaceRegistry::DivertProfileDeletion(
    const base::FilePath& profile_dir,
    base::OnceCallback<void(Profile*)>& callback,
    ProfileMetrics::ProfileDelete deletion_source,
    const base::RepeatingCallback<bool()>& authorize) {
  const auto deleted_key = profile_dir.BaseName().AsUTF8Unsafe();
  if (pending_profile_deletion_) {
    // A second removal must never choose the first one's source or target.
    // Coalesce duplicates and decline competitors, including sync requests.
    if (pending_profile_deletion_->profile_dir != profile_dir) {
      TangentBrowserView::ReportProfileDeletionRefused(
          deleted_key, ProfileDeletionRefusal::kDeletionInProgress);
    }
    callback.Reset();
    return true;
  }
  const auto snapshot =
      TangentWorkspaceService::GetInstance()->CatalogSnapshot();
  const bool has_spaces = std::ranges::any_of(
      snapshot.spaces,
      [&](const auto& s) { return s.profile_key.value() == deleted_key; });
  if (!has_spaces && profile_recorder_ &&
      profile_recorder_->NeedsBookmarks(deleted_key)) {
    profile_recorder_->WaitForBookmarks(
        deleted_key,
        base::BindOnce(
            [](base::FilePath path, base::OnceCallback<void(Profile*)> callback,
               ProfileMetrics::ProfileDelete source,
               base::RepeatingCallback<bool()> authorize) {
              if (g_browser_process && !g_browser_process->IsShuttingDown() &&
                  g_browser_process->profile_manager()) {
                g_browser_process->profile_manager()
                    ->GetDeleteProfileHelper()
                    .MaybeScheduleProfileForDeletion(path, std::move(callback),
                                                     source,
                                                     std::move(authorize));
              }
            },
            profile_dir, std::move(callback), deletion_source, authorize));
    return true;
  }

  auto& pending = pending_profile_deletion_.emplace();
  pending.profile_dir = profile_dir;
  if (!has_spaces && !HasWindowsForDeletion(profile_dir)) {
    // Chromium may wait for beforeunload, cancel, or drop its callback
    // without invoking it. Hold the reservation for that exact lifetime.
    callback = base::BindOnce(
        [](base::ScopedClosureRunner release,
           base::OnceCallback<void(Profile*)> done, Profile* profile) {
          release.RunAndReset();
          if (done) {
            std::move(done).Run(profile);
          }
        },
        base::ScopedClosureRunner(
            base::BindOnce(&SpaceRegistry::ReleaseProfileDeletion,
                           weak_factory_.GetWeakPtr())),
        std::move(callback));
    return false;
  }
  pending.callback = std::move(callback);
  pending.deletion_source = deletion_source;
  pending.authorize = authorize;
  // Leave the GPUI event and any coordinator dispatch before constructing
  // a window. LoadProfile can synchronously run its completion.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&SpaceRegistry::BeginProfileDeletion,
                                weak_factory_.GetWeakPtr()));
  return true;
}

void SpaceRegistry::ReleaseProfileDeletion() {
  pending_profile_deletion_.reset();
}

void SpaceRegistry::RefuseProfileDeletion(ProfileDeletionRefusal reason) {
  LOG(WARNING) << "Profile deletion refused, reason "
               << static_cast<int>(reason);
  const auto key = pending_profile_deletion_->profile_dir.BaseName().value();
  ReleaseProfileDeletion();
  TangentBrowserView::ReportProfileDeletionRefused(key, reason);
}

void SpaceRegistry::BeginProfileDeletion() {
  if (!g_browser_process || g_browser_process->IsShuttingDown() ||
      !g_browser_process->profile_manager()) {
    return ReleaseProfileDeletion();
  }
  auto* manager = g_browser_process->profile_manager();
  auto& pending = *pending_profile_deletion_;
  if (!manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
          pending.profile_dir) ||
      ProfileDeletionPending(pending.profile_dir) ||
      (pending.authorize && !pending.authorize.Run())) {
    return ReleaseProfileDeletion();
  }
  if (Profile* source = manager->GetProfileByPath(pending.profile_dir)) {
    pending.source_pin = ScopedProfileKeepAlive::TryAcquire(
        source, ProfileKeepAliveOrigin::kProfileDeletionProcess);
    if (!pending.source_pin) {
      return RefuseProfileDeletion(ProfileDeletionRefusal::kWindowCouldNotMove);
    }
  }
  const auto key = pending.profile_dir.BaseName().value();
  // A sync removal already chose a survivor when it moved the spaces.
  // Its guard can be revoked while the profile is loading.
  pending.target_key =
      pending.authorize && profile_recorder_
          ? profile_recorder_->ReplacementFor(key).value_or("")
          : ProfileDeletionTarget(
                key, TangentWorkspaceService::GetInstance()->CatalogSnapshot(),
                AvailableProfileKeys());
  auto ready = base::BindOnce(&SpaceRegistry::OnProfileDeletionTargetReady,
                              weak_factory_.GetWeakPtr());
  if (pending.target_key.empty()) {
    if (pending.authorize) {
      return RefuseProfileDeletion(ProfileDeletionRefusal::kNoProfileForSpaces);
    }
    // Chromium owns this provisional profile. As in profile creation,
    // dropping the creation pin without promoting it retires it. A failed
    // window batch must not leave a new profile in Settings or sync.
    ProfileManager::CreateMultiProfileAsync(
        manager->GetProfileAttributesStorage().ChooseNameForNewProfile(),
        profiles::GetPlaceholderAvatarIndex(), /*is_hidden=*/true,
        std::move(ready));
    return;
  }
  // LoadProfile also delivers nullptr on synchronous failure. One callback
  // owns the operation throughout, so no late second completion can settle
  // a retry of the same profile.
  manager->LoadProfile(base::FilePath::FromUTF8Unsafe(pending.target_key),
                       /*incognito=*/false, std::move(ready));
}

void SpaceRegistry::OnProfileDeletionTargetReady(Profile* target) {
  if (!g_browser_process || g_browser_process->IsShuttingDown()) {
    return ReleaseProfileDeletion();
  }
  auto& pending = *pending_profile_deletion_;
  const bool creating = pending.target_key.empty();
  if (!target || !target->IsRegularProfile() ||
      target->GetPath() == pending.profile_dir) {
    return RefuseProfileDeletion(ProfileDeletionRefusal::kNoProfileForSpaces);
  }
  pending.target_pin = ScopedProfileKeepAlive::TryAcquire(
      target, creating ? ProfileKeepAliveOrigin::kProfileCreationFlow
                       : ProfileKeepAliveOrigin::kProfileDeletionProcess);
  auto& storage =
      g_browser_process->profile_manager()->GetProfileAttributesStorage();
  const auto& path = target->GetPath();
  auto* entry = storage.GetProfileAttributesWithPath(path);
  if (!pending.target_pin || !entry || !IsProfileId(path.BaseName()) ||
      entry->IsSigninRequired() || ProfileDeletionPending(path) ||
      !storage.GetProfileAttributesWithPath(pending.profile_dir) ||
      ProfileDeletionPending(pending.profile_dir) ||
      (pending.authorize && !pending.authorize.Run())) {
    return RefuseProfileDeletion(ProfileDeletionRefusal::kNoProfileForSpaces);
  }
  if (creating) {
    if (!entry->IsOmitted() || !entry->IsEphemeral() ||
        target->GetPrefs()->GetBoolean(prefs::kForceEphemeralProfiles)) {
      return RefuseProfileDeletion(ProfileDeletionRefusal::kNoProfileForSpaces);
    }
    pending.target_key = path.BaseName().value();
  } else if (entry->IsOmitted() ||
             path.BaseName().value() != pending.target_key ||
             (pending.authorize && profile_recorder_ &&
              profile_recorder_->ReplacementFor(
                  pending.profile_dir.BaseName().value()) !=
                  pending.target_key)) {
    return RefuseProfileDeletion(ProfileDeletionRefusal::kNoProfileForSpaces);
  }
  if (!MoveWindowsForDeletion(pending.profile_dir, target)) {
    return RefuseProfileDeletion(ProfileDeletionRefusal::kWindowCouldNotMove);
  }
  if (creating) {
    // Chromium requires this order. Keep the creation pin until the new
    // owner is durable and all of the space moves have completed.
    entry->SetIsOmitted(false);
    entry->SetIsEphemeral(false);
  }
  MoveNextSpaceForDeletion();
}

void SpaceRegistry::MoveNextSpaceForDeletion() {
  if (!g_browser_process || g_browser_process->IsShuttingDown()) {
    return ReleaseProfileDeletion();
  }
  auto& pending = *pending_profile_deletion_;
  if (HasWindowsForDeletion(pending.profile_dir)) {
    // A new window opened while a rebind yielded. Never close a shell
    // outside the checked batch.
    return RefuseProfileDeletion(ProfileDeletionRefusal::kWindowCouldNotMove);
  }
  const auto snapshot =
      TangentWorkspaceService::GetInstance()->CatalogSnapshot();
  const auto bound =
      std::ranges::find_if(snapshot.spaces, [&](const auto& space) {
        return space.profile_key.value() ==
               pending.profile_dir.BaseName().value();
      });
  if (bound == snapshot.spaces.end()) {
    PendingProfileDeletion finished = std::move(pending);
    ReleaseProfileDeletion();
    g_browser_process->profile_manager()
        ->GetDeleteProfileHelper()
        .MaybeScheduleProfileForDeletion(
            finished.profile_dir, std::move(finished.callback),
            finished.deletion_source, std::move(finished.authorize));
    return;
  }
  TangentWorkspaceService::GetInstance()->RebindSpaceProfile(
      bound->id.value(), pending.target_key,
      base::BindOnce(&SpaceRegistry::OnSpaceMovedForDeletion,
                     weak_factory_.GetWeakPtr()));
}

void SpaceRegistry::OnSpaceMovedForDeletion(
    workspace::RebindSpaceProfileResult result) {
  // A degraded rebind is committed, but it cannot authorize deletion.
  // Stop here without retrying an already committed binding.
  if (result.status != workspace::Status::kOk ||
      !result.profile_binding_committed ||
      result.outcome != workspace::RebindOutcome::kCommitted ||
      std::ranges::any_of(result.affected_viewports, [](const auto& receipt) {
        return !receipt.native_verified;
      })) {
    return RefuseProfileDeletion(ProfileDeletionRefusal::kSpaceCouldNotMove);
  }
  MoveNextSpaceForDeletion();
}

void SpaceRegistry::OnProfileManagerDestroying() {
  // Shutdown: drop every pin while the ProfileManager can still process the
  // releases (the actual RemoveKeepAlive is a posted task that no-ops safely
  // during shutdown), and end the observation — the manager's observer list
  // CHECKs emptiness on destruction. Removal during this notification is
  // supported by base::ObserverList.
  weak_factory_.InvalidateWeakPtrs();
  ReleaseProfileDeletion();
  profile_keep_alives_.clear();
  profile_manager_observation_.Reset();
}

void SpaceRegistry::ProjectSnapshot(
    const workspace::DurableCatalogSnapshot& snapshot) {
  ++project_snapshot_call_count_for_testing_;
  projected_profile_keys_.clear();
  for (const workspace::SpaceSeed& space : snapshot.contents.spaces) {
    projected_profile_keys_.insert(space.profile_key.value());
  }
  startup_active_space_id_ = snapshot.contents.startup_active_space_id
                                 ? snapshot.contents.startup_active_space_id
                                       ->value()
                                 : std::string();
  UpdateProfileKeepAlives();
  if (snapshot.source_revision == synchronously_persisted_revision_) {
    pending_snapshot_.reset();
    persistence_attempts_ = 1;
    persistence_receipt_ = {PersistenceStatus::kClean,
                            snapshot.source_revision, 1, std::string()};
    return;
  }
  pending_snapshot_ =
      std::make_unique<workspace::DurableCatalogSnapshot>(snapshot);
  persistence_attempts_ = 0;
  persistence_receipt_ = {PersistenceStatus::kDirty,
                          snapshot.source_revision, 0, std::string()};
  if (persistence_retry_timer_.IsRunning()) {
    persistence_retry_timer_.Stop();
    persistence_write_pending_ = false;
  }
  if (persistence_write_pending_) {
    return;
  }
  ScheduleFlush(base::TimeDelta());
}

void SpaceRegistry::SetRecorder(Recorder* recorder) {
  CHECK(!recorder || !recorder_);
  recorder_ = recorder;
}

base::ScopedClosureRunner SpaceRegistry::BeginSpaceMove() {
  ++moves_in_flight_;
  return base::ScopedClosureRunner(base::BindOnce(
      &SpaceRegistry::EndSpaceMove, weak_factory_.GetWeakPtr()));
}

void SpaceRegistry::EndSpaceMove() {
  --moves_in_flight_;
  if (recorder_ && !recorder_->IsMoving())
    recorder_->MovesFinished();
}

bool SpaceRegistry::PersistRecording(
    const workspace::DurableCatalogSnapshot& snapshot,
    base::DictValue recording) {
  auto previous = std::exchange(recording_, std::move(recording));
  std::string error;
  if (Save(snapshot, &error))
    return true;
  recording_ = std::move(previous);
  LOG(ERROR) << "Space recording failed: " << error;
  return false;
}

bool SpaceRegistry::RecordFolderCopy(const workspace::WorkspaceState& state,
                                     const std::string& id,
                                     const std::string& target,
                                     const std::string& folder) {
  if (!moving() || durable_authority_unestablished())
    return false;
  // The binding write cancels this removal. Undo leaves it until a freshly
  // opened file proves it was saved. As on any crash, the owner's last
  // unflushed edits can be lost. A hidden candidate is not a restore point.
  auto next = recording_.Clone();
  next.EnsureDict("folder_moves")->EnsureDict(id)->EnsureDict("sources")->Set(
      target, folder);
  std::optional<workspace::SpaceId> startup;
  if (!startup_active_space_id_.empty())
    startup.emplace(startup_active_space_id_);
  return PersistRecording(
      workspace::ProjectDurableCatalogSnapshot(state.Snapshot(), startup),
      std::move(next));
}

void SpaceRegistry::BookmarksOpened(const std::string& profile,
                                    const std::string& deleted_profile) {
  if (!recording_.contains("folder_moves"))
    return;
  auto* service = TangentWorkspaceService::GetInstance();
  if (!service->catalog_initialized())
    return;
  auto* manager = g_browser_process ? g_browser_process->profile_manager() : nullptr;
  RecoverFolderMoves(
      service->state(), profile,
      [](const std::string& key) {
        return TangentSavedTabBridge::IfLoaded(production::LoadedProfileForKey(key));
      },
      [&](const std::string& key) {
        return key == deleted_profile ||
               (manager && !manager->GetProfileAttributesStorage()
                                .GetProfileAttributesWithPath(
                                    manager->user_data_dir().AppendASCII(key)));
      });
}

void SpaceRegistry::RecoverFolderMoves(
    const workspace::WorkspaceState& state, const std::string& opened,
    base::FunctionRef<TangentSavedTabBridge*(const std::string&)> loaded,
    base::FunctionRef<bool(const std::string&)> gone) {
  const auto* moves = recording_.FindDict("folder_moves");
  if (!moves || moving() || durable_authority_unestablished())
    return;
  // Removing a node notifies observers synchronously. Do not keep pointers
  // into the live recording across those callbacks.
  const auto pending = moves->Clone();
  std::vector<std::pair<std::string, std::string>> retired;
  for (auto [id, value] : pending) {
    const auto uuid = base::Uuid::ParseLowercase(id);
    const auto* sources = value.is_dict() ? value.GetDict().FindDict("sources") : nullptr;
    if (!uuid.is_valid() || !sources)
      continue;
    const auto* owner = state.FindSpace(workspace::SpaceId(id));
    const std::string target_key = owner ? owner->profile_key.value() : "";
    for (auto [key, folder] : *sources) {
      if (!folder.is_string() || !workspace::DurableProfileKey::CreateExact(key))
        continue;
      if (gone(key)) {
        retired.emplace_back(id, key);
        continue;
      }
      auto* source = loaded(key);
      if (!source || !source->CanRemoveSpaceFolder(uuid) || key == target_key)
        continue;
      const auto actual = source->SpaceFolderUuid(uuid);
      if (!actual && key == opened) {
        retired.emplace_back(id, key);
        continue;
      }
      if (!actual || actual->AsLowercaseString() != folder.GetString())
        continue;
      if (!target_key.empty()) {
        // A restored or damaged destination file may predate the move.
        auto* target = gone(target_key) ? nullptr : loaded(target_key);
        if (!target || !target->ready() || !target->SpaceFolderUuid(uuid))
          continue;
      } else if (!value.GetDict().FindBool("deleted").value_or(false)) {
        continue;
      }
      if (!source->RemoveSpaceFolder(uuid))
        LOG(ERROR) << "Could not finish moved folder removal " << id;
    }
  }
  if (retired.empty())
    return;
  auto next = recording_.Clone();
  auto* current = next.FindDict("folder_moves");
  if (!current)
    return;
  for (const auto& [id, key] : retired) {
    auto* row = current->FindDict(id);
    auto* sources = row ? row->FindDict("sources") : nullptr;
    if (!sources || !sources->contains(key) ||
        *sources->Find(key) != *pending.FindDict(id)->FindDict("sources")->Find(key))
      continue;
    sources->Remove(key);
    if (sources->empty())
      current->Remove(id);
  }
  if (current->empty())
    next.Remove("folder_moves");
  std::optional<workspace::SpaceId> startup;
  if (!startup_active_space_id_.empty())
    startup.emplace(startup_active_space_id_);
  PersistRecording(workspace::ProjectDurableCatalogSnapshot(state.Snapshot(), startup),
                   std::move(next));
}

bool SpaceRegistry::PersistSnapshotNow(
    const workspace::DurableCatalogSnapshot& snapshot,
    std::string* error,
    const workspace::CatalogEdit* edit) {
  if (edit && edit->request && !recorder_) {
    *error = "the requested space change was cancelled";
    return false;
  }
  // The optional recording dictionary also survives older readers and
  // sign-out. The removal belongs to the catalog, even without sync.
  const bool recording = recorder_ || (edit && (!edit->retired_folder.empty() ||
                                                 recording_.contains("folder_moves")));
  base::DictValue previous;
  if (recording) {
    auto candidate = recording_.Clone();
    if (recorder_ && (!edit || !recorder_->Prepare(snapshot, *edit, candidate))) {
      *error = "space recording rejected";
      return false;
    }
    if (edit && (!edit->retired_folder.empty() || candidate.contains("folder_moves"))) {
      auto* moves = candidate.EnsureDict("folder_moves");
      const auto& id = edit->id.value();
      if (!edit->retired_folder.empty())
        moves->EnsureDict(id)->EnsureDict("sources")->Set(
            edit->retired_profile, edit->retired_folder);
      if (auto* move = moves->FindDict(id)) {
        if (edit->kind == workspace::CatalogEdit::kRemove) {
          move->Set("deleted", true);
        } else {
          for (const auto& row : snapshot.contents.spaces) {
            if (row.id != edit->id)
              continue;
            move->Remove("deleted");
            auto* sources = move->EnsureDict("sources");
            sources->Remove(row.profile_key.value());  // moved back
            if (sources->empty())
              moves->Remove(id);
            break;
          }
        }
      }
      if (moves->empty())
        candidate.Remove("folder_moves");
    }
    previous = std::exchange(recording_, std::move(candidate));
  }
  const std::string previous_active_space_id = startup_active_space_id_;
  std::set<std::string> candidate_profile_keys;
  for (const workspace::SpaceSeed& space : snapshot.contents.spaces) {
    candidate_profile_keys.insert(space.profile_key.value());
  }
  std::string candidate_active_space_id =
      snapshot.contents.startup_active_space_id
          ? snapshot.contents.startup_active_space_id->value()
          : std::string();

  // Save serializes startup_active_space_id_; expose the candidate only for
  // the duration of this checked write and restore the previous durable
  // metadata if the write is rejected.
  startup_active_space_id_ = std::move(candidate_active_space_id);
  if (!Save(snapshot, error)) {
    startup_active_space_id_ = previous_active_space_id;
    if (recording)
      recording_ = std::move(previous);
    if (recorder_)
      recorder_->Rejected();
    persistence_receipt_ = {PersistenceStatus::kFailed,
                            snapshot.source_revision, 1, *error};
    return false;
  }

  if (persistence_retry_timer_.IsRunning()) {
    persistence_retry_timer_.Stop();
  }
  persistence_write_pending_ = false;
  pending_snapshot_.reset();
  projected_profile_keys_ = std::move(candidate_profile_keys);
  synchronously_persisted_revision_ = snapshot.source_revision;
  persistence_attempts_ = 1;
  persistence_receipt_ = {PersistenceStatus::kClean,
                          snapshot.source_revision, 1, std::string()};
  UpdateProfileKeepAlives();
  if (recorder_ && !recorder_->IsMoving())
    recorder_->MovesFinished();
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
                            pending_snapshot_->source_revision,
                            persistence_attempts_, std::string()};
    pending_snapshot_.reset();
    return;
  }

  persistence_receipt_ = {persistence_attempts_ < kMaxPersistenceAttempts
                              ? PersistenceStatus::kRetrying
                              : PersistenceStatus::kFailed,
                          pending_snapshot_->source_revision,
                          persistence_attempts_, error};
  if (persistence_attempts_ < kMaxPersistenceAttempts) {
    ScheduleFlush(kPersistenceRetryDelays[persistence_attempts_ - 1]);
    return;
  }
  // Retain pending_snapshot_: a later projection retries the newest complete
  // catalog instead of forgetting a permanently failed creation.
  LOG(ERROR) << "Tangent spaces persistence failed after "
             << persistence_attempts_ << " attempts: " << error;
}

// static
base::FilePath SpaceRegistry::BackupPathFor(const base::FilePath& path) {
  return path.AddExtensionASCII("bak");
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

bool SpaceRegistry::WriteDurably(const base::FilePath& path,
                                 std::string_view contents) {
  return write_callback_for_testing_
             ? write_callback_for_testing_.Run(path, contents)
             : base::ImportantFileWriter::WriteFileAtomically(path, contents);
}

void SpaceRegistry::AdoptLoadedCatalog(LoadedCatalog catalog,
                                       std::string contents) {
  load_outcome_ = LoadOutcome::kLoaded;
  recording_ = std::move(catalog.recording);
  loaded_spaces_ = std::move(catalog.spaces);
  startup_active_space_id_ = std::move(catalog.startup_active_space_id);
  last_good_contents_ = std::move(contents);
}

void SpaceRegistry::Load() {
  // Read on the UI thread, before anything asks for a space.
  base::FilePath path = StoragePath();
  if (path.empty()) {
    LOG(ERROR) << "tangent-diag: TangentSpaces.json storage location could "
                  "not be established; blocking catalog initialization and "
                  "replacement until restart";
    return;
  }
  std::string contents;
  if (!base::ReadFileToStringWithMaxSize(path, &contents, kMaxCatalogBytes)) {
    if (base::PathExists(path)) {
      // A failed read says nothing about the bytes, so the backup must not
      // take over from a file that may be perfectly good.
      LOG(ERROR) << "tangent-diag: TangentSpaces.json exceeds "
                 << kMaxCatalogBytes
                 << " bytes or could not be read; preserving the existing "
                    "storage object and blocking replacement until restart";
    } else {
      load_outcome_ = LoadOutcome::kAbsent;
    }
    return;  // First run only when the storage object is genuinely absent.
  }
  bool structurally_valid = false;
  int incompatible_schema = 0;
  LoadedCatalog catalog =
      ParseCatalog(contents, &structurally_valid, &incompatible_schema);
  if (structurally_valid) {
    AdoptLoadedCatalog(std::move(catalog), std::move(contents));
    return;
  }
  if (incompatible_schema) {
    older_schema_ = incompatible_schema < kCatalogSchemaVersion;
    LOG(ERROR) << "tangent-diag: TangentSpaces.json was made by "
               << (older_schema_ ? "an older" : "a newer")
               << " Tangent (schema " << incompatible_schema
               << "); preserving it and blocking replacement until restart";
    return;
  }

  // The file was read in full and is not a catalog: truncated or corrupt.
  const base::FilePath backup_path = BackupPathFor(path);
  std::string backup;
  bool backup_valid = false;
  LoadedCatalog recovered;
  if (base::ReadFileToStringWithMaxSize(backup_path, &backup,
                                        kMaxCatalogBytes)) {
    recovered = ParseCatalog(backup, &backup_valid);
  }
  if (!backup_valid) {
    LOG(ERROR) << "tangent-diag: TangentSpaces.json structurally invalid and "
                  "no valid backup exists; using an empty in-memory startup "
                  "projection and blocking replacement of the durable object "
                  "until restart";
    return;
  }
  // The next save replaces the rejected file, so its bytes move aside first.
  // If they cannot, nothing may replace them.
  if (!WriteDurably(path.AddExtensionASCII("corrupt"), contents)) {
    LOG(ERROR) << "tangent-diag: TangentSpaces.json is invalid and could not "
                  "be preserved; refusing to recover from its backup";
    return;
  }
  LOG(ERROR) << "tangent-diag: TangentSpaces.json structurally invalid; "
                "recovered the catalog from its backup and kept the rejected "
                "file as TangentSpaces.json.corrupt";
  recovered_from_backup_ = true;
  AdoptLoadedCatalog(std::move(recovered), std::move(backup));
}

bool SpaceRegistry::Save(const workspace::DurableCatalogSnapshot& snapshot,
                         std::string* error) {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    *error = "storage path is unavailable";
    return false;
  }
  if (load_outcome_ == LoadOutcome::kAuthorityUnestablished) {
    *error =
        "the existing catalog authority could not be established at startup; "
        "replacement is blocked until restart";
    return false;
  }

  base::ListValue spaces;
  for (const workspace::SpaceSeed& space : snapshot.contents.spaces) {
    if (!workspace::DurableProfileKey::CreateExact(space.profile_key.value())) {
      *error = "catalog contains a non-durable profile key";
      return false;
    }
    base::DictValue entry;
    entry.Set("id", space.id.value());
    if (const auto* orders = recording_.FindDict("orders")) {
      const auto* order = orders->FindString(space.id.value());
      if (!order) {
        *error = "missing space order";
        return false;
      }
      entry.Set("order", *order);
    }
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
    entry.Set("theme", std::move(theme));
    spaces.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set(kSchemaVersionKey, kCatalogSchemaVersion);
  root.Set("spaces", std::move(spaces));
  if (!recording_.empty()) {
    auto sync = recording_.Clone();
    sync.Remove("orders");
    root.Set("sync", std::move(sync));
  }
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
  if (!structurally_valid || parsed.recording != recording_ ||
      !ParsedCatalogMatchesSnapshot(parsed, snapshot,
                                    startup_active_space_id_)) {
    *error = "serialized catalog does not round-trip through startup loader";
    return false;
  }
  // The backup is a copy of this catalog, not of the one it replaces. One
  // save behind, it would recover without the newest space, and session
  // restore would discard that space's tabs as a deleted space's. It lands
  // first, so an interrupted save never leaves it behind the primary.
  const base::FilePath backup_path = BackupPathFor(path);
  std::string existing_backup;
  if (!recovered_from_backup_ && !last_good_contents_.empty() &&
      *json == last_good_contents_ &&
      base::ReadFileToStringWithMaxSize(backup_path, &existing_backup,
                                        kMaxCatalogBytes) &&
      existing_backup == *json) {
    return true;
  }
  if (!WriteDurably(backup_path, *json)) {
    *error = "backup write failed for " + path.AsUTF8Unsafe();
    return false;
  }
  if (!WriteDurably(path, *json)) {
    *error = "atomic write failed for " + path.AsUTF8Unsafe();
    // The caller drops this catalog, so recovery must not bring it back.
    if (!last_good_contents_.empty() &&
        !WriteDurably(backup_path, last_good_contents_)) {
      *error += "; its backup still holds the rejected catalog";
    }
    return false;
  }
  last_good_contents_ = std::move(*json);
  return true;
}

}  // namespace tangent
