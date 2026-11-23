// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"

#include <map>
#include <set>
#include <utility>

#include "base/containers/adapters.h"
#include "base/functional/callback.h"
#include "base/logging.h"
#include "base/strings/utf_string_conversions.h"
#include "url/gurl.h"

namespace tangent {

namespace {

using user_data_importer::ImportedBookmarkEntry;
using Item = TangentSavedTabBridge::ImportedItem;

struct PlanNode {
  std::u16string title;
  GURL url;  // Empty for a folder.
  std::vector<size_t> children;
};

// The entry's folders as a space will hold them. A toolbar entry's first path
// element names the source's toolbar, which is not a folder of the user's.
std::vector<std::u16string> FolderPath(const ImportedBookmarkEntry& entry) {
  std::vector<std::u16string> path;
  for (size_t i = entry.in_toolbar ? 1 : 0;
       i < entry.path.size() && path.size() < kMaxImportFolderDepth; ++i) {
    if (!entry.path[i].empty()) {
      path.push_back(entry.path[i]);
    }
  }
  return path;
}

}  // namespace

TangentBookmarkImportPlan PlanBookmarkImport(
    const std::vector<ImportedBookmarkEntry>& entries) {
  TangentBookmarkImportPlan plan;
  std::vector<PlanNode> nodes(1);  // nodes[0] is the import's folder.
  std::map<std::pair<size_t, std::u16string>, size_t> folders;
  std::set<std::string> seen;
  size_t visible_rows = 0;

  const auto place = [&](const ImportedBookmarkEntry& entry) {
    // An empty source folder is not a bookmark, and is not worth a row.
    if (entry.is_folder) {
      return;
    }
    if (!entry.url.is_valid() || !entry.url.SchemeIsHTTPOrHTTPS() ||
        seen.size() >= kMaxImportUrls ||
        !seen.insert(entry.url.spec()).second) {
      ++plan.dropped;
      return;
    }
    const std::u16string title = entry.title.empty()
                                     ? base::UTF8ToUTF16(entry.url.spec())
                                     : entry.title;
    const std::vector<std::u16string> path = FolderPath(entry);

    size_t missing = 0;
    size_t parent = 0;
    for (const std::u16string& name : path) {
      const auto found = folders.find({parent, name});
      if (missing > 0 || found == folders.end()) {
        ++missing;
      } else {
        parent = found->second;
      }
    }
    if (folders.size() + missing > kMaxImportFolders ||
        visible_rows + missing + 1 > kMaxImportVisibleRows) {
      plan.overflow.push_back(Item{title, entry.url, 0});
      return;
    }

    parent = 0;
    for (const std::u16string& name : path) {
      const auto [it, inserted] =
          folders.try_emplace({parent, name}, nodes.size());
      if (inserted) {
        nodes.push_back(PlanNode{name, GURL(), {}});
        nodes[parent].children.push_back(it->second);
      }
      parent = it->second;
    }
    nodes[parent].children.push_back(nodes.size());
    nodes.push_back(PlanNode{title, entry.url, {}});
    visible_rows += missing + 1;
  };

  for (const ImportedBookmarkEntry& entry : entries) {
    if (entry.in_toolbar) {
      place(entry);
    }
  }
  for (const ImportedBookmarkEntry& entry : entries) {
    if (!entry.in_toolbar) {
      place(entry);
    }
  }

  std::vector<std::pair<size_t, int>> stack;
  for (size_t child : base::Reversed(nodes[0].children)) {
    stack.emplace_back(child, 0);
  }
  while (!stack.empty()) {
    const auto [index, depth] = stack.back();
    stack.pop_back();
    const PlanNode& node = nodes[index];
    plan.visible.push_back(Item{node.title, node.url, depth});
    for (size_t child : base::Reversed(node.children)) {
      stack.emplace_back(child, depth + 1);
    }
  }
  return plan;
}

TangentBookmarkImportWriter::TangentBookmarkImportWriter(
    Profile* profile,
    const base::Uuid& space_id,
    const std::string& space_name,
    Done done)
    : ProfileWriter(profile),
      profile_(profile),
      space_id_(space_id),
      space_name_(space_name),
      done_(std::move(done)) {}

TangentBookmarkImportWriter::~TangentBookmarkImportWriter() = default;

void TangentBookmarkImportWriter::AddBookmarks(
    const std::vector<ImportedBookmarkEntry>& bookmarks,
    const std::u16string& top_level_folder_name) {
  // ExternalProcessImporterClient delivers a source's bookmarks in one call.
  if (!done_) {
    LOG(ERROR) << "tangent-diag: bookmark import delivered a second batch";
    return;
  }
  const TangentBookmarkImportPlan plan = PlanBookmarkImport(bookmarks);
  if (plan.visible.empty()) {
    std::move(done_).Run(TangentSavedTabBridge::ImportReceipt{}, plan.dropped);
    return;
  }
  TangentSavedTabBridge* const bridge =
      TangentSavedTabBridge::GetForProfile(profile_);
  std::optional<TangentSavedTabBridge::ImportReceipt> receipt;
  if (bridge) {
    receipt = bridge->ImportBookmarks(
        space_id_, space_name_,
        top_level_folder_name.empty() ? u"Imported" : top_level_folder_name,
        plan.visible, plan.overflow);
  }
  std::move(done_).Run(std::move(receipt), plan.dropped);
}

}  // namespace tangent
