// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/import/tangent_import_coordinator.h"

#include <algorithm>
#include <cmath>
#include <map>
#include <set>
#include <utility>

#include "base/containers/fixed_flat_map.h"
#include "base/json/json_reader.h"
#include "base/strings/string_util.h"
#include "base/strings/stringprintf.h"
#include "base/strings/utf_string_conversions.h"
#include "base/values.h"

namespace tangent {

namespace {

constexpr size_t kMaxBookmarkRecursionDepth = 32;
constexpr size_t kMaxArcItemVisits = 8192;

std::optional<ImportBrowserKind> ParseBrowserKind(std::string_view name) {
  if (name == "arc")
    return ImportBrowserKind::kArc;
  if (name == "chrome")
    return ImportBrowserKind::kChrome;
  if (name == "dia")
    return ImportBrowserKind::kDia;
  if (name == "brave")
    return ImportBrowserKind::kBrave;
  if (name == "edge")
    return ImportBrowserKind::kEdge;
  if (name == "firefox")
    return ImportBrowserKind::kFirefox;
  if (name == "zen")
    return ImportBrowserKind::kZen;
  return std::nullopt;
}

void CollectBookmarkNode(
    const base::DictValue& node,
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
    if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
        url.has_password()) {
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

  const base::ListValue* children = node.FindList("children");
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

std::string ExtractArcProfileDir(const base::DictValue& profile_dict) {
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

// Arc stores the source colors as extended sRGB. Keep the original seeds
// instead of sampling its derived text, contrast or overlay palette.
ArcSpaceStyle ReadArcStyle(const base::DictValue& space) {
  ArcSpaceStyle style;
  const auto* info = space.FindDict("customInfo");
  if (!info)
    return style;
  if (const auto* emoji = info->FindStringByDottedPath("iconType.emoji");
      emoji && !emoji->empty() && emoji->size() <= 32 &&
      !base::IsStringASCII(*emoji)) {
    style.icon = *emoji;
  } else if (const auto* name = info->FindStringByDottedPath("iconType.icon")) {
    // Arc serializes picker names (including Ionicons-style aliases).
    // Keep only IDs from Tangent's searchable Phosphor set. In particular,
    // "medical" is the six-spoke star, distinct from "bandage".
    static constexpr auto icons =
        base::MakeFixedFlatMap<std::string_view, std::string_view>({
            {"airplane", "airplane"},
            {"albums", "cards"},
            {"albums-outline", "cards"},
            {"apps", "dots-nine"},
            {"archive", "archive"},
            {"asterisk", "asterisk"},
            {"bag", "shopping-bag"},
            {"bandage", "bandaids"},
            {"bandaids", "bandaids"},
            {"barbell", "barbell"},
            {"baseball", "baseball"},
            {"basket", "basket"},
            {"bed", "bed"},
            {"bell", "bell"},
            {"bonfire", "campfire"},
            {"book", "book-open"},
            {"book-open", "book-open"},
            {"bookmark", "bookmark-simple"},
            {"bookmark-simple", "bookmark-simple"},
            {"books", "books"},
            {"briefcase", "briefcase"},
            {"bulb", "lightbulb"},
            {"calendar", "calendar"},
            {"calendar-number", "calendar"},
            {"camera", "camera"},
            {"campfire", "campfire"},
            {"car", "car"},
            {"cards", "cards"},
            {"chat-circle-dots", "chat-circle-dots"},
            {"chatbox", "chat"},
            {"chatbox-ellipses", "chat-circle-dots"},
            {"chatbubble", "chat-circle-dots"},
            {"chatbubble-ellipses", "chat-circle-dots"},
            {"chatbubbles", "chats-circle"},
            {"check-square", "check-square"},
            {"checkbox", "check-square"},
            {"checkbox-outline", "check-square"},
            {"checkmark-circle", "check-circle"},
            {"circle", "circle"},
            {"cloud", "cloud"},
            {"cloud-done", "cloud-check"},
            {"cloud-outline", "cloud-fog"},
            {"cloudy", "cloud"},
            {"cloudy-outline", "cloud-fog"},
            {"code", "code"},
            {"code-slash", "code"},
            {"coffee", "coffee"},
            {"color-fill", "paint-bucket"},
            {"color-filter", "circles-three"},
            {"color-palette", "palette"},
            {"color-wand", "magic-wand"},
            {"construct", "wrench"},
            {"copy", "copy"},
            {"database", "database"},
            {"diamond", "diamond"},
            {"document", "file"},
            {"document-text", "file-text"},
            {"documents", "files"},
            {"dots-nine", "dots-nine"},
            {"egg", "egg"},
            {"ellipse", "circle"},
            {"envelope", "envelope"},
            {"file", "file"},
            {"file-tray", "tray"},
            {"file-tray-full", "tray"},
            {"file-tray-stacked", "stack"},
            {"fire", "fire"},
            {"flag", "flag"},
            {"flash", "lightning"},
            {"flash-outline", "lightning"},
            {"flower", "flower"},
            {"folder", "folder"},
            {"fork-knife", "fork-knife"},
            {"game-controller", "game-controller"},
            {"gift", "gift"},
            {"globe", "globe"},
            {"graduation-cap", "graduation-cap"},
            {"grid", "squares-four"},
            {"grid-outline", "squares-four"},
            {"hammer", "hammer"},
            {"headphones", "headphones"},
            {"heart", "heart"},
            {"heart-half", "heart"},
            {"home", "house"},
            {"house", "house"},
            {"laptop", "laptop"},
            {"layers", "stack"},
            {"leaf", "leaf"},
            {"lightbulb", "lightbulb"},
            {"lightning", "lightning"},
            {"mail", "envelope"},
            {"map", "map-trifold"},
            {"map-trifold", "map-trifold"},
            {"medical", "asterisk"},
            {"moon", "moon"},
            {"music", "music-note"},
            {"music-note", "music-note"},
            {"music-notes", "music-notes"},
            {"musical-note", "music-note"},
            {"musical-notes", "music-notes"},
            {"notifications", "bell"},
            {"paint-brush", "paint-brush"},
            {"palette", "palette"},
            {"paw", "paw-print"},
            {"paw-print", "paw-print"},
            {"people", "users"},
            {"people-circle", "users"},
            {"people-sharp", "users"},
            {"pizza", "pizza"},
            {"planet", "planet"},
            {"receipt", "receipt"},
            {"restaurant", "fork-knife"},
            {"rocket", "rocket-launch"},
            {"server", "database"},
            {"shapes", "shapes"},
            {"skull", "skull"},
            {"smiley", "smiley"},
            {"square", "square"},
            {"squares-four", "squares-four"},
            {"stack", "stack"},
            {"star", "star"},
            {"sun", "sun"},
            {"sunny", "sun"},
            {"terminal", "terminal-window"},
            {"terminal-outline", "terminal-window"},
            {"terminal-window", "terminal-window"},
            {"thumbs-up", "thumbs-up"},
            {"train", "train"},
            {"train-outline", "train"},
            {"train-sharp", "train"},
            {"tray", "tray"},
            {"tree", "tree"},
            {"tree-palm", "tree-palm"},
            {"triangle", "triangle"},
            {"user", "user"},
            {"users", "users"},
            {"video-camera", "video-camera"},
            {"videocam", "video-camera"},
            {"work", "briefcase"},
            {"wrench", "wrench"},
        });
    // Accept dashed and Swift camel-case spellings of compound names.
    std::string key;
    for (char c : *name) {
      if (base::IsAsciiUpper(c) && !key.empty() && key.back() != '-')
        key.push_back('-');
      key.push_back(base::ToLowerASCII(c));
    }
    if (auto match = icons.find(key); match != icons.end()) {
      style.icon = "phosphor:";
      style.icon.append(match->second);
    }
  }
  const auto* single =
      info->FindDictByDottedPath("windowTheme.background.single._0");
  if (!single)
    return style;
  const auto* appearance =
      single->FindString("contentOverBackgroundAppearance");
  style.appearance = appearance && *appearance == "light" ? 1 : 0;
  auto add = [&](const base::DictValue* color) {
    if (!color || style.colors.size() >= 3 ||
        color->FindDouble("alpha").value_or(1.) <= 0)
      return;
    auto r = color->FindDouble("red"), g = color->FindDouble("green"),
         b = color->FindDouble("blue");
    if (!r || !g || !b)
      return;
    auto unit = [](double v) {
      return static_cast<unsigned>(std::round(255 * std::clamp(v, 0., 1.)));
    };
    style.colors.push_back(
        base::StringPrintf("#%02x%02x%02x", unit(*r), unit(*g), unit(*b)));
  };
  const auto* paint =
      single->FindDictByDottedPath("style.color._0.blendedGradient._0");
  if (!paint)
    paint =
        single->FindDictByDottedPath("style.color._0.blendedSingleColor._0");
  if (paint) {
    style.grain = std::clamp(
        paint->FindDoubleByDottedPath("modifiers.noiseFactor").value_or(0.), 0.,
        1.);
    if (const auto* colors = paint->FindList("baseColors")) {
      for (const auto& color : *colors)
        add(color.GetIfDict());
    } else
      add(paint->FindDict("color"));
  }
  if (style.colors.empty())
    add(info->FindDictByDottedPath("windowTheme.primaryColorPalette.shaded"));
  return style;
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
    std::set<std::string>* visits,
    std::vector<user_data_importer::ImportedBookmarkEntry>* out,
    size_t depth = 0) {
  if (visits->size() >= kMaxArcItemVisits ||
      depth >= kMaxBookmarkRecursionDepth || !visits->insert(node_id).second) {
    return;
  }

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
      if (item.url.is_valid() && item.url.SchemeIsHTTPOrHTTPS() &&
          !item.url.has_username() && !item.url.has_password()) {
        user_data_importer::ImportedBookmarkEntry entry;
        entry.in_toolbar = false;
        entry.is_folder = false;
        entry.url = item.url;
        entry.path = folder_path;
        entry.title = item.title.empty() ? base::UTF8ToUTF16(item.url.spec())
                                         : base::UTF8ToUTF16(item.title);
        out->push_back(std::move(entry));
      }
    } else {
      const bool pushed = !item.title.empty();
      if (pushed) {
        folder_path.push_back(base::UTF8ToUTF16(item.title));
      }
      CollectArcEntries(child_id, items, parent_children, folder_path, visits,
                        out, depth + 1);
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
  const base::ListValue* targets_list = parsed->GetDict().FindList("targets");
  if (!targets_list || targets_list->empty()) {
    return std::nullopt;
  }

  ValidatedMigrationPlan plan;
  std::set<std::string> seen_target_ids;
  for (const base::Value& target_val : *targets_list) {
    const base::DictValue* target_dict = target_val.GetIfDict();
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

    const base::ListValue* sources_list = target_dict->FindList("sources");
    if (!sources_list) {
      return std::nullopt;
    }
    for (const base::Value& src_val : *sources_list) {
      const base::DictValue* src_dict = src_val.GetIfDict();
      if (!src_dict) {
        return std::nullopt;
      }
      const std::string* source_id = src_dict->FindString("source_id");
      const std::string* browser_str = src_dict->FindString("browser");
      const std::string* dir_name = src_dict->FindString("profile_dir_name");
      const std::string* raw_path = src_dict->FindString("profile_path");
      const base::DictValue* cats = src_dict->FindDict("categories");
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
ParseChromiumBookmarksJson(std::string_view json,
                           bool* valid) {
  if (valid)
    *valid = false;
  std::vector<user_data_importer::ImportedBookmarkEntry> out;
  std::optional<base::Value> parsed =
      base::JSONReader::Read(
          json, base::JSON_PARSE_RFC | base::JSON_REPLACE_INVALID_CHARACTERS);
  if (!parsed || !parsed->is_dict()) {
    return out;
  }
  const base::DictValue* roots = parsed->GetDict().FindDict("roots");
  if (!roots) {
    return out;
  }

  if (valid)
    *valid = true;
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
  const base::DictValue* sidebar = parsed->GetDict().FindDict("sidebar");
  if (!sidebar) {
    return extract;
  }
  const base::ListValue* containers = sidebar->FindList("containers");
  if (!containers) {
    return extract;
  }

  for (const base::Value& container_val : *containers) {
    const base::DictValue* container = container_val.GetIfDict();
    if (!container) {
      continue;
    }
    const base::ListValue* spaces = container->FindList("spaces");
    if (!spaces) {
      continue;
    }

    std::map<std::string, ArcRawItem> items;
    std::map<std::string, std::vector<std::string>> parent_children;
    if (const base::ListValue* items_list = container->FindList("items")) {
      for (const base::Value& item_val : *items_list) {
        const base::DictValue* item_dict = item_val.GetIfDict();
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
        if (const base::DictValue* data = item_dict->FindDict("data")) {
          if (const base::DictValue* tab = data->FindDict("tab")) {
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
        if (const auto* children = item_dict->FindList("childrenIds")) {
          for (const auto& child : *children)
            if (child.is_string())
              raw.children.push_back(child.GetString());
        }
        if (parent && !parent->empty()) {
          parent_children[*parent].push_back(*id);
        }
        items.emplace(*id, std::move(raw));
      }
    }

    // Arc's flat items array is unordered. Honor each folder's ordering,
    // retaining any links missing from an older childrenIds list.
    for (auto& [id, children] : parent_children) {
      auto parent = items.find(id);
      if (parent == items.end() || parent->second.children.empty())
        continue;
      std::set<std::string> rest(children.begin(), children.end());
      std::vector<std::string> ordered;
      for (const auto& child : parent->second.children)
        if (rest.erase(child))
          ordered.push_back(child);
      for (const auto& child : children)
        if (rest.erase(child))
          ordered.push_back(child);
      children = std::move(ordered);
    }
    std::set<std::string> visits;
    if (const base::ListValue* top_apps =
            container->FindList("topAppsContainerIDs")) {
      for (size_t i = 0; i + 1 < top_apps->size(); i += 2) {
        const base::DictValue* key_dict = (*top_apps)[i].GetIfDict();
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
      const base::DictValue* space_dict = space_val.GetIfDict();
      if (!space_dict) {
        continue;
      }
      const std::string* space_id = space_dict->FindString("id");
      if (!space_id || space_id->empty()) {
        continue;
      }
      const base::DictValue* prof_dict = space_dict->FindDict("profile");
      const std::string space_profile =
          prof_dict ? ExtractArcProfileDir(*prof_dict) : "Default";
      if (space_profile != profile_dir_name) {
        continue;
      }

      ArcImportedSpace imported;
      imported.style = ReadArcStyle(*space_dict);
      imported.source_space_id = *space_id;
      const std::string* title = space_dict->FindString("title");
      imported.title = (title && !title->empty()) ? *title : "Space";

      if (const base::ListValue* cids = space_dict->FindList("containerIDs")) {
        bool recent = false;
        for (const base::Value& cid_val : *cids) {
          const std::string* cid = cid_val.GetIfString();
          if (cid && (*cid == "pinned" || *cid == "unpinned")) {
            recent = *cid == "unpinned";
            continue;
          }
          if (cid) {
            std::vector<std::u16string> path;
            CollectArcEntries(
                *cid, items, parent_children, path, &visits,
                recent ? &imported.open_entries : &imported.saved_entries);
          }
        }
      }
      extract.spaces.push_back(std::move(imported));
    }
  }

  return extract;
}

}  // namespace tangent
