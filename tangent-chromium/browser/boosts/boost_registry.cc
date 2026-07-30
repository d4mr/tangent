// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/boosts/boost_registry.h"

#include <algorithm>
#include <optional>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "chrome/common/chrome_paths.h"
#include "url/origin.h"

namespace tangent {

namespace {

constexpr size_t kMaxBoostFileBytes = 4 * 1024 * 1024;
constexpr size_t kMaxBoostRows = 2048;
constexpr size_t kMaxBoostProfileKeyBytes = 255;
constexpr size_t kMaxBoostOriginBytes = 2048;
constexpr size_t kMaxBoostCssBytes = 1024 * 1024;
constexpr size_t kMaxBoostJsBytes = 1024 * 1024;

}  // namespace

bool BoostOriginMatchesUrl(std::string_view boost_origin,
                           const GURL& page_url) {
  const std::string page_origin = url::Origin::Create(page_url).Serialize();
  return page_origin != "null" && page_origin == boost_origin;
}

// static
BoostRegistry* BoostRegistry::GetInstance() {
  static base::NoDestructor<BoostRegistry> instance;
  return instance.get();
}

// static
std::unique_ptr<BoostRegistry> BoostRegistry::CreateForTesting(
    base::FilePath storage_path,
    WriteCallback write_callback) {
  return std::unique_ptr<BoostRegistry>(
      new BoostRegistry(std::move(storage_path), std::move(write_callback)));
}

BoostRegistry::BoostRegistry() {
  Load();
}

BoostRegistry::BoostRegistry(base::FilePath storage_path,
                             WriteCallback write_callback)
    : storage_path_for_testing_(std::move(storage_path)),
      write_callback_for_testing_(std::move(write_callback)) {
  Load();
}

BoostRegistry::~BoostRegistry() = default;

const Boost* BoostRegistry::FindByOrigin(const std::string& profile_key,
                                         const std::string& origin) const {
  for (const Boost& boost : boosts_) {
    if (boost.profile_key == profile_key && boost.origin == origin) {
      return &boost;
    }
  }
  return nullptr;
}

std::vector<Boost> BoostRegistry::BoostsForProfile(
    const std::string& profile_key) const {
  std::vector<Boost> result;
  for (const Boost& boost : boosts_) {
    if (boost.profile_key == profile_key) {
      result.push_back(boost);
    }
  }
  return result;
}

BoostMutationReceipt BoostRegistry::SetBoost(const std::string& profile_key,
                                             const std::string& origin,
                                             const std::string& css,
                                             const std::string& js,
                                             bool enabled) {
  if (profile_key.empty() || profile_key.size() > kMaxBoostProfileKeyBytes ||
      origin.empty() || origin.size() > kMaxBoostOriginBytes) {
    return {BoostMutationStatus::kFailed,
            "Boost profile scope or origin is invalid."};
  }
  if (durable_authority_unestablished_) {
    return {BoostMutationStatus::kFailed,
            "Existing Boost storage is invalid; mutation refused."};
  }
  std::vector<Boost> previous = boosts_;
  for (Boost& boost : boosts_) {
    if (boost.profile_key == profile_key && boost.origin == origin) {
      boost.css = css;
      boost.js = js;
      boost.enabled = enabled;
      std::string error;
      if (!Save(&error)) {
        boosts_ = std::move(previous);
        return {BoostMutationStatus::kFailed, std::move(error)};
      }
      return {BoostMutationStatus::kCommitted, std::string()};
    }
  }
  Boost boost;
  boost.profile_key = profile_key;
  boost.origin = origin;
  boost.css = css;
  boost.js = js;
  boost.enabled = enabled;
  boosts_.push_back(std::move(boost));
  std::string error;
  if (!Save(&error)) {
    boosts_ = std::move(previous);
    return {BoostMutationStatus::kFailed, std::move(error)};
  }
  return {BoostMutationStatus::kCommitted, std::string()};
}

BoostMutationReceipt BoostRegistry::SetEnabled(const std::string& profile_key,
                                               const std::string& origin,
                                               bool enabled) {
  if (durable_authority_unestablished_) {
    return {BoostMutationStatus::kFailed,
            "Existing Boost storage is invalid; mutation refused."};
  }
  std::vector<Boost> previous = boosts_;
  for (Boost& boost : boosts_) {
    if (boost.profile_key == profile_key && boost.origin == origin) {
      boost.enabled = enabled;
      std::string error;
      if (!Save(&error)) {
        boosts_ = std::move(previous);
        return {BoostMutationStatus::kFailed, std::move(error)};
      }
      return {BoostMutationStatus::kCommitted, std::string()};
    }
  }
  return {BoostMutationStatus::kUnchanged, std::string()};
}

BoostMutationReceipt BoostRegistry::RemoveBoost(const std::string& profile_key,
                                                const std::string& origin) {
  if (durable_authority_unestablished_) {
    return {BoostMutationStatus::kFailed,
            "Existing Boost storage is invalid; mutation refused."};
  }
  std::vector<Boost> previous = boosts_;
  const size_t removed = std::erase_if(boosts_, [&](const Boost& boost) {
    return boost.profile_key == profile_key && boost.origin == origin;
  });
  if (removed == 0) {
    return {BoostMutationStatus::kUnchanged, std::string()};
  }
  std::string error;
  if (!Save(&error)) {
    boosts_ = std::move(previous);
    return {BoostMutationStatus::kFailed, std::move(error)};
  }
  return {BoostMutationStatus::kCommitted, std::string()};
}

base::FilePath BoostRegistry::StoragePath() const {
  if (!storage_path_for_testing_.empty()) {
    return storage_path_for_testing_;
  }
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
  if (!base::ReadFileToStringWithMaxSize(path, &contents, kMaxBoostFileBytes)) {
    if (base::PathExists(path)) {
      durable_authority_unestablished_ = true;
      LOG(ERROR) << "TangentBoosts.json exceeds " << kMaxBoostFileBytes
                 << " bytes or could not be read; preserving the existing "
                    "storage object and blocking replacement until restart";
    }
    return;  // First run only when the storage object is genuinely absent.
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(contents, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    durable_authority_unestablished_ = true;
    LOG(ERROR) << "TangentBoosts.json unparseable; blocking replacement of "
                  "the durable object until restart";
    return;
  }
  const base::DictValue& root = parsed->GetDict();
  const base::ListValue* boosts = root.FindList("boosts");
  if (!boosts || boosts->size() > kMaxBoostRows) {
    durable_authority_unestablished_ = true;
    LOG(ERROR) << "TangentBoosts.json has an invalid or oversized rows list; "
                  "blocking replacement until restart";
    return;
  }
  std::vector<Boost> loaded;
  for (const base::Value& entry : *boosts) {
    if (!entry.is_dict()) {
      durable_authority_unestablished_ = true;
      continue;
    }
    const base::DictValue& dict = entry.GetDict();
    const std::string* profile_key = dict.FindString("profile");
    const std::string* origin = dict.FindString("origin");
    const base::Value* css_value = dict.Find("css");
    const base::Value* js_value = dict.Find("js");
    const base::Value* enabled_value = dict.Find("enabled");
    const std::string* css = dict.FindString("css");
    const std::string* js = dict.FindString("js");
    if (!profile_key || profile_key->empty() ||
        profile_key->size() > kMaxBoostProfileKeyBytes || !origin ||
        origin->empty() ||
        origin->size() > kMaxBoostOriginBytes ||
        (css_value && !css_value->is_string()) ||
        (js_value && !js_value->is_string()) ||
        (enabled_value && !enabled_value->is_bool()) ||
        (css && css->size() > kMaxBoostCssBytes) ||
        (js && js->size() > kMaxBoostJsBytes)) {
      durable_authority_unestablished_ = true;
      continue;
    }
    if (std::ranges::any_of(loaded, [&](const Boost& candidate) {
          return candidate.profile_key == *profile_key &&
                 candidate.origin == *origin;
        })) {
      LOG(ERROR) << "TangentBoosts.json contains duplicate scoped origin "
                 << *profile_key << "/" << *origin;
      durable_authority_unestablished_ = true;
      continue;
    }
    Boost boost;
    boost.profile_key = *profile_key;
    boost.origin = *origin;
    boost.css = css ? *css : std::string();
    boost.js = js ? *js : std::string();
    boost.enabled = enabled_value ? enabled_value->GetBool() : true;
    loaded.push_back(std::move(boost));
  }
  if (durable_authority_unestablished_) {
    LOG(ERROR) << "TangentBoosts.json contains invalid input; exposing no "
                  "Boost records and blocking replacement until restart";
    return;
  }
  boosts_ = std::move(loaded);
}

bool BoostRegistry::Save(std::string* error) {
  base::FilePath path = StoragePath();
  if (path.empty()) {
    *error = "Boost storage is unavailable.";
    return false;
  }
  if (durable_authority_unestablished_) {
    *error =
        "The existing Boost registry authority could not be established at "
        "startup; replacement is blocked until restart.";
    return false;
  }
  if (boosts_.size() > kMaxBoostRows ||
      std::ranges::any_of(boosts_, [](const Boost& boost) {
        return boost.profile_key.empty() ||
               boost.profile_key.size() > kMaxBoostProfileKeyBytes ||
               boost.origin.empty() ||
               boost.origin.size() > kMaxBoostOriginBytes ||
               boost.css.size() > kMaxBoostCssBytes ||
               boost.js.size() > kMaxBoostJsBytes;
      })) {
    *error = "Boost changes exceed the durable storage limits.";
    return false;
  }

  base::ListValue boosts;
  for (const Boost& boost : boosts_) {
    base::DictValue entry;
    entry.Set("profile", boost.profile_key);
    entry.Set("origin", boost.origin);
    entry.Set("css", boost.css);
    entry.Set("js", boost.js);
    entry.Set("enabled", boost.enabled);
    boosts.Append(std::move(entry));
  }
  base::DictValue root;
  root.Set("boosts", std::move(boosts));

  std::optional<std::string> json =
      base::WriteJsonWithOptions(root, base::JSONWriter::OPTIONS_PRETTY_PRINT);
  if (!json) {
    *error = "Boost data could not be serialized.";
    return false;
  }
  // A successful mutation receipt promises the next process can load the
  // complete vector. Reject before the atomic replacement when aggregate JSON
  // crosses the loader's bound; otherwise one ordinary edit can make every
  // previously durable Boost disappear on restart.
  if (json->size() > kMaxBoostFileBytes) {
    *error = "Boost changes exceed the durable storage limits.";
    return false;
  }
  const bool wrote =
      write_callback_for_testing_
          ? write_callback_for_testing_.Run(path, *json)
          : base::ImportantFileWriter::WriteFileAtomically(path, *json);
  if (!wrote) {
    *error = "Boost changes could not be saved.";
    return false;
  }
  return true;
}

}  // namespace tangent
