// Copyright 2026 The Tangent Authors
//
// The session files of Chromium browsers, components/sessions/core. The file
// framing is read here and the commands are replayed by Chromium. Its own
// file reader deletes older sessions next to the one it opens, and needs an
// encryptor that leaves its key in memory.
#include <algorithm>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/json/json_reader.h"
#include "base/numerics/byte_conversions.h"
#include "base/pickle.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "components/sessions/core/command_storage_backend.h"
#include "components/sessions/core/session_command.h"
#include "components/sessions/core/session_constants.h"
#include "components/sessions/core/session_service_commands.h"
#include "components/sessions/core/session_types.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_tabs.h"

namespace tangent::onboarding {
namespace {
using Bytes = base::span<const uint8_t>;
using Command = sessions::SessionCommand;
using Commands = std::vector<std::unique_ptr<Command>>;
constexpr int64_t kMaxBytes = 128 * 1024 * 1024;
constexpr uint32_t kSignature = 0x53534e53;  // "SNSS"
constexpr uint32_t kPlainVersion = 3;
constexpr uint32_t kProtectedVersion = 5;
constexpr uint8_t kMarker = 255;
constexpr uint8_t kVivaldiTabData = 21;
constexpr uint8_t kVivaldiWindowData = 22;
// Chromium's command for data about a tab under a name of its own. Helium
// says there which pin a tab shows. Replay fills SessionTab::extra_data.
constexpr uint8_t kTabExtraData = 33;
constexpr char kHeliumPinId[] = "helium.pinned_tab_id";
constexpr char kHeliumPinUrl[] = "helium.pinned_tab_url";

struct SessionFile {
  base::FilePath path;
  base::Time time;
  bool protected_dir;
};

// Replay gives up at the first command it doesn't know, and other browsers
// add their own. These are the ones that say which tabs there are.
bool Needed(uint8_t id) {
  static constexpr uint8_t kNeeded[] = {0, 2,  5,  6,  7,  8,  9,
                                        11, 12, 16, 17, 24, 25, 27};
  return std::ranges::find(kNeeded, id) != std::end(kNeeded);
}
// Vivaldi inserted two commands of its own at 21, which moved later ones
// (session_service_commands.cc in its published source).
int FromVivaldi(uint8_t id) {
  if (id <= 20)
    return id;
  switch (id) {
    case 26:
      return 24;
    case 27:
      return 25;
    case 29:
      return 27;
    default:
      return -1;
  }
}

void ReadVivaldiData(const Command& command, ChromiumSession& out) {
  auto iter = command.ContentsAsPickle();
  int id = 0;
  std::string json;
  if (!iter.ReadInt(&id) || !iter.ReadString(&json))
    return;
  const auto data = base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
  if (!data)
    return;
  auto text = [&](const char* key) {
    const auto* value = data->FindString(key);
    return value ? *value : std::string();
  };
  if (command.id() == kVivaldiTabData) {
    VivaldiTab tab{text("group"), text("fixedGroupTitle"), {}};
    if (const auto workspace = data->FindDouble("workspaceId"))
      tab.workspace = base::NumberToString(*workspace);
    out.tabs.insert_or_assign(id, std::move(tab));
  } else if (const auto* names = data->FindDict("groupTitles")) {
    for (const auto [stack, name] : *names) {
      if (name.is_string())
        out.stack_names[stack] = name.GetString();
    }
  }
}

std::map<std::string, std::string> VivaldiWorkspaces(
    const base::FilePath& profile) {
  std::map<std::string, std::string> names;
  const auto text =
      ReadSourceFile(profile.Append("Preferences"), 64 * 1024 * 1024);
  const auto prefs =
      text ? base::JSONReader::ReadDict(*text, base::JSON_PARSE_RFC)
           : std::nullopt;
  const auto* list =
      prefs ? prefs->FindListByDottedPath("vivaldi.workspaces.list") : nullptr;
  for (size_t i = 0; list && i < list->size() && i < 128; ++i) {
    const auto* item = (*list)[i].GetIfDict();
    const auto id = item ? item->FindDouble("id") : std::nullopt;
    const auto* name = item ? item->FindString("name") : nullptr;
    if (id && name)
      names[base::NumberToString(*id)] = *name;
  }
  return names;
}

// Helium and Brave save a tab of a container as
// "containers+<id>:https://example.com/".
GURL WithoutContainer(const GURL& url) {
  return url.scheme().starts_with("containers+")
             ? GURL(url.spec().substr(url.scheme().size() + 1))
             : url;
}

std::string ExtraData(const sessions::SessionTab& tab, const char* key) {
  const auto it = tab.extra_data.find(key);
  return it == tab.extra_data.end() ? std::string() : it->second;
}

// Helium shows its pins in every window. The title of a pinned page can come
// from any of them, and from before the tab moved on to another page.
std::map<std::string, std::u16string> HeliumPinTitles(
    const std::vector<std::unique_ptr<sessions::SessionWindow>>& windows) {
  std::map<std::string, std::u16string> out;
  for (const auto& window : windows) {
    for (const auto& tab : window->tabs) {
      const std::string pin = ExtraData(*tab, kHeliumPinId);
      if (pin.empty())
        continue;
      const GURL pinned(ExtraData(*tab, kHeliumPinUrl));
      for (const auto& nav : tab->navigations) {
        if (!nav.title().empty() &&
            WithoutContainer(nav.virtual_url()) == pinned)
          out[pin] = nav.title();
      }
    }
  }
  return out;
}

struct Read {
  TabStatus status = TabStatus::kOk;
  // Written once the whole state is in the file. Without it the browser
  // stopped halfway, and itself uses the previous file.
  bool marker = false;
  // A session file in a format from after this code was written.
  bool newer = false;
  Commands commands;
};

Read ReadCommands(const SessionFile& file, const SafeStorageKey* key) {
  Read out;
  const auto text = ReadSourceFile(file.path, kMaxBytes);
  Bytes data = text ? base::as_byte_span(*text) : Bytes();
  if (data.size() < 8 ||
      base::U32FromLittleEndian(data.first<4>()) != kSignature) {
    out.status = TabStatus::kUnreadable;
    return out;
  }
  const uint32_t version = base::U32FromLittleEndian(data.subspan<4, 4>());
  data = data.subspan<8>();
  const bool encrypted = version == kProtectedVersion;
  if (!encrypted && version != kPlainVersion) {
    out.newer = version > kProtectedVersion;
    out.status = TabStatus::kUnreadable;
    return out;
  }
  if (encrypted && !key) {
    out.status = TabStatus::kProtected;
    return out;
  }
  DecryptTally tally;
  // The browser may be appending. An incomplete last command is ignored.
  while (data.size() >= (encrypted ? 4u : 2u)) {
    const size_t size = encrypted
                            ? base::U32FromLittleEndian(data.take_first<4>())
                            : base::U16FromLittleEndian(data.take_first<2>());
    if (size > data.size())
      break;
    Bytes value = data.take_first(size);
    SecretBytes plain;
    if (encrypted) {
      auto opened = key->Decrypt(value);
      if (!opened || opened->empty()) {
        // One early failure decides it. Later ones are damage.
        if (++tally.failed > 16 || !tally.opened)
          break;
        continue;
      }
      ++tally.opened;
      plain = std::move(*opened);
      value = plain.span();
    }
    if (value.empty() || value.size() - 1 > Command::kMaxContentSize) {
      out.status = TabStatus::kUnreadable;
      break;
    }
    if (value[0] == kMarker) {
      out.marker = true;
      continue;
    }
    auto command = std::make_unique<Command>(
        value[0], static_cast<Command::size_type>(value.size() - 1));
    command->contents().copy_from(value.subspan<1>());
    out.commands.push_back(std::move(command));
  }
  if (tally.WrongKey())
    out.status = TabStatus::kWrongKey;
  return out;
}

std::unique_ptr<Command> WithId(std::unique_ptr<Command> from, uint8_t id) {
  if (from->id() == id)
    return from;
  auto to = std::make_unique<Command>(
      id, static_cast<Command::size_type>(from->contents().size()));
  to->contents().copy_from(from->contents());
  return to;
}
}  // namespace

ImportedTabs::ImportedTabs() {
  loose.style.emplace();
  favorites.name = "Favorites";
  favorites.favorite_tiles = true;
}
ImportedTabs::ImportedTabs(ImportedTabs&&) = default;
ImportedTabs& ImportedTabs::operator=(ImportedTabs&&) = default;
ImportedTabs::~ImportedTabs() = default;

ChromiumSession::ChromiumSession() = default;
ChromiumSession::ChromiumSession(ChromiumSession&&) = default;
ChromiumSession& ChromiumSession::operator=(ChromiumSession&&) = default;
ChromiumSession::~ChromiumSession() = default;

bool ImportedTabs::Add(Collection& where,
                       const GURL& url,
                       std::u16string title,
                       std::vector<std::u16string> path) {
  static constexpr size_t kMaxTabs = 10000;
  if (total >= kMaxTabs)
    return false;
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
      url.has_password() || url.spec().size() > 16384)
    return true;
  ++total;
  auto& entry = where.entries.emplace_back();
  entry.url = url;
  entry.title =
      title.empty() ? base::UTF8ToUTF16(url.spec()) : std::move(title);
  entry.path = std::move(path);
  return true;
}

ChromiumSession ReadChromiumSession(const base::FilePath& profile,
                                    std::string_view browser,
                                    const SafeStorageKey* key) {
  const bool vivaldi = browser == "Vivaldi";
  ChromiumSession out;
  std::vector<SessionFile> files;
  for (bool protected_dir : {false, true}) {
    const auto dir =
        profile.Append(protected_dir ? sessions::kEncryptedSessionsDirectory
                                     : sessions::kSessionsDirectory);
    if (base::IsLink(dir)) {
      out.status = TabStatus::kUnreadable;
      return out;
    }
    base::FileEnumerator list(dir, false, base::FileEnumerator::FILES,
                              "Session_*");
    for (auto path = list.Next(); !path.empty() && files.size() < 1024;
         path = list.Next()) {
      base::Time time;
      if (sessions::CommandStorageBackend::TimestampFromPath(path, time))
        files.push_back({path, time, protected_dir});
    }
  }
  std::ranges::sort(files, [](const auto& a, const auto& b) {
    return a.time != b.time ? a.time > b.time
                            : a.protected_dir > b.protected_dir;
  });
  Read read;
  read.status = TabStatus::kNone;
  bool saw_protected = false;
  for (size_t i = 0; i < files.size() && i < 8; ++i) {
    // Once a browser writes protected sessions, an older plain one is out of
    // date, whatever happens to the newer file.
    if (saw_protected && !files[i].protected_dir)
      break;
    saw_protected |= files[i].protected_dir;
    auto next = ReadCommands(files[i], key);
    if (next.status == TabStatus::kProtected ||
        next.status == TabStatus::kWrongKey || next.newer) {
      out.status = next.status;
      return out;
    }
    if (read.status == TabStatus::kNone || next.marker)
      read = std::move(next);
    if (read.marker)
      break;
  }
  if (read.status != TabStatus::kOk) {
    out.status = read.status;
    return out;
  }
  if (!read.marker) {
    out.status = TabStatus::kUnreadable;
    return out;
  }

  for (auto& command : read.commands) {
    if (vivaldi && (command->id() == kVivaldiTabData ||
                    command->id() == kVivaldiWindowData)) {
      ReadVivaldiData(*command, out);
      continue;
    }
    const int id = vivaldi ? FromVivaldi(command->id()) : command->id();
    if (id >= 0 && (Needed(static_cast<uint8_t>(id)) ||
                    (browser == "Helium" && id == kTabExtraData)))
      out.commands.push_back(
          WithId(std::move(command), static_cast<uint8_t>(id)));
  }
  if (vivaldi)
    out.workspace_names = VivaldiWorkspaces(profile);
  return out;
}

ImportedTabs ReplayChromiumSession(ChromiumSession session) {
  ImportedTabs out;
  out.status = session.status;
  if (out.status != TabStatus::kOk)
    return out;
  std::vector<std::unique_ptr<sessions::SessionWindow>> windows;
  auto active = SessionID::InvalidValue();
  std::string platform;
  std::set<SessionID> discarded;
  if (sessions::RestoreSessionFromCommands(session.commands, &windows, &active,
                                           &platform, &discarded) ==
      sessions::SessionReplayResult::kCorruptedCommand) {
    out.status = TabStatus::kUnreadable;
    return out;
  }

  std::map<std::string, size_t> workspaces;
  struct Found {
    size_t space;  // 0 is no space, otherwise its position plus one.
    GURL url;
    std::u16string title;
    std::vector<std::u16string> path;
  };
  std::vector<Found> found;
  std::set<std::string> pins;
  const auto pin_titles = HeliumPinTitles(windows);
  for (const auto& window : windows) {
    // Installed web apps, pop-ups and developer tools are windows too.
    if (window->type != sessions::SessionWindow::TYPE_NORMAL)
      continue;
    std::map<tab_groups::TabGroupId, std::u16string> groups;
    for (const auto& group : window->tab_groups)
      groups.emplace(group->id, group->visual_data.title());
    for (const auto& tab : window->tabs) {
      if (tab->navigations.empty())
        continue;
      const auto& nav = tab->navigations[tab->normalized_navigation_index()];
      GURL url = WithoutContainer(nav.virtual_url());
      std::u16string title = nav.title();
      // Each pin is one saved tab, at the address it was pinned with, wherever
      // its page has gone since.
      const std::string pin =
          tab->pinned ? ExtraData(*tab, kHeliumPinId) : std::string();
      if (!pin.empty()) {
        if (!pins.insert(pin).second)
          continue;
        const GURL pinned(ExtraData(*tab, kHeliumPinUrl));
        if (pinned.is_valid() && pinned != url) {
          url = pinned;
          const auto known = pin_titles.find(pin);
          title = known == pin_titles.end() ? std::u16string() : known->second;
        }
      }
      std::u16string group;
      if (tab->group) {
        const auto it = groups.find(*tab->group);
        group = it == groups.end() || it->second.empty() ? kUnnamedGroup
                                                         : it->second;
      }
      size_t space = 0;
      if (const auto it = session.tabs.find(tab->tab_id.id());
          it != session.tabs.end()) {
        const auto& data = it->second;
        if (!data.stack.empty() && group.empty()) {
          const auto name = session.stack_names.find(data.stack);
          group = base::UTF8ToUTF16(
              name != session.stack_names.end() && !name->second.empty()
                  ? name->second
                  : data.stack_name);
          if (group.empty())
            group = kUnnamedGroup;
        }
        if (!data.workspace.empty()) {
          auto [at, added] =
              workspaces.try_emplace(data.workspace, out.spaces.size());
          if (added) {
            const auto name = session.workspace_names.find(data.workspace);
            out.spaces.push_back(
                {name != session.workspace_names.end() && !name->second.empty()
                     ? name->second
                     : "Workspace " +
                           base::NumberToString(out.spaces.size() + 1),
                 {},
                 ArcSpaceStyle{}});
          }
          space = at->second + 1;
        }
      }
      std::vector<std::u16string> path;
      if (!group.empty())
        path.push_back(std::move(group));
      else if (!tab->pinned)
        path.emplace_back(kOpenTabsFolder);
      found.push_back(
          {space, std::move(url), std::move(title), std::move(path)});
    }
  }
  for (auto& tab : found) {
    if (!out.Add(tab.space ? out.spaces[tab.space - 1] : out.loose, tab.url,
                 std::move(tab.title), std::move(tab.path)))
      break;
  }
  return out;
}
}  // namespace tangent::onboarding
