// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/boosts/boost_registry.h"

#include <optional>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "chrome/common/chrome_paths.h"

namespace tangent {

// static
BoostRegistry* BoostRegistry::GetInstance() {
  static base::NoDestructor<BoostRegistry> instance;
  return instance.get();
}

BoostRegistry::BoostRegistry() {
  Load();
}

const Boost* BoostRegistry::FindByOrigin(const std::string& origin) const {
  for (const Boost& boost : boosts_) {
    if (boost.origin == origin) {
      return &boost;
    }
  }
  return nullptr;
}

void BoostRegistry::SetBoost(const std::string& origin,
                             const std::string& css,
                             const std::string& js,
                             bool enabled) {
  for (Boost& boost : boosts_) {
    if (boost.origin == origin) {
      boost.css = css;
      boost.js = js;
      boost.enabled = enabled;
      Save();
      return;
    }
  }
  Boost boost;
  boost.origin = origin;
  boost.css = css;
  boost.js = js;
  boost.enabled = enabled;
  boosts_.push_back(std::move(boost));
  Save();
}

void BoostRegistry::SetEnabled(const std::string& origin, bool enabled) {
  for (Boost& boost : boosts_) {
    if (boost.origin == origin) {
      boost.enabled = enabled;
      Save();
      return;
    }
  }
}

void BoostRegistry::RemoveBoost(const std::string& origin) {
  for (auto it = boosts_.begin(); it != boosts_.end(); ++it) {
    if (it->origin == origin) {
      boosts_.erase(it);
      Save();
      return;
    }
  }
}

base::FilePath BoostRegistry::StoragePath() const {
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return base::FilePath();
  }
  return user_data_dir.Append("TangentBoosts.json");
}

void BoostRegistry::Load() {
  // TODO(tangent): move file IO off the UI thread once the model settles.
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
    LOG(WARNING) << "TangentBoosts.json unparseable; starting fresh";
    return;
  }
  const base::DictValue& root = parsed->GetDict();
  const base::ListValue* boosts = root.FindList("boosts");
  if (!boosts) {
    return;
  }
  for (const base::Value& entry : *boosts) {
    if (!entry.is_dict()) {
      continue;
    }
    const base::DictValue& dict = entry.GetDict();
    const std::string* origin = dict.FindString("origin");
    if (!origin) {
      continue;
    }
    const std::string* css = dict.FindString("css");
    const std::string* js = dict.FindString("js");
    Boost boost;
    boost.origin = *origin;
    boost.css = css ? *css : std::string();
    boost.js = js ? *js : std::string();
    boost.enabled = dict.FindBool("enabled").value_or(true);
    boosts_.push_back(std::move(boost));
  }
}

void BoostRegistry::Save() {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    return;
  }

  base::ListValue boosts;
  for (const Boost& boost : boosts_) {
    base::DictValue entry;
    entry.Set("origin", boost.origin);
    entry.Set("css", boost.css);
    entry.Set("js", boost.js);
    entry.Set("enabled", boost.enabled);
    boosts.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set("boosts", std::move(boosts));

  std::optional<std::string> json = base::WriteJsonWithOptions(
      root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (json &&
      !base::ImportantFileWriter::WriteFileAtomically(path, *json)) {
    LOG(ERROR) << "Failed to persist Tangent boosts to " << path;
  }
}

}  // namespace tangent
