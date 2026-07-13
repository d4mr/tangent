// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/spaces/space_registry.h"

#include <algorithm>
#include <cstdio>

#include "base/files/file_util.h"
#include "base/strings/string_number_conversions.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/common/chrome_paths.h"

namespace tangent {

namespace {

std::string UuidToString(const std::array<uint8_t, 16>& id) {
  char buffer[37];
  snprintf(buffer, sizeof(buffer),
           "%02x%02x%02x%02x-%02x%02x-%02x%02x-%02x%02x-"
           "%02x%02x%02x%02x%02x%02x",
           id[0], id[1], id[2], id[3], id[4], id[5], id[6], id[7], id[8],
           id[9], id[10], id[11], id[12], id[13], id[14], id[15]);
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
  return UuidFromString(uuid.AsLowercaseString()).value_or(
      std::array<uint8_t, 16>{});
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
      spaces_.erase(it);
      break;
    }
  }
  if (was_active) {
    active_space_id_ =
        spaces_.empty() ? std::array<uint8_t, 16>{} : spaces_.front().id;
  }
  Save();
  return spaces_.empty() ? std::string() : IdToString(active_space_id_);
}

void SpaceRegistry::MoveSpace(const std::string& id_string, size_t new_index) {
  auto id = UuidFromString(id_string);
  if (!id) {
    return;
  }
  auto it = std::find_if(spaces_.begin(), spaces_.end(),
                         [&](const Space& s) { return s.id == *id; });
  if (it == spaces_.end()) {
    return;
  }
  Space moved = *it;
  spaces_.erase(it);
  new_index = std::min(new_index, spaces_.size());
  spaces_.insert(spaces_.begin() + new_index, std::move(moved));
  Save();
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
  std::optional<base::Value> parsed = base::JSONReader::Read(contents, base::JSON_PARSE_RFC);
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

  std::optional<std::string> json = base::WriteJsonWithOptions(
      root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (json) {
    // Read on the UI thread, before anything asks for a space.
    base::WriteFile(path, *json);
  }
}

}  // namespace tangent
