// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_
#define TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_

#include <cstddef>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "url/gurl.h"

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

// Blocking. The session is read into memory. Nothing is copied to a file, so
// a decrypted one never reaches the disk. `key` may be null.
ImportedTabs ReadChromiumTabs(const base::FilePath& profile,
                              bool vivaldi,
                              const SafeStorageKey* key);
ImportedTabs ReadGeckoTabs(const base::FilePath& profile, bool zen);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_IMPORTED_TABS_H_
