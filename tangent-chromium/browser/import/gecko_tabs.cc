// Copyright 2026 The Tangent Authors
//
// Firefox: browser/components/sessionstore/SessionFile.sys.mjs and
// TabState.sys.mjs. Zen: src/zen/sessionstore/ZenSessionManager.sys.mjs and
// src/zen/folders/ZenFolders.mjs.
#include <compression.h>

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/json/json_reader.h"
#include "base/numerics/byte_conversions.h"
#include "base/strings/cstring_view.h"
#include "base/strings/string_util.h"
#include "base/strings/stringprintf.h"
#include "base/strings/utf_string_conversions.h"
#include "sql/statement.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_tabs.h"

namespace tangent::onboarding {
namespace {
using Path = base::FilePath;
constexpr int64_t kMaxBytes = 128 * 1024 * 1024;
constexpr size_t kMaxSpaces = 128;
constexpr int kMaxDepth = 16;

std::string Field(const base::DictValue& dict, std::string_view key) {
  const auto* text = dict.FindString(key);
  return text ? *text : std::string();
}
bool Flag(const base::DictValue& dict, std::string_view key) {
  return dict.FindBool(key).value_or(false);
}

// "mozLz40\0", the size as 32 bits, one LZ4 block.
std::optional<base::DictValue> ReadCompressed(const Path& path) {
  const auto text = ReadSourceFile(path, kMaxBytes);
  if (!text || text->size() <= 12 ||
      !text->starts_with(std::string_view("mozLz40\0", 8)))
    return std::nullopt;
  const auto data = base::as_byte_span(*text);
  const size_t size = base::U32FromLittleEndian(data.subspan<8, 4>());
  if (!size || size > static_cast<size_t>(kMaxBytes))
    return std::nullopt;
  // One byte more than expected tells a longer block from a complete one.
  std::string json(size + 1, '\0');
  const auto block = data.subspan<12>();
  if (compression_decode_buffer(reinterpret_cast<uint8_t*>(json.data()),
                                json.size(), block.data(), block.size(),
                                nullptr, COMPRESSION_LZ4_RAW) != size)
    return std::nullopt;
  json.resize(size);
  return base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
}

struct Loaded {
  bool exists = false;
  std::optional<base::DictValue> data;
};

// The browser's own order: the file of a clean exit, which doesn't exist
// while it runs, the running state, then their backups.
Loaded LoadSession(const Path& profile) {
  Loaded out;
  const auto backups = profile.Append("sessionstore-backups");
  std::vector<Path> files = {profile.Append("sessionstore.jsonlz4")};
  if (!base::IsLink(backups)) {
    for (const char* name :
         {"recovery.jsonlz4", "recovery.baklz4", "previous.jsonlz4"})
      files.push_back(backups.Append(name));
  }
  for (const auto& file : files) {
    if (!base::PathExists(file))
      continue;
    out.exists = true;
    auto data = ReadCompressed(file);
    if (data && data->FindList("windows")) {
      out.data = std::move(data);
      return out;
    }
  }
  return out;
}

Loaded LoadZenSidebar(const Path& profile) {
  Loaded out;
  const auto backups = profile.Append("zen-sessions-backup");
  std::vector<Path> files = {profile.Append("zen-sessions.jsonlz4")};
  if (!base::IsLink(backups)) {
    files.push_back(backups.Append("clean.jsonlz4"));
    files.push_back(backups.Append("recovery.baklz4"));
    std::vector<Path> dated;
    base::FileEnumerator list(backups, false, base::FileEnumerator::FILES,
                              "zen-sessions-*");
    for (auto path = list.Next(); !path.empty() && dated.size() < 128;
         path = list.Next())
      dated.push_back(path);
    std::ranges::sort(dated, std::greater<>());
    files.insert(files.end(), dated.begin(), dated.end());
  }
  for (const auto& file : files) {
    if (!base::PathExists(file))
      continue;
    out.exists = true;
    auto data = ReadCompressed(file);
    const auto* spaces = data ? data->FindList("spaces") : nullptr;
    if (spaces && !spaces->empty()) {
      out.data = std::move(data);
      return out;
    }
  }
  return out;
}

struct Folder {
  std::string name;
  std::string parent;
  // Zen keeps a split view inside a folder as a folder of its own.
  bool split = false;
};

class Reader {
 public:
  explicit Reader(bool zen) : zen_(zen) {}

  void AddSpace(const std::string& id,
                const std::string& name,
                const std::string& icon,
                std::vector<std::string> colors) {
    if (id.empty() || out_.spaces.size() >= kMaxSpaces ||
        !spaces_.emplace(id, out_.spaces.size()).second)
      return;
    ArcSpaceStyle style;
    if (!icon.empty() && icon.size() <= 32 && base::IsStringUTF8(icon) &&
        !base::IsStringASCII(icon))
      style.icon = icon;
    if (colors.size() > 3)
      colors.resize(3);
    style.colors = std::move(colors);
    out_.spaces.push_back(
        {name.empty() ? "Space" : name, {}, std::move(style)});
  }

  void ReadSpaces(const base::DictValue& from) {
    const auto* list = from.FindList("spaces");
    for (size_t i = 0; zen_ && list && i < list->size(); ++i) {
      const auto* space = (*list)[i].GetIfDict();
      if (!space)
        continue;
      std::vector<std::string> colors;
      const auto* seeds = space->FindListByDottedPath("theme.gradientColors");
      for (size_t c = 0; seeds && c < seeds->size() && c < 3; ++c) {
        const auto* seed = (*seeds)[c].GetIfDict();
        const auto* rgb = seed ? seed->FindList("c") : nullptr;
        if (!rgb || rgb->size() != 3 ||
            !std::ranges::all_of(*rgb, [](const auto& v) {
              return v.GetIfDouble().has_value();
            }))
          continue;
        auto channel = [&](size_t at) {
          return static_cast<int>(
              std::clamp(*(*rgb)[at].GetIfDouble(), 0.0, 255.0));
        };
        colors.push_back(base::StringPrintf("#%02x%02x%02x", channel(0),
                                            channel(1), channel(2)));
      }
      AddSpace(Field(*space, "uuid"), Field(*space, "name"),
               Field(*space, "icon"), std::move(colors));
    }
  }

  void ReadWindow(const base::DictValue& window) {
    if (Flag(window, "isPrivate") || Flag(window, "isPopup") ||
        Flag(window, "isTaskbarTab"))
      return;
    ReadSpaces(window);
    std::map<std::string, Folder> folders;
    if (const auto* list = window.FindList("groups")) {
      for (const auto& value : *list) {
        if (const auto* group = value.GetIfDict())
          folders[Field(*group, "id")] = {Field(*group, "name"), {}, false};
      }
    }
    if (const auto* list = window.FindList("folders"); zen_ && list) {
      for (const auto& value : *list) {
        if (const auto* folder = value.GetIfDict())
          folders[Field(*folder, "id")] = {Field(*folder, "name"),
                                           Field(*folder, "parentId"),
                                           Flag(*folder, "splitViewGroup")};
      }
    }
    if (const auto* tabs = window.FindList("tabs")) {
      for (const auto& value : *tabs) {
        if (const auto* tab = value.GetIfDict())
          ReadTab(*tab, folders);
      }
    }
  }

  ImportedTabs Take() { return std::move(out_); }

 private:
  void ReadTab(const base::DictValue& tab,
               const std::map<std::string, Folder>& folders) {
    // Zen's placeholder of an empty folder, a preview, and the items of a
    // feed are no tabs of the person.
    if (Flag(tab, "isPrivate") ||
        (zen_ && (Flag(tab, "zenIsEmpty") || Flag(tab, "zenIsGlance") ||
                  !Field(tab, "zenLiveFolderItemId").empty())))
      return;
    const auto* entries = tab.FindList("entries");
    if (!entries || entries->empty())
      return;
    const int index =
        tab.FindInt("index").value_or(static_cast<int>(entries->size()));
    if (index < 1 || static_cast<size_t>(index) > entries->size())
      return;
    const auto* page = (*entries)[static_cast<size_t>(index) - 1].GetIfDict();
    const bool pinned = Flag(tab, "pinned");
    // A pinned tab in Zen belongs to the page it was pinned at.
    if (pinned && zen_) {
      const auto* home =
          tab.FindDictByDottedPath("_zenPinnedInitialState.entry");
      if (home && !Field(*home, "url").empty())
        page = home;
    }
    if (!page)
      return;
    // The window sync of Zen writes a shared tab once per window.
    if (const auto id = Field(tab, "zenSyncId");
        zen_ && !id.empty() && !seen_.insert(id).second)
      return;
    const GURL url(Field(*page, "url"));
    std::string title = zen_ ? Field(tab, "zenStaticLabel") : std::string();
    if (title.empty())
      title = Field(*page, "title");
    if (zen_ && Flag(tab, "zenEssential")) {
      out_.Add(out_.favorites, url, base::UTF8ToUTF16(title), {});
      return;
    }
    std::vector<std::u16string> path;
    std::string id = Field(tab, "groupId");
    for (int depth = 0; !id.empty() && depth < kMaxDepth; ++depth) {
      const auto it = folders.find(id);
      if (it == folders.end()) {
        if (depth == 0)
          path.emplace_back(kUnnamedGroup);
        break;
      }
      if (!it->second.split)
        path.push_back(it->second.name.empty()
                           ? kUnnamedGroup
                           : base::UTF8ToUTF16(it->second.name));
      id = it->second.parent;
    }
    std::ranges::reverse(path);
    if (path.empty() && !pinned)
      path.emplace_back(kOpenTabsFolder);
    const auto space = spaces_.find(Field(tab, "zenWorkspace"));
    out_.Add(space == spaces_.end() ? out_.loose : out_.spaces[space->second],
             url, base::UTF8ToUTF16(title), std::move(path));
  }

  const bool zen_;
  ImportedTabs out_;
  std::map<std::string, size_t> spaces_;
  std::set<std::string> seen_;
};

// Zen before 1.18 had its workspaces in the bookmarks database.
void ReadOldZenSpaces(const Path& profile, Reader& reader) {
  DatabaseCopy copy(sql::Database::Tag{"FirefoxImporter"});
  if (!copy.Open(profile.Append("places.sqlite"), 512 * 1024 * 1024))
    return;
  auto& db = copy.db();
  static constexpr base::cstring_view kColumns[] = {"uuid", "name", "icon",
                                                    "position"};
  for (const auto column : kColumns) {
    if (!db.DoesColumnExist("zen_workspaces", column))
      return;
  }
  sql::Statement rows(db.GetUniqueStatement(
      "SELECT uuid,name,icon FROM zen_workspaces ORDER BY position LIMIT 128"));
  while (rows.is_valid() && rows.Step())
    reader.AddSpace(rows.ColumnString(0), rows.ColumnString(1),
                    rows.ColumnString(2), {});
}
}  // namespace

ImportedTabs ReadGeckoTabs(const base::FilePath& profile, bool zen) {
  Reader reader(zen);
  bool exists = false;
  if (zen) {
    auto sidebar = LoadZenSidebar(profile);
    if (sidebar.data) {
      // One window's worth: spaces, folders, groups and tabs of the sidebar.
      reader.ReadWindow(*sidebar.data);
      return reader.Take();
    }
    exists = sidebar.exists;
    ReadOldZenSpaces(profile, reader);
  }
  const auto session = LoadSession(profile);
  if (!session.data) {
    auto out = reader.Take();
    out.status = exists || session.exists ? TabStatus::kUnreadable
                                          : TabStatus::kNone;
    return out;
  }
  for (const auto& value : *session.data->FindList("windows")) {
    if (const auto* window = value.GetIfDict())
      reader.ReadWindow(*window);
  }
  return reader.Take();
}
}  // namespace tangent::onboarding
