// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_
#define TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_

#include <cstddef>
#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_path.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "url/gurl.h"

namespace sessions {
class SessionCommand;
}

namespace tangent::onboarding {
class SafeStorageKey;

enum class TabStatus {
  kOk,
  kNone,
  kUnreadable,
  // Needs the Safe Storage key.
  kProtected,
  kWrongKey,
};

// The tabs of one source profile as links to save. No history, form data or
// other state of a page is kept.
struct ImportedTabs {
  ImportedTabs();
  ImportedTabs(ImportedTabs&&);
  ImportedTabs& operator=(ImportedTabs&&);
  ~ImportedTabs();

  // Adds a web link and ignores everything else. False at the limit.
  bool Add(Collection& where,
           const GURL& url,
           std::u16string title,
           std::vector<std::u16string> path);

  TabStatus status = TabStatus::kOk;
  // Tabs outside any space. They get a space named after the profile, laid out
  // with pins at the top, a folder per group, then "Open tabs".
  Collection loose;
  std::vector<Collection> spaces;
  Collection favorites;
  size_t total = 0;
};

inline constexpr char16_t kOpenTabsFolder[] = u"Open tabs";
inline constexpr char16_t kUnnamedGroup[] = u"Tab group";

// What Vivaldi adds about one tab.
struct VivaldiTab {
  std::string stack;
  std::string stack_name;
  std::string workspace;
};

// A session file as Chromium's commands.
struct ChromiumSession {
  ChromiumSession();
  ChromiumSession(ChromiumSession&&);
  ChromiumSession& operator=(ChromiumSession&&);
  ~ChromiumSession();

  TabStatus status = TabStatus::kOk;
  std::vector<std::unique_ptr<sessions::SessionCommand>> commands;
  // Vivaldi only: by tab, by stack and by workspace.
  std::map<int, VivaldiTab> tabs;
  std::map<std::string, std::string> stack_names;
  std::map<std::string, std::string> workspace_names;
};

// Blocking. The session is read into memory. Nothing is copied to a file, so
// a decrypted one never reaches the disk. `key` may be null.
ChromiumSession ReadChromiumSession(const base::FilePath& profile,
                                    std::string_view browser,
                                    const SafeStorageKey* key);
// Main thread only. Chromium's replay makes session ids, and the last one is
// kept in a preference.
ImportedTabs ReplayChromiumSession(ChromiumSession session);
ImportedTabs ReadGeckoTabs(const base::FilePath& profile, bool zen);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_
