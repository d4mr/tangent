// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORT_RECORD_H_
#define TANGENT_BROWSER_IMPORT_IMPORT_RECORD_H_

#include <map>
#include <optional>
#include <string>
#include <string_view>

#include "base/time/time.h"

class PrefRegistrySimple;
class PrefService;

namespace tangent {

// Where one profile of another browser went. Importing it again, today or
// next month, goes to the same profile and spaces and adds only what is new.
// It holds folder names and IDs, no path and nothing that was imported.
struct ImportRecord {
  ImportRecord();
  ImportRecord(const ImportRecord&);
  ImportRecord& operator=(const ImportRecord&);
  ~ImportRecord();

  // The folder name of the Tangent profile.
  std::string profile;
  // The name of a space in the other browser, and the ID of ours.
  std::map<std::string, std::string> spaces;
  // The newest visit that was copied. Null if history never was.
  base::Time history;
};

void RegisterImportRecordPrefs(PrefRegistrySimple* registry);
std::optional<ImportRecord> FindImportRecord(const PrefService& local_state,
                                             std::string_view browser,
                                             std::string_view folder);
void SaveImportRecord(PrefService& local_state,
                      std::string_view browser,
                      std::string_view folder,
                      const ImportRecord& record);

}  // namespace tangent

#endif  // TANGENT_BROWSER_IMPORT_IMPORT_RECORD_H_
