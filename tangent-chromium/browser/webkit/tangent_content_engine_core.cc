// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_content_engine_core.h"

#include <algorithm>

#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry_simple.h"
#include "url/gurl.h"
#include "url/origin.h"
#include "url/url_constants.h"

namespace tangent::webkit {

namespace {

constexpr char kRowUuidKey[] = "uuid";
constexpr char kRowStateKey[] = "state";
constexpr char kRowActive[] = "active";
constexpr char kRowDeleting[] = "deleting";

base::DictValue RowValue(const DataStoreRow& row) {
  base::DictValue value;
  value.Set(kRowUuidKey, row.id.AsLowercaseString());
  value.Set(kRowStateKey,
            row.state == DataStoreState::kActive ? kRowActive : kRowDeleting);
  return value;
}

std::optional<DataStoreRow> ParseRow(const base::DictValue& value) {
  const std::string* uuid = value.FindString(kRowUuidKey);
  const std::string* state = value.FindString(kRowStateKey);
  if (!uuid || !state) {
    return std::nullopt;
  }
  DataStoreRow row;
  row.id = base::Uuid::ParseLowercase(*uuid);
  if (!row.id.is_valid()) {
    return std::nullopt;
  }
  if (*state == kRowActive) {
    row.state = DataStoreState::kActive;
  } else if (*state == kRowDeleting) {
    row.state = DataStoreState::kDeleting;
  } else {
    return std::nullopt;
  }
  return row;
}

}  // namespace

void RegisterWebKitProfilePrefs(user_prefs::PrefRegistrySyncable* registry) {
  registry->RegisterListPref(kWebKitOriginsPref);
}

void RegisterWebKitLocalStatePrefs(PrefRegistrySimple* registry) {
  registry->RegisterDictionaryPref(kWebKitDataStoresPref);
}

bool IsValidWebKitUrl(const GURL& url) {
  return url.is_valid() && url.SchemeIs(url::kHttpsScheme) &&
         url.spec().size() <= kMaxWebKitUrlBytes && !url.has_username() &&
         !url.has_password() && !url.host().empty();
}

std::optional<GURL> ParseWebKitSession(
    const std::map<std::string, std::string>& extra_data) {
  const auto engine = extra_data.find(kContentEngineExtraDataKey);
  const auto stored = extra_data.find(kWebKitUrlExtraDataKey);
  if (engine == extra_data.end() || stored == extra_data.end() ||
      engine->second != kWebKitEngineValue ||
      stored->second.size() > kMaxWebKitUrlBytes) {
    return std::nullopt;
  }
  GURL url(stored->second);
  if (!IsValidWebKitUrl(url)) {
    return std::nullopt;
  }
  return url;
}

void WriteWebKitSession(const GURL& url,
                        std::map<std::string, std::string>* extra_data) {
  if (!extra_data) {
    return;
  }
  if (!IsValidWebKitUrl(url)) {
    EraseWebKitSession(extra_data);
    return;
  }
  extra_data->insert_or_assign(kContentEngineExtraDataKey, kWebKitEngineValue);
  extra_data->insert_or_assign(kWebKitUrlExtraDataKey, url.spec());
}

void EraseWebKitSession(std::map<std::string, std::string>* extra_data) {
  if (!extra_data) {
    return;
  }
  extra_data->erase(kContentEngineExtraDataKey);
  extra_data->erase(kWebKitUrlExtraDataKey);
}

std::optional<std::string> RememberableOrigin(const GURL& url) {
  if (!IsValidWebKitUrl(url)) {
    return std::nullopt;
  }
  const url::Origin origin = url::Origin::Create(url);
  if (origin.opaque()) {
    return std::nullopt;
  }
  return origin.Serialize();
}

bool IsOriginRemembered(const base::ListValue& origins, const GURL& url) {
  const std::optional<std::string> origin = RememberableOrigin(url);
  if (!origin) {
    return false;
  }
  return std::ranges::any_of(origins, [&origin](const base::Value& entry) {
    return entry.is_string() && entry.GetString() == *origin;
  });
}

RememberResult SetOriginRemembered(base::ListValue& origins,
                                   const GURL& url,
                                   bool remember) {
  const std::optional<std::string> origin = RememberableOrigin(url);
  if (!origin) {
    return RememberResult::kRejected;
  }
  const bool present = IsOriginRemembered(origins, url);
  if (present == remember) {
    return RememberResult::kUnchanged;
  }
  if (!remember) {
    origins.EraseIf([&origin](const base::Value& entry) {
      return entry.is_string() && entry.GetString() == *origin;
    });
    return RememberResult::kChanged;
  }
  if (origins.size() >= kMaxWebKitOrigins) {
    return RememberResult::kRejected;
  }
  origins.Append(*origin);
  return RememberResult::kChanged;
}

std::optional<DataStoreRow> ReadDataStoreRow(const base::DictValue& table,
                                             std::string_view basename) {
  const base::DictValue* value = table.FindDict(basename);
  return value ? ParseRow(*value) : std::nullopt;
}

std::optional<DataStoreRow> GetOrCreateDataStoreRow(base::DictValue& table,
                                                    std::string_view basename,
                                                    const base::Uuid& fresh) {
  if (basename.empty() || !fresh.is_valid()) {
    return std::nullopt;
  }
  if (const std::optional<DataStoreRow> row =
          ReadDataStoreRow(table, basename)) {
    if (row->state == DataStoreState::kDeleting) {
      return std::nullopt;
    }
    return row;
  }
  const DataStoreRow row{fresh, DataStoreState::kActive};
  table.Set(basename, RowValue(row));
  return row;
}

bool MarkDataStoreDeleting(base::DictValue& table, std::string_view basename) {
  std::optional<DataStoreRow> row = ReadDataStoreRow(table, basename);
  if (!row) {
    return false;
  }
  row->state = DataStoreState::kDeleting;
  table.Set(basename, RowValue(*row));
  return true;
}

std::vector<std::pair<std::string, base::Uuid>> DataStoresPendingDeletion(
    const base::DictValue& table) {
  std::vector<std::pair<std::string, base::Uuid>> pending;
  for (const auto [basename, value] : table) {
    if (!value.is_dict()) {
      continue;
    }
    const std::optional<DataStoreRow> row = ParseRow(value.GetDict());
    if (row && row->state == DataStoreState::kDeleting) {
      pending.emplace_back(basename, row->id);
    }
  }
  return pending;
}

bool ForgetDeletedDataStore(base::DictValue& table,
                            std::string_view basename,
                            const base::Uuid& id) {
  const std::optional<DataStoreRow> row = ReadDataStoreRow(table, basename);
  if (!row || row->state != DataStoreState::kDeleting || row->id != id) {
    return false;
  }
  return table.Remove(basename);
}

}  // namespace tangent::webkit
