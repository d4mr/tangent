// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
#ifndef TANGENT_BROWSER_IMPORT_ONBOARDING_SOURCES_H_
#define TANGENT_BROWSER_IMPORT_ONBOARDING_SOURCES_H_
#include <array>
#include <cstdint>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>
#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "components/history/core/browser/url_row.h"
#include "components/user_data_importer/common/imported_bookmark_entry.h"
#include "net/cookies/canonical_cookie.h"
#include "tangent/browser/import/tangent_import_coordinator.h"

namespace tangent::onboarding {
struct Source {
  std::string browser;
  std::string name;
  base::FilePath path;
  bool history = false;
  bool sessions = false;
  // A password store exists. Nothing has looked inside.
  bool logins = false;
};
// Data the source browser encrypts with its Safe Storage key. The preview
// can say that it is there, not what is in it. After the approval it turns
// into ordinary collections.
enum class Protected { kNo, kTabs, kBookmarks };
struct Collection {
  std::string name;
  std::vector<user_data_importer::ImportedBookmarkEntry> entries;
  std::optional<ArcSpaceStyle> style;
  // Arc's Top Apps, Dia's favorites and Zen's essentials. They belong to the
  // profile, not to a space.
  bool favorite_tiles = false;
  // Has no entries yet. See ReadProtectedFiles.
  Protected locked = Protected::kNo;
};
struct CachedIcon {
  GURL page;
  GURL icon;
  std::vector<uint8_t> png;
};
struct Preview {
  std::vector<Collection> collections;
  std::string warning;
};
struct SafeStorageKeychainSpec {
  std::string service;
  std::string account;
};
enum class CookieReadStatus {
  kOk,
  kNotFound,
  kDatabaseError,
  kKeychainRequired,
  kDecryptFailed,
};
struct CookieReadResult {
  CookieReadResult();
  CookieReadResult(CookieReadResult&&);
  CookieReadResult& operator=(CookieReadResult&&);
  ~CookieReadResult();

  CookieReadStatus status = CookieReadStatus::kOk;
  std::vector<std::unique_ptr<net::CanonicalCookie>> cookies;
  size_t failed_decrypt = 0;
};
// macOS Safe Storage Keychain service/account for Chromium-family browsers.
// Returns nullopt for Gecko browsers (Firefox/Zen), whose cookies.sqlite is
// stored unencrypted on disk.
std::optional<SafeStorageKeychainSpec> SafeStorageKeychainForBrowser(
    std::string_view browser);
// Derives the 16-byte AES-128-CBC key used by Chromium's macOS v10 cookie
// encryption (PBKDF2-HMAC-SHA1, salt "saltysalt", 1003 iterations).
std::optional<std::array<uint8_t, 16>> DeriveChromiumMacCookieKey(
    std::string_view keychain_password);
// Blocking work only. No path supplied by the UI is ever opened.
std::vector<Source> Discover(const base::FilePath& support);
// Bookmarks, and Arc's sidebar. ReadPreviewFiles adds the tabs.
Preview ReadCollections(const Source& source);
std::vector<CachedIcon> ReadCachedIcons(const Source& source,
                                        const std::vector<GURL>& pages);
std::optional<history::URLRows> ReadHistory(const Source& source);
// Reads and (for Chromium-family browsers) decrypts non-expired cookies from
// a private temporary snapshot of the source profile's cookie database.
CookieReadResult ReadCookies(
    const Source& source,
    std::optional<base::span<const uint8_t, 16>> chromium_key);
}  // namespace tangent::onboarding
#endif
