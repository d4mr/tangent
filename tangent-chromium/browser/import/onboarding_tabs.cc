// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/onboarding_tabs.h"

#include <compression.h>

#include <iterator>
#include <map>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/numerics/byte_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "components/sessions/core/command_storage_backend.h"
#include "components/sessions/core/session_constants.h"
#include "components/sessions/core/session_service_commands.h"
#include "tangent/browser/import/onboarding_sources.h"

namespace tangent::onboarding {
namespace {
using Path = base::FilePath;
using Backend = sessions::CommandStorageBackend;
using Entries = std::vector<user_data_importer::ImportedBookmarkEntry>;
constexpr size_t kMaxBytes = 32 * 1024 * 1024;
constexpr size_t kMaxTabs = 10000;

struct Tabs {
  Entries pinned;
  Entries open;
  Entries essentials;
  std::vector<Collection> spaces;

  void Add(const GURL& url,
           std::u16string title,
           bool pin,
           std::u16string group,
           Collection* space = nullptr,
           bool essential = false) {
    if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
        url.has_password() || url.spec().size() > 16384)
      return;
    auto& entries = essential ? essentials
                    : space   ? space->entries
                    : pin     ? pinned
                              : open;
    auto& item = entries.emplace_back();
    item.url = url;
    item.title =
        title.empty() ? base::UTF8ToUTF16(url.spec()) : std::move(title);
    if (!essential) {
      if (space && !pin)
        item.path.emplace_back(u"Open tabs");
      if (!group.empty())
        item.path.push_back(std::move(group));
    }
  }
};

enum class Status { kOk, kUnreadable, kProtected };

Status Chromium(const Path& profile, Tabs& result) {
  Path newest;
  base::Time stamp;
  bool encrypted = false;
  size_t seen = 0;
  for (bool protected_dir : {false, true}) {
    const auto dir =
        profile.Append(protected_dir ? sessions::kEncryptedSessionsDirectory
                                     : sessions::kSessionsDirectory);
    if (base::IsLink(dir))
      return Status::kUnreadable;
    base::FileEnumerator files(dir, false, base::FileEnumerator::FILES,
                               "Session_*");
    for (auto path = files.Next(); !path.empty(); path = files.Next()) {
      base::Time time;
      if (++seen > 128 || !Backend::TimestampFromPath(path, time))
        return Status::kUnreadable;
      if (newest.empty() || time >= stamp) {
        newest = path;
        stamp = time;
        encrypted = protected_dir;
      }
    }
  }
  if (newest.empty())
    return Status::kOk;
  if (encrypted)
    return Status::kProtected;

  // Initialization prunes older files. Never give the backend a source
  // directory, or mix a previous session into an incomplete current one.
  base::ScopedTempDir scratch;
  std::string bytes;
  if (base::IsLink(newest) ||
      !base::ReadFileToStringWithMaxSize(newest, &bytes, kMaxBytes) ||
      !scratch.CreateUniqueTempDir())
    return Status::kUnreadable;
  const auto copy = scratch.GetPath().Append(sessions::kSessionsDirectory);
  if (!base::CreateDirectory(copy) ||
      !base::WriteFile(copy.Append(newest.BaseName()), bytes))
    return Status::kUnreadable;
  auto backend = base::MakeRefCounted<Backend>(
      base::SingleThreadTaskRunner::GetCurrentDefault(), scratch.GetPath(),
      sessions::CommandStorageManager::SessionType::kSessionRestore, nullptr);
  auto read = backend->ReadLastSessionCommands();
  if (read.status != sessions::CommandStorageReadStatus::kSuccess)
    return Status::kUnreadable;
  std::vector<std::unique_ptr<sessions::SessionWindow>> windows;
  auto active = SessionID::InvalidValue();
  std::string platform;
  std::set<SessionID> discarded;
  auto status = sessions::RestoreSessionFromCommands(
      read.commands, &windows, &active, &platform, &discarded);
  if (status == sessions::SessionReplayResult::kCorruptedCommand)
    return Status::kUnreadable;
  size_t total = 0;
  for (const auto& window : windows) {
    if (window->type != sessions::SessionWindow::TYPE_NORMAL)
      continue;
    std::map<tab_groups::TabGroupId, std::u16string> groups;
    for (const auto& group : window->tab_groups)
      groups.emplace(group->id, group->visual_data.title());
    for (const auto& tab : window->tabs) {
      if (++total > kMaxTabs)
        return Status::kUnreadable;
      if (tab->navigations.empty())
        continue;
      const auto& nav = tab->navigations[tab->normalized_navigation_index()];
      std::u16string name;
      if (tab->group) {
        auto it = groups.find(*tab->group);
        name = it == groups.end() || it->second.empty() ? u"Tab group"
                                                        : it->second;
      }
      result.Add(nav.virtual_url(), nav.title(), tab->pinned, std::move(name));
    }
  }
  return Status::kOk;
}

std::string Field(const base::DictValue& dict, std::string_view key) {
  const auto* str = dict.FindString(key);
  return str ? *str : std::string();
}

bool ReadWindow(const base::DictValue& window,
                bool zen,
                size_t& total,
                Tabs& result) {
  if (window.FindBool("isPrivate").value_or(false))
    return true;
  std::map<std::string, size_t> spaces;
  if (const auto* list = window.FindList("spaces"); zen && list) {
    if (list->size() > 128)
      return false;
    for (const auto& value : *list) {
      auto* space = value.GetIfDict();
      if (!space)
        return false;
      auto id = Field(*space, "uuid");
      auto name = Field(*space, "name");
      if (id.empty() || name.empty() ||
          !spaces.emplace(id, result.spaces.size()).second)
        return false;
      result.spaces.push_back({std::move(name), {}, ArcSpaceStyle{}});
    }
  }
  std::map<std::string, std::string> groups;
  if (const auto* list = window.FindList("groups")) {
    for (const auto& value : *list) {
      if (auto* group = value.GetIfDict())
        groups.emplace(Field(*group, "id"), Field(*group, "name"));
    }
  }
  const auto* tabs = window.FindList("tabs");
  if (!tabs || tabs->size() > kMaxTabs - total)
    return false;
  total += tabs->size();
  for (const auto& value : *tabs) {
    auto* tab = value.GetIfDict();
    if (!tab || tab->FindBool("isPrivate").value_or(false))
      continue;
    auto* entries = tab->FindList("entries");
    if (!entries || entries->empty())
      continue;
    int index =
        tab->FindInt("index").value_or(static_cast<int>(entries->size()));
    if (index < 1 || static_cast<size_t>(index) > entries->size())
      continue;
    auto* current = (*entries)[index - 1].GetIfDict();
    if (!current)
      continue;
    auto group = Field(*tab, "groupId");
    std::string name;
    if (!group.empty()) {
      auto it = groups.find(group);
      name =
          it == groups.end() || it->second.empty() ? "Tab group" : it->second;
    }
    auto space = spaces.find(Field(*tab, "zenWorkspace"));
    result.Add(GURL(Field(*current, "url")),
               base::UTF8ToUTF16(Field(*current, "title")),
               tab->FindBool("pinned").value_or(false), base::UTF8ToUTF16(name),
               space == spaces.end() ? nullptr : &result.spaces[space->second],
               zen && tab->FindBool("zenEssential").value_or(false));
  }
  return true;
}

Status Gecko(const Path& profile, bool zen, Tabs& result) {
  auto file = profile.Append("zen-sessions.jsonlz4");
  bool sidebar = zen && base::PathExists(file);
  if (!sidebar) {
    auto backups = profile.Append("sessionstore-backups");
    if (base::IsLink(backups))
      return Status::kUnreadable;
    file = backups.Append("recovery.jsonlz4");
    if (!base::PathExists(file))
      file = profile.Append("sessionstore.jsonlz4");
    if (!base::PathExists(file))
      return Status::kOk;
  }
  std::string bytes;
  if (base::IsLink(file) ||
      !base::ReadFileToStringWithMaxSize(file, &bytes, kMaxBytes) ||
      bytes.size() <= 12 ||
      !bytes.starts_with(std::string_view("mozLz40\0", 8)))
    return Status::kUnreadable;
  auto data = base::as_byte_span(bytes);
  size_t size = base::U32FromLittleEndian(data.subspan<8, 4>());
  if (!size || size > kMaxBytes)
    return Status::kUnreadable;
  // Leave one byte of headroom to distinguish a truncated decode from success.
  std::string json(size + 1, '\0');
  auto block = data.subspan(12);
  if (compression_decode_buffer(reinterpret_cast<uint8_t*>(json.data()),
                                json.size(), block.data(), block.size(),
                                nullptr, COMPRESSION_LZ4_RAW) != size)
    return Status::kUnreadable;
  json.resize(size);
  auto root = base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
  if (!root)
    return Status::kUnreadable;
  size_t total = 0;
  if (sidebar)
    return ReadWindow(*root, true, total, result) ? Status::kOk
                                                  : Status::kUnreadable;
  auto* windows = root->FindList("windows");
  if (!windows || windows->size() > 128)
    return Status::kUnreadable;
  for (const auto& value : *windows) {
    if (!value.is_dict() || !ReadWindow(value.GetDict(), false, total, result))
      return Status::kUnreadable;
  }
  return Status::kOk;
}
}  // namespace

Preview ReadBrowserPreview(const Source& source) {
  auto preview = ReadCollections(source);
  if (source.browser == "Arc")
    return preview;
  if (source.browser == "Dia") {
    preview.warning +=
        "Dia’s tabs, pins, favorites, folders, groups and spaces can’t be "
        "read. ";
    return preview;
  }
  Tabs tabs;
  auto status = source.browser == "Firefox" || source.browser == "Zen"
                    ? Gecko(source.path, source.browser == "Zen", tabs)
                    : Chromium(source.path, tabs);
  if (status != Status::kOk) {
    preview.warning +=
        source.browser +
        (status == Status::kProtected
             ? " protects its open tabs, pins and groups. They’ll be skipped. "
             : " tabs, pins and groups couldn’t be read. ");
    return preview;
  }
  preview.collections.insert(preview.collections.begin(),
                             std::make_move_iterator(tabs.spaces.begin()),
                             std::make_move_iterator(tabs.spaces.end()));
  if (!tabs.essentials.empty())
    preview.collections.push_back(
        {"Essentials", std::move(tabs.essentials), std::nullopt, true});
  if (!tabs.pinned.empty())
    preview.collections.push_back(
        {"Pinned tabs", std::move(tabs.pinned), std::nullopt});
  if (!tabs.open.empty())
    preview.collections.push_back(
        {"Open tabs", std::move(tabs.open), std::nullopt});
  return preview;
}
}  // namespace tangent::onboarding
