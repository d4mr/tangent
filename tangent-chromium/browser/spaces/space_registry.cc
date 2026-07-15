// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/spaces/space_registry.h"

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
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "tangent/browser/session/tangent_workspace_model.h"
#include "tangent/browser/spaces/space_tab_registry.h"

namespace tangent {

namespace {

SpaceRegistry::ChangedExternallyCallback g_changed_externally_callback =
    nullptr;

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

std::array<uint8_t, 16> GenerateSpaceId() {
  base::Uuid uuid = base::Uuid::GenerateRandomV4();
  return UuidFromString(uuid.AsLowercaseString())
      .value_or(std::array<uint8_t, 16>{});
}

}  // namespace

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

SpaceRegistry::SpaceRegistry() {
  Load();
  UpdateProfileKeepAlives();
}

SpaceRegistry::~SpaceRegistry() = default;

void SpaceRegistry::UpdateProfileKeepAlives() {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager) {
    return;  // Early startup / unit tests; retried on the next mutation.
  }
  if (!observed_profile_manager_) {
    // Lazy registration (GetInstance can run before a ProfileManager exists).
    // NoDestructor means no destructor-side Remove; the observation ends in
    // OnProfileManagerDestroying instead.
    manager->AddObserver(this);
    observed_profile_manager_ = manager;
  }
  std::set<std::string> referenced;
  for (const Space& space : spaces_) {
    referenced.insert(space.profile_key);
  }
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

  // Profile-deletion rebind (docs/cross-profile-spaces.md rule 4): spaces
  // still bound to the deleted key re-bind to the default profile and their
  // tab partitions reset (the session ids belonged to the dead profile's
  // tabs). Without this, stale profile_key values linger forever: switches
  // to those spaces try to load a profile directory that no longer exists.
  std::string target_key = chrome::kInitialProfile;  // "Default"
  if (deleted_key == target_key) {
    // Deleting the default profile itself (possible once another profile
    // exists): re-bind to the first profile some OTHER space references, so
    // the spaces stay on a real directory. If none exists the keys are left
    // as-is — Chromium recreates "Default" on next use.
    for (const Space& space : spaces_) {
      if (space.profile_key != deleted_key) {
        target_key = space.profile_key;
        break;
      }
    }
    if (target_key == deleted_key) {
      VLOG(1) << "Tangent spaces: default profile deleted with no other "
                 "referenced profile; leaving space bindings for recreation";
      return;
    }
  }
  bool rebound_any = false;
  for (Space& space : spaces_) {
    if (space.profile_key != deleted_key) {
      continue;
    }
    space.profile_key = target_key;
    // The saved group lived in the deleted profile's TabGroupSyncService;
    // drop the dangling guid so the next save creates a fresh group in the
    // new profile.
    space.saved_group_guid.clear();
    SpaceTabRegistry::ForSpace(IdToString(space.id))->ResetPartition();
    rebound_any = true;
    VLOG(1) << "Tangent spaces: profile '" << deleted_key << "' deleted; space "
            << IdToString(space.id) << " re-bound to '" << target_key
            << "' (partition reset)";
  }
  if (!rebound_any) {
    return;
  }
  Save();
  UpdateProfileKeepAlives();
  // Fan the change out to the UI — DEFERRED: this notification fires inside
  // the profile-deletion flow, and the sync fan-out walks windows/profiles
  // that are mid-teardown right now (rule 13: deferred tasks re-resolve the
  // world when they run).
  if (g_changed_externally_callback) {
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(g_changed_externally_callback));
  }
}

// static
void SpaceRegistry::SetChangedExternallyCallback(
    ChangedExternallyCallback callback) {
  g_changed_externally_callback = callback;
}

void SpaceRegistry::OnProfileManagerDestroying() {
  // Shutdown: drop every pin while the ProfileManager can still process the
  // releases (the actual RemoveKeepAlive is a posted task that no-ops safely
  // during shutdown), and end the observation — the manager's observer list
  // CHECKs emptiness on destruction. Removal during this notification is
  // supported by base::ObserverList.
  profile_keep_alives_.clear();
  if (observed_profile_manager_) {
    observed_profile_manager_->RemoveObserver(this);
    observed_profile_manager_ = nullptr;
  }
}

std::optional<Space> SpaceRegistry::FindSpace(
    const std::string& id_string) const {
  auto id = UuidFromString(id_string);
  if (!id) {
    return std::nullopt;
  }
  for (const Space& space : spaces_) {
    if (space.id == *id) {
      return space;
    }
  }
  return std::nullopt;
}

void SpaceRegistry::SetActiveSpace(const std::string& id_string) {
  if (auto id = UuidFromString(id_string)) {
    active_space_id_ = *id;
    Save();
  }
}

void SpaceRegistry::SetSpaceProfile(const std::string& id_string,
                                    const std::string& profile_key) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  for (Space& space : spaces_) {
    if (space.id == *id) {
      space.profile_key = profile_key;
      Save();
      UpdateProfileKeepAlives();
      return;
    }
  }
}

void SpaceRegistry::RenameSpace(const std::string& id_string,
                                const std::string& name) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  for (Space& space : spaces_) {
    if (space.id == *id) {
      space.name = name;
      Save();
      return;
    }
  }
}

void SpaceRegistry::SetSpaceIcon(const std::string& id_string,
                                 const std::string& icon) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  for (Space& space : spaces_) {
    if (space.id == *id) {
      space.icon = icon;
      Save();
      return;
    }
  }
}

void SpaceRegistry::SetSpaceSavedGroup(const std::string& id_string,
                                       const std::string& saved_group_guid) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  for (Space& space : spaces_) {
    if (space.id == *id) {
      space.saved_group_guid = saved_group_guid;
      Save();
      return;
    }
  }
}

void SpaceRegistry::SetSpaceTheme(const std::string& id_string,
                                  const std::vector<std::string>& colors,
                                  double grain,
                                  int appearance) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  for (Space& space : spaces_) {
    if (space.id == *id) {
      space.theme_colors = colors;
      space.theme_grain = grain;
      space.theme_appearance = appearance;
      Save();
      return;
    }
  }
}

std::string SpaceRegistry::RemoveSpace(const std::string& id_string) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return std::string();
  }
  bool was_active = (active_space_id_ == *id);
  for (auto it = spaces_.begin(); it != spaces_.end(); ++it) {
    if (it->id == *id) {
      TangentWorkspaceModel::GetInstance()->RemoveClosedEntriesForSpace(
          id_string);
      spaces_.erase(it);
      break;
    }
  }
  if (was_active) {
    active_space_id_ =
        spaces_.empty() ? std::array<uint8_t, 16>{} : spaces_.front().id;
  }
  Save();
  UpdateProfileKeepAlives();
  return spaces_.empty() ? std::string() : IdToString(active_space_id_);
}

void SpaceRegistry::EnsureDefaultSpace(Profile* profile) {
  if (!spaces_.empty() || !profile) {
    return;
  }
  Space space;
  space.id = GenerateSpaceId();
  space.name = "Personal";
  space.icon = "\xF0\x9F\x8F\xA0";  // 🏠
  space.profile_key = profile->GetBaseName().AsUTF8Unsafe();
  spaces_.push_back(space);
  active_space_id_ = spaces_.front().id;
  Save();
  UpdateProfileKeepAlives();
}

const Space& SpaceRegistry::AddSpace(const std::string& name,
                                     const std::string& icon,
                                     const std::string& profile_key,
                                     bool set_active) {
  Space space;
  space.id = GenerateSpaceId();
  space.name = name;
  space.icon = icon;
  space.profile_key = profile_key;
  spaces_.push_back(std::move(space));
  if (set_active) {
    active_space_id_ = spaces_.back().id;
  }
  Save();
  UpdateProfileKeepAlives();
  return spaces_.back();
}

base::FilePath SpaceRegistry::StoragePath() const {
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
  if (!base::ReadFileToString(path, &contents)) {
    return;  // First run.
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(contents, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    LOG(WARNING) << "TangentSpaces.json unparseable; starting fresh";
    return;
  }
  const base::DictValue& root = parsed->GetDict();

  if (const std::string* active = root.FindString("active_space")) {
    if (auto id = UuidFromString(*active)) {
      active_space_id_ = *id;
    }
  }
  const base::ListValue* spaces = root.FindList("spaces");
  if (!spaces) {
    return;
  }
  for (const base::Value& entry : *spaces) {
    if (!entry.is_dict()) {
      continue;
    }
    const base::DictValue& dict = entry.GetDict();
    const std::string* id_string = dict.FindString("id");
    const std::string* name = dict.FindString("name");
    const std::string* icon = dict.FindString("icon");
    const std::string* profile_key = dict.FindString("profile");
    const std::string* saved_group_guid = dict.FindString("saved_group_guid");
    if (!id_string || !name || !profile_key) {
      continue;
    }
    auto id = UuidFromString(*id_string);
    if (!id) {
      continue;
    }
    Space space;
    space.id = *id;
    space.name = *name;
    space.icon = icon ? *icon : std::string();
    space.profile_key = *profile_key;
    space.saved_group_guid =
        saved_group_guid ? *saved_group_guid : std::string();
    if (const base::DictValue* theme = dict.FindDict("theme")) {
      if (const base::ListValue* colors = theme->FindList("colors")) {
        for (const base::Value& color : *colors) {
          if (color.is_string()) {
            space.theme_colors.push_back(color.GetString());
          }
        }
      }
      space.theme_grain = theme->FindDouble("grain").value_or(0.0);
      space.theme_appearance = theme->FindInt("appearance").value_or(0);
    }
    spaces_.push_back(std::move(space));
  }
}

void SpaceRegistry::Save() {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    return;
  }

  base::ListValue spaces;
  for (const Space& space : spaces_) {
    base::DictValue entry;
    entry.Set("id", UuidToString(space.id));
    entry.Set("name", space.name);
    entry.Set("icon", space.icon);
    entry.Set("profile", space.profile_key);
    entry.Set("saved_group_guid", space.saved_group_guid);
    base::ListValue theme_colors;
    for (const std::string& color : space.theme_colors) {
      theme_colors.Append(color);
    }
    base::DictValue theme;
    theme.Set("colors", std::move(theme_colors));
    theme.Set("grain", space.theme_grain);
    theme.Set("appearance", space.theme_appearance);
    entry.Set("theme", std::move(theme));
    spaces.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set("spaces", std::move(spaces));
  root.Set("active_space", UuidToString(active_space_id_));

  std::optional<std::string> json =
      base::WriteJsonWithOptions(root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (json && !base::ImportantFileWriter::WriteFileAtomically(path, *json)) {
    LOG(ERROR) << "Failed to persist Tangent spaces to " << path;
  }
  // TangentSpaces.json remains a migration-era compatibility file. The
  // account-global protobuf snapshot is the crash-safe coherent record.
  TangentWorkspaceModel::GetInstance()->NotifyMutation(
      WorkspaceMutationUrgency::kCoalesced);
}

}  // namespace tangent
