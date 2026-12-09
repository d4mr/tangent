// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/import/tangent_import_coordinator.h"

#include <map>
#include <set>
#include <utility>

#include "base/json/json_reader.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/values.h"

namespace tangent {

namespace {

constexpr size_t kMaxBookmarkRecursionDepth = 32;
constexpr size_t kMaxArcItemVisits = 8192;

std::optional<ImportBrowserKind> ParseBrowserKind(std::string_view name) {
  if (name == "arc") return ImportBrowserKind::kArc;
  if (name == "chrome") return ImportBrowserKind::kChrome;
  if (name == "dia") return ImportBrowserKind::kDia;
  if (name == "brave") return ImportBrowserKind::kBrave;
  if (name == "edge") return ImportBrowserKind::kEdge;
  if (name == "firefox") return ImportBrowserKind::kFirefox;
  if (name == "zen") return ImportBrowserKind::kZen;
  return std::nullopt;
}

void CollectBookmarkNode(
    const base::Value::Dict& node,
    bool in_toolbar,
    std::vector<std::u16string>& path,
    size_t depth,
    std::vector<user_data_importer::ImportedBookmarkEntry>* out) {
  if (depth > kMaxBookmarkRecursionDepth) {
    return;
  }
  const std::string* type = node.FindString("type");
  if (type && *type == "url") {
    const std::string* raw_url = node.FindString("url");
    if (!raw_url) {
      return;
    }
    GURL url(*raw_url);
    if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
      return;
    }
    user_data_importer::ImportedBookmarkEntry entry;
    entry.in_toolbar = in_toolbar;
    entry.is_folder = false;
    entry.url = std::move(url);
    entry.path = path;
    const std::string* name = node.FindString("name");
    entry.title = name ? base::UTF8ToUTF16(*name) : base::UTF8ToUTF16(*raw_url);
    out->push_back(std::move(entry));
    return;
  }

  const base::Value::List* children = node.FindList("children");
  if (!children) {
    return;
  }
  const std::string* folder_name = node.FindString("name");
  const bool pushed = folder_name && !folder_name->empty();
  if (pushed) {
    path.push_back(base::UTF8ToUTF16(*folder_name));
  }
  for (const base::Value& child : *children) {
    if (const auto* child_dict = child.GetIfDict()) {
      CollectBookmarkNode(*child_dict, in_toolbar, path, depth + 1, out);
    }
  }
  if (pushed) {
    path.pop_back();
  }
}

std::string ExtractArcProfileDir(const base::Value::Dict& profile_dict) {
  if (profile_dict.Find("default")) {
    return "Default";
  }
  if (const auto* custom = profile_dict.FindDict("custom")) {
    if (const auto* inner = custom->FindDict("_0")) {
      if (const std::string* dir = inner->FindString("directoryBasename");
          dir && !dir->empty()) {
        return *dir;
      }
    }
    if (const std::string* dir = custom->FindString("_0");
        dir && !dir->empty()) {
      return *dir;
    }
  }
  return "Default";
}

struct ArcRawItem {
  std::string id;
  std::string title;
  GURL url;
  bool is_tab = false;
  std::vector<std::string> children;
};

void CollectArcEntries(
    const std::string& node_id,
    const std::map<std::string, ArcRawItem>& items,
    const std::map<std::string, std::vector<std::string>>& parent_children,
    std::vector<std::u16string>& folder_path,
    size_t* visits,
    std::vector<user_data_importer::ImportedBookmarkEntry>* out) {
  if (*visits >= kMaxArcItemVisits) {
    return;
  }
  ++(*visits);

  const auto it = parent_children.find(node_id);
  if (it == parent_children.end()) {
    return;
  }
  for (const std::string& child_id : it->second) {
    const auto item_it = items.find(child_id);
    if (item_it == items.end()) {
      continue;
    }
    const ArcRawItem& item = item_it->second;
    if (item.is_tab) {
      if (item.url.is_valid() && item.url.SchemeIsHTTPOrHTTPS()) {
        user_data_importer::ImportedBookmarkEntry entry;
        entry.in_toolbar = false;
        entry.is_folder = false;
        entry.url = item.url;
        entry.path = folder_path;
        entry.title = item.title.empty()
                          ? base::UTF8ToUTF16(item.url.spec())
                          : base::UTF8ToUTF16(item.title);
        out->push_back(std::move(entry));
      }
    } else {
      const bool pushed = !item.title.empty();
      if (pushed) {
        folder_path.push_back(base::UTF8ToUTF16(item.title));
      }
      CollectArcEntries(child_id, items, parent_children, folder_path, visits,
                        out);
      if (pushed) {
        folder_path.pop_back();
      }
    }
  }
}

}  // namespace

std::optional<ValidatedMigrationPlan> ParseMigrationPlanJson(
    std::string_view json) {
  std::optional<base::Value> parsed =
      base::JSONReader::Read(json, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return std::nullopt;
  }
  const base::Value::List* targets_list = parsed->GetDict().FindList("targets");
  if (!targets_list || targets_list->empty()) {
    return std::nullopt;
  }

  ValidatedMigrationPlan plan;
  std::set<std::string> seen_target_ids;
  for (const base::Value& target_val : *targets_list) {
    const base::Value::Dict* target_dict = target_val.GetIfDict();
    if (!target_dict) {
      return std::nullopt;
    }
    const std::string* id = target_dict->FindString("id");
    const std::string* name = target_dict->FindString("name");
    if (!id || id->empty() || !name ||
        base::TrimWhitespaceASCII(*name, base::TRIM_ALL).empty()) {
      return std::nullopt;
    }
    if (!seen_target_ids.insert(*id).second) {
      return std::nullopt;
    }

    ValidatedTargetProfilePlan target;
    target.id = *id;
    target.name = std::string(base::TrimWhitespaceASCII(*name, base::TRIM_ALL));
    target.is_existing = target_dict->FindBool("is_existing").value_or(false);
    if (const std::string* primary =
            target_dict->FindString("primary_session_source_id");
        primary && !primary->empty()) {
      target.primary_session_source_id = *primary;
    }

    const base::Value::List* sources_list = target_dict->FindList("sources");
    if (!sources_list) {
      return std::nullopt;
    }
    for (const base::Value& src_val : *sources_list) {
      const base::Value::Dict* src_dict = src_val.GetIfDict();
      if (!src_dict) {
        return std::nullopt;
      }
      const std::string* source_id = src_dict->FindString("source_id");
      const std::string* browser_str = src_dict->FindString("browser");
      const std::string* dir_name = src_dict->FindString("profile_dir_name");
      const std::string* raw_path = src_dict->FindString("profile_path");
      const base::Value::Dict* cats = src_dict->FindDict("categories");
      if (!source_id || source_id->empty() || !browser_str || !dir_name ||
          !raw_path || raw_path->empty() || !cats) {
        return std::nullopt;
      }
      const std::optional<ImportBrowserKind> browser =
          ParseBrowserKind(*browser_str);
      if (!browser) {
        return std::nullopt;
      }
      base::FilePath path = base::FilePath::FromUTF8Unsafe(*raw_path);
      if (!path.IsAbsolute() || path.ReferencesParent()) {
        return std::nullopt;
      }

      ValidatedSourceImport src;
      src.source_id = *source_id;
      src.browser = *browser;
      src.profile_dir_name = *dir_name;
      src.profile_path = std::move(path);
      src.categories.spaces = cats->FindBool("spaces").value_or(false);
      src.categories.bookmarks = cats->FindBool("bookmarks").value_or(false);
      src.categories.history = cats->FindBool("history").value_or(false);
      src.categories.logins = cats->FindBool("logins").value_or(false);
      src.categories.sessions = cats->FindBool("sessions").value_or(false);
      target.sources.push_back(std::move(src));
    }
    plan.targets.push_back(std::move(target));
  }
  return plan;
}

std::vector<user_data_importer::ImportedBookmarkEntry>
ParseChromiumBookmarksJson(std::string_view json) {
  std::vector<user_data_importer::ImportedBookmarkEntry> out;
  std::optional<base::Value> parsed =
      base::JSONReader::Read(json, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return out;
  }
  const base::Value::Dict* roots = parsed->GetDict().FindDict("roots");
  if (!roots) {
    return out;
  }

  for (const auto& [key, is_toolbar] :
       {std::pair{"bookmark_bar", true}, std::pair{"other", false},
        std::pair{"synced", false}}) {
    if (const auto* root_dict = roots->FindDict(key)) {
      std::vector<std::u16string> path;
      CollectBookmarkNode(*root_dict, is_toolbar, path, 0, &out);
    }
  }
  return out;
}

ArcSidebarImportExtract ParseArcSidebarSpacesJson(
    std::string_view json,
    std::string_view profile_dir_name) {
  ArcSidebarImportExtract extract;
  std::optional<base::Value> parsed =
      base::JSONReader::Read(json, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return extract;
  }
  const base::Value::Dict* sidebar = parsed->GetDict().FindDict("sidebar");
  if (!sidebar) {
    return extract;
  }
  const base::Value::List* containers = sidebar->FindList("containers");
  if (!containers) {
    return extract;
  }

  for (const base::Value& container_val : *containers) {
    const base::Value::Dict* container = container_val.GetIfDict();
    if (!container) {
      continue;
    }
    const base::Value::List* spaces = container->FindList("spaces");
    if (!spaces) {
      continue;
    }

    std::map<std::string, ArcRawItem> items;
    std::map<std::string, std::vector<std::string>> parent_children;
    if (const base::Value::List* items_list = container->FindList("items")) {
      for (const base::Value& item_val : *items_list) {
        const base::Value::Dict* item_dict = item_val.GetIfDict();
        if (!item_dict) {
          continue;
        }
        const std::string* id = item_dict->FindString("id");
        const std::string* parent = item_dict->FindString("parentID");
        if (!id || id->empty()) {
          continue;
        }
        ArcRawItem raw;
        raw.id = *id;
        if (const std::string* title = item_dict->FindString("title")) {
          raw.title = *title;
        }
        if (const base::Value::Dict* data = item_dict->FindDict("data")) {
          if (const base::Value::Dict* tab = data->FindDict("tab")) {
            raw.is_tab = true;
            if (const std::string* url = tab->FindString("savedURL")) {
              raw.url = GURL(*url);
            }
            if (raw.title.empty()) {
              if (const std::string* saved_title =
                      tab->FindString("savedTitle")) {
                raw.title = *saved_title;
              }
            }
          }
        }
        if (parent && !parent->empty()) {
          parent_children[*parent].push_back(*id);
        }
        items.emplace(*id, std::move(raw));
      }
    }

    size_t visits = 0;
    if (const base::Value::List* top_apps =
            container->FindList("topAppsContainerIDs")) {
      for (size_t i = 0; i + 1 < top_apps->size(); i += 2) {
        const base::Value::Dict* key_dict = (*top_apps)[i].GetIfDict();
        const std::string* cid = (*top_apps)[i + 1].GetIfString();
        if (key_dict && cid &&
            ExtractArcProfileDir(*key_dict) == profile_dir_name) {
          std::vector<std::u16string> path;
          CollectArcEntries(*cid, items, parent_children, path, &visits,
                            &extract.favorites);
        }
      }
    }

    for (const base::Value& space_val : *spaces) {
      const base::Value::Dict* space_dict = space_val.GetIfDict();
      if (!space_dict) {
        continue;
      }
      const std::string* space_id = space_dict->FindString("id");
      if (!space_id || space_id->empty()) {
        continue;
      }
      const base::Value::Dict* prof_dict = space_dict->FindDict("profile");
      const std::string space_profile =
          prof_dict ? ExtractArcProfileDir(*prof_dict) : "Default";
      if (space_profile != profile_dir_name) {
        continue;
      }

      ArcImportedSpace imported;
      imported.source_space_id = *space_id;
      const std::string* title = space_dict->FindString("title");
      imported.title = (title && !title->empty()) ? *title : "Space";

      if (const base::Value::List* cids = space_dict->FindList("containerIDs")) {
        for (const base::Value& cid_val : *cids) {
          const std::string* cid = cid_val.GetIfString();
          if (cid && *cid != "pinned" && *cid != "unpinned") {
            std::vector<std::u16string> path;
            CollectArcEntries(*cid, items, parent_children, path, &visits,
                              &imported.saved_entries);
          }
        }
      }
      extract.spaces.push_back(std::move(imported));
    }
  }

  return extract;
}

}  // namespace tangent
