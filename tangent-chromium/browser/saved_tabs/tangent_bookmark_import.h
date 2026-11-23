// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAVED_TABS_TANGENT_BOOKMARK_IMPORT_H_
#define TANGENT_BROWSER_SAVED_TABS_TANGENT_BOOKMARK_IMPORT_H_

#include <cstddef>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/uuid.h"
#include "chrome/browser/importer/profile_writer.h"
#include "components/user_data_importer/common/imported_bookmark_entry.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

class Profile;

namespace tangent {

// What a space can hold of one import before it stops being a sidebar. Rows
// count folders too, because a folder is a row.
inline constexpr size_t kMaxImportVisibleRows = 200;
inline constexpr size_t kMaxImportFolders = 30;
inline constexpr size_t kMaxImportFolderDepth = 2;
// The whole import, visible and overflow: past this the source is not a
// bookmark collection anyone browses, and the rest is reported as dropped.
inline constexpr size_t kMaxImportUrls = 20000;

struct TangentBookmarkImportPlan {
  std::vector<TangentSavedTabBridge::ImportedItem> visible;
  // Flat. These stay searchable and never become rows of a space.
  std::vector<TangentSavedTabBridge::ImportedItem> overflow;
  // Entries left out: not http(s), a repeat of a URL, or past kMaxImportUrls.
  size_t dropped = 0;
};

// Toolbar entries first, then the rest, each in source order. A folder deeper
// than kMaxImportFolderDepth folds into its ancestor at that depth, and a row
// that would pass a cap goes to overflow.
TangentBookmarkImportPlan PlanBookmarkImport(
    const std::vector<user_data_importer::ImportedBookmarkEntry>& entries);

// Chromium's importers write through a ProfileWriter, whose AddBookmarks puts
// everything on the bookmark bar, which Tangent does not show. This one sends
// them to one space through the bridge. Pass it to
// ExternalProcessImporterHost::StartImportSettings with importer::FAVORITES.
class TangentBookmarkImportWriter final : public ProfileWriter {
 public:
  // Nullopt when the bridge refused the import, which then changed nothing.
  using Done = base::OnceCallback<void(
      std::optional<TangentSavedTabBridge::ImportReceipt> receipt,
      size_t dropped)>;

  TangentBookmarkImportWriter(Profile* profile,
                              const base::Uuid& space_id,
                              const std::string& space_name,
                              Done done);

  // ProfileWriter:
  void AddBookmarks(
      const std::vector<user_data_importer::ImportedBookmarkEntry>& bookmarks,
      const std::u16string& top_level_folder_name) override;

 private:
  ~TangentBookmarkImportWriter() override;

  const raw_ptr<Profile> profile_;
  const base::Uuid space_id_;
  const std::string space_name_;
  Done done_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SAVED_TABS_TANGENT_BOOKMARK_IMPORT_H_
