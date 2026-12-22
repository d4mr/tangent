// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_TEST_PROFILE_H_
#define TANGENT_BROWSER_IMPORT_TEST_PROFILE_H_

#include <map>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_path.h"
#include "base/files/scoped_temp_dir.h"
#include "base/memory/scoped_refptr.h"
#include "base/process/process.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/onboarding_tabs.h"

namespace os_crypt_async {
class Encryptor;
}

// Profiles of other browsers with made-up content. Wherever Chromium has a
// writer of its own, that one writes the file, so a reader is never tested
// against its own idea of the format.
namespace tangent::import_test {

// What the fake Keychain holds for the source browser.
inline constexpr char kSafeStoragePassword[] = "made-up safe storage password";
inline constexpr char kPrimaryPassword[] = "made-up primary password";

// Files written ahead of time by SQLCipher and by Mozilla's NSS. See the
// scripts beside them.
base::FilePath TestData(std::string_view name);
void CopyTestData(std::string_view name, const base::FilePath& to);

// Every file below a folder with its content. Two equal results mean that
// nothing was written, added or removed.
std::map<std::string, std::string> Contents(const base::FilePath& dir);

// Encrypts like a browser whose Keychain item has this password.
scoped_refptr<os_crypt_async::Encryptor> EncryptorFor(
    std::string_view password = kSafeStoragePassword);

struct Login {
  std::string site;
  std::u16string username;
  std::u16string password;
  int changed = 1;
  std::u16string note;
};
void WriteLogins(const base::FilePath& path,
                 const std::vector<Login>& logins,
                 std::string_view password = kSafeStoragePassword);

struct Tab {
  std::string url;
  std::u16string title;
  bool pinned = false;
  std::u16string group;
  bool closed = false;
  // Tabs of one number share a window.
  int window = 0;
  // What Helium adds to a pinned tab: which pin it is and where it belongs.
  std::string pin_id;
  std::string pin_url;
};
// Returns the file. Its folder depends on whether it is encrypted. Vivaldi
// gives groups other command numbers than Chromium.
base::FilePath WriteSession(const base::FilePath& profile,
                            const std::vector<Tab>& tabs,
                            bool encrypted,
                            bool vivaldi = false);

struct Cookie {
  std::string host;
  std::string name;
  std::string value;
  // Until it expires. Negative: it already has.
  int days = 30;
};
void WriteCookies(const base::FilePath& profile,
                  const std::vector<Cookie>& cookies,
                  std::string_view password = kSafeStoragePassword);

// Another process that holds the database for itself, as the source browser
// does while it runs.
class DatabaseLock {
 public:
  explicit DatabaseLock(const base::FilePath& path);
  ~DatabaseLock();

 private:
  base::ScopedTempDir dir_;
  base::Process process_;
};

std::string BookmarksJson(const std::vector<Tab>& links);
void WriteEncryptedBookmarks(const base::FilePath& path,
                             const std::string& json);

// Both halves of each read, the first one on a background thread as in the
// product. That half must not make session ids, which belong to the main one.
onboarding::Preview ReadBrowserPreview(const onboarding::Source& source);
onboarding::ProtectedResult ReadProtected(const onboarding::Source& source,
                                          onboarding::Protected what,
                                          const onboarding::SafeStorageKey& key);

// Firefox's and Zen's container for JSON.
std::string MozLz4(std::string_view json);
// The bookmarks and cookies of Firefox and Zen.
void WriteGeckoStores(const base::FilePath& profile,
                      const std::vector<Tab>& bookmarks,
                      const std::vector<Cookie>& cookies);

}  // namespace tangent::import_test

#endif  // TANGENT_BROWSER_IMPORT_TEST_PROFILE_H_
