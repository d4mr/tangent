// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/import_record.h"

#include <utility>

#include "base/json/values_util.h"
#include "base/strings/strcat.h"
#include "base/values.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"

namespace tangent {
namespace {
constexpr char kImportRecordsPref[] = "tangent.onboarding.import_records";

std::string Key(std::string_view browser, std::string_view folder) {
  return base::StrCat({browser, "/", folder});
}
}  // namespace

ImportRecord::ImportRecord() = default;
ImportRecord::ImportRecord(const ImportRecord&) = default;
ImportRecord& ImportRecord::operator=(const ImportRecord&) = default;
ImportRecord::~ImportRecord() = default;

void RegisterImportRecordPrefs(PrefRegistrySimple* registry) {
  registry->RegisterDictionaryPref(kImportRecordsPref);
}

std::optional<ImportRecord> FindImportRecord(const PrefService& local_state,
                                             std::string_view browser,
                                             std::string_view folder) {
  const auto* found =
      local_state.GetDict(kImportRecordsPref).FindDict(Key(browser, folder));
  const auto* profile = found ? found->FindString("profile") : nullptr;
  if (!profile || profile->empty())
    return std::nullopt;
  ImportRecord record;
  record.profile = *profile;
  if (const auto* spaces = found->FindDict("spaces")) {
    for (const auto [name, id] : *spaces) {
      if (id.is_string())
        record.spaces.emplace(name, id.GetString());
    }
  }
  if (const auto* history = found->Find("history"))
    record.history = base::ValueToTime(*history).value_or(base::Time());
  return record;
}

void SaveImportRecord(PrefService& local_state,
                      std::string_view browser,
                      std::string_view folder,
                      const ImportRecord& record) {
  base::DictValue spaces;
  for (const auto& [name, id] : record.spaces)
    spaces.Set(name, id);
  base::DictValue value;
  value.Set("profile", record.profile);
  value.Set("spaces", std::move(spaces));
  if (!record.history.is_null())
    value.Set("history", base::TimeToValue(record.history));
  ScopedDictPrefUpdate(&local_state, kImportRecordsPref)
      ->Set(Key(browser, folder), std::move(value));
}
}  // namespace tangent
