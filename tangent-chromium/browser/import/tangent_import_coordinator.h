// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_IMPORT_TANGENT_IMPORT_COORDINATOR_H_
#define TANGENT_BROWSER_IMPORT_TANGENT_IMPORT_COORDINATOR_H_

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_path.h"
#include "components/user_data_importer/common/imported_bookmark_entry.h"
#include "url/gurl.h"

namespace tangent {

enum class ImportBrowserKind {
  kArc,
  kChrome,
  kDia,
  kBrave,
  kEdge,
  kFirefox,
  kZen,
};

struct ImportCategorySelection {
  bool spaces = false;
  bool bookmarks = false;
  bool history = false;
  bool logins = false;
  bool sessions = false;
};

struct ValidatedSourceImport {
  std::string source_id;
  ImportBrowserKind browser = ImportBrowserKind::kChrome;
  std::string profile_dir_name;
  base::FilePath profile_path;
  ImportCategorySelection categories;
};

struct ValidatedTargetProfilePlan {
  std::string id;
  std::string name;
  bool is_existing = false;
  std::optional<std::string> primary_session_source_id;
  std::vector<ValidatedSourceImport> sources;
};

struct ValidatedMigrationPlan {
  std::vector<ValidatedTargetProfilePlan> targets;
};

struct ArcSpaceStyle {
  std::string icon = "phosphor:bookmarks";
  std::vector<std::string> colors;
  double grain = 0;
  int appearance = 0;
};

struct ArcImportedSpace {
  ArcSpaceStyle style;
  std::string source_space_id;
  std::string title;
  std::vector<user_data_importer::ImportedBookmarkEntry> saved_entries;
  std::vector<user_data_importer::ImportedBookmarkEntry> open_entries;
};

struct ArcSidebarImportExtract {
  std::vector<ArcImportedSpace> spaces;
  std::vector<user_data_importer::ImportedBookmarkEntry> favorites;
};

struct ImportExecutionReceipt {
  size_t profiles_created = 0;
  size_t spaces_created = 0;
  size_t bookmarks_imported = 0;
  size_t logins_imported = 0;
  size_t sessions_imported = 0;
  std::vector<std::string> warnings;
};

// Strictly parses and validates the Rust `MigrationPlanPayload` JSON crossing
// the FFI boundary. Rejects malformed JSON, empty target names, duplicate
// target IDs, unknown browser identifiers, or non-absolute source paths.
std::optional<ValidatedMigrationPlan> ParseMigrationPlanJson(
    std::string_view json);

// Parses a Chromium `Bookmarks` JSON document into Chromium's canonical
// `ImportedBookmarkEntry` list so all bookmark imports flow exclusively through
// Tangent's existing `PlanBookmarkImport` / `TangentBookmarkImportWriter`.
std::vector<user_data_importer::ImportedBookmarkEntry>
ParseChromiumBookmarksJson(std::string_view json,
                           bool* valid = nullptr);

// Extracts Arc spaces, saved folders/tabs, and Top Apps favorites belonging to
// `profile_dir_name` (e.g. "Default", "Profile 1") from `StorableSidebar.json`.
ArcSidebarImportExtract ParseArcSidebarSpacesJson(
    std::string_view json,
    std::string_view profile_dir_name);

}  // namespace tangent

#endif  // TANGENT_BROWSER_IMPORT_TANGENT_IMPORT_COORDINATOR_H_
