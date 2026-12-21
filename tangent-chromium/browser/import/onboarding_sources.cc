// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
#include "tangent/browser/import/onboarding_sources.h"

#include <algorithm>
#include <array>
#include <map>
#include <set>
#include <utility>

#include "base/containers/span.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "components/history/core/browser/history_backend.h"
#include "crypto/aes_cbc.h"
#include "crypto/hash.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_constants.h"
#include "net/cookies/cookie_partition_key.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "tangent/browser/import/tangent_import_coordinator.h"
#include "third_party/boringssl/src/include/openssl/evp.h"
#include "url/third_party/mozilla/url_parse.h"

namespace tangent::onboarding {
namespace {
using Entry = user_data_importer::ImportedBookmarkEntry;
using Path = base::FilePath;
constexpr int64_t kMaxCookieDbBytes = 128 * 1024 * 1024;
constexpr size_t kMaxImportedCookies = 50000;
constexpr std::array<uint8_t, crypto::aes_cbc::kBlockSize>
    kFixedIvForAes128Cbc = {' ', ' ', ' ', ' ', ' ', ' ', ' ', ' ',
                            ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' '};
// Chromium macOS fallback key when Keychain was unavailable at write time:
// PBKDF2-HMAC-SHA1(1 iteration, key = "", salt = "saltysalt").
constexpr std::array<uint8_t, 16> kChromiumEmptyCookieKey = {
    0xd0, 0xd0, 0xec, 0x9c, 0x7d, 0x77, 0xd4, 0x3a,
    0xc5, 0x41, 0x87, 0xfa, 0x48, 0x18, 0xd1, 0x7f};

bool Regular(const Path& path) {
  return !base::IsLink(path) && base::GetFileSize(path).value_or(0) > 0;
}
Path CookieDbPathForProfile(const Path& profile_path, bool gecko) {
  if (gecko) {
    const Path p = profile_path.Append("cookies.sqlite");
    return Regular(p) ? p : Path();
  }
  const Path direct = profile_path.Append("Cookies");
  if (Regular(direct)) {
    return direct;
  }
  const Path nested = profile_path.Append("Network").Append("Cookies");
  return Regular(nested) ? nested : Path();
}
bool CopySqliteWithSidecars(const Path& db_path,
                            const Path& dest_dir,
                            Path* copied_db_path) {
  if (!Regular(db_path) ||
      base::GetFileSize(db_path).value_or(0) > kMaxCookieDbBytes) {
    return false;
  }
  const Path dest = dest_dir.Append(db_path.BaseName());
  if (!base::CopyFile(db_path, dest)) {
    return false;
  }
  for (const char* suffix : {"-wal", "-shm"}) {
    const Path sidecar(db_path.value() + suffix);
    if (!base::IsLink(sidecar)) {
      const auto size = base::GetFileSize(sidecar);
      if (size.has_value() && *size <= kMaxCookieDbBytes) {
        base::CopyFile(sidecar, Path(dest.value() + suffix));
      }
    }
  }
  *copied_db_path = dest;
  return true;
}
sql::DatabaseOptions SnapshotOptions() {
  // Opened on our private temporary copy so SQLite can recover WAL frames
  // without ever writing to or locking the source browser's database.
  return sql::DatabaseOptions()
      .set_exclusive_locking(false)
      .set_mmap_enabled(false);
}
net::CookieSameSite MapChromiumSameSite(int value) {
  switch (value) {
    case 0:
      return net::CookieSameSite::NO_RESTRICTION;
    case 1:
      return net::CookieSameSite::LAX_MODE;
    case 2:
      return net::CookieSameSite::STRICT_MODE;
    default:
      return net::CookieSameSite::UNSPECIFIED;
  }
}
net::CookieSameSite MapGeckoSameSite(int value) {
  switch (value) {
    case 0:
      return net::CookieSameSite::NO_RESTRICTION;
    case 1:
      return net::CookieSameSite::LAX_MODE;
    case 2:
      return net::CookieSameSite::STRICT_MODE;
    default:
      return net::CookieSameSite::UNSPECIFIED;
  }
}
net::CookiePriority MapChromiumPriority(int value) {
  switch (value) {
    case 0:
      return net::CookiePriority::COOKIE_PRIORITY_LOW;
    case 2:
      return net::CookiePriority::COOKIE_PRIORITY_HIGH;
    default:
      return net::CookiePriority::COOKIE_PRIORITY_MEDIUM;
  }
}
net::CookieSourceScheme MapChromiumSourceScheme(int value, bool is_secure) {
  const int max_val = static_cast<int>(net::CookieSourceScheme::kMaxValue);
  auto scheme = (value >= 0 && value <= max_val)
                    ? static_cast<net::CookieSourceScheme>(value)
                    : net::CookieSourceScheme::kUnset;
  if (is_secure && scheme == net::CookieSourceScheme::kUnset) {
    scheme = net::CookieSourceScheme::kSecure;
  }
  return scheme;
}
net::CookieSourceType MapChromiumSourceType(int value) {
  switch (value) {
    case 1:
      return net::CookieSourceType::kHTTP;
    case 2:
      return net::CookieSourceType::kScript;
    default:
      return net::CookieSourceType::kOther;
  }
}
std::optional<std::string> DecryptChromiumV10(
    base::span<const uint8_t> encrypted,
    base::span<const uint8_t, 16> key,
    std::string_view host_key,
    int db_version) {
  if (encrypted.size() < 3 || encrypted[0] != 'v' || encrypted[1] != '1' ||
      encrypted[2] != '0') {
    return std::nullopt;
  }
  const auto ciphertext = encrypted.subspan(3u);
  if (ciphertext.empty()) {
    return std::string();
  }
  auto plaintext =
      crypto::aes_cbc::Decrypt(key, kFixedIvForAes128Cbc, ciphertext);
  if (!plaintext.has_value()) {
    plaintext = crypto::aes_cbc::Decrypt(kChromiumEmptyCookieKey,
                                         kFixedIvForAes128Cbc, ciphertext);
  }
  if (!plaintext.has_value()) {
    return std::nullopt;
  }
  const auto domain_hash = crypto::hash::Sha256(host_key);
  const bool has_hash_prefix =
      plaintext->size() >= domain_hash.size() &&
      std::equal(domain_hash.begin(), domain_hash.end(), plaintext->begin());
  if (db_version >= 24) {
    if (!has_hash_prefix) {
      return std::nullopt;
    }
    return std::string(
        base::as_string_view(base::span(*plaintext).subspan(domain_hash.size())));
  }
  const size_t offset = has_hash_prefix ? domain_hash.size() : 0;
  return std::string(
      base::as_string_view(base::span(*plaintext).subspan(offset)));
}
void NormalizeCookieTimes(base::Time now,
                          base::Time* creation,
                          base::Time* last_access,
                          base::Time* last_update) {
  if (creation->is_null() || *creation > now) {
    *creation = now;
  }
  if (last_access->is_null() || *last_access < *creation) {
    *last_access = *creation;
  } else if (*last_access > now) {
    *last_access = now;
  }
  if (!last_update->is_null()) {
    if (*last_update < *creation) {
      *last_update = *creation;
    } else if (*last_update > now) {
      *last_update = now;
    }
  }
}
std::string Read(const Path& path, size_t mb) {
  std::string text;
  if (Regular(path) &&
      base::ReadFileToStringWithMaxSize(path, &text, mb * 1024 * 1024))
    return text;
  return {};
}

bool Web(const GURL& url) {
  return url.is_valid() && url.SchemeIsHTTPOrHTTPS() && !url.has_username() &&
         !url.has_password();
}

void Add(Preview& preview, std::string title, std::vector<Entry> entries) {
  if (!entries.empty())
    preview.collections.push_back(
        {std::move(title), std::move(entries), std::nullopt});
}

// SQLite must never open a live source. The shared memory file is a
// transient index, rebuilt from the WAL in our private directory.
bool SnapshotDatabase(const Path& path, base::ScopedTempDir& temp,
                      sql::Database& db) {
  if (!Regular(path) || !temp.CreateUniqueTempDir())
    return false;
  const Path dest = temp.GetPath().Append(path.BaseName());
  for (const char* suffix : {"", "-wal", "-journal"}) {
    const Path src(path.value() + suffix);
    if (base::IsLink(src))
      return false;
    if (*suffix && !base::PathExists(src))
      continue;
    const auto size = base::GetFileSize(src);
    if (!size || *size > 512 * 1024 * 1024 ||
        !base::CopyFile(src, Path(dest.value() + suffix)) ||
        base::GetFileSize(src) != size)
      return false;
  }
  return db.Open(dest);
}

// Firefox exposes a tree of folders and links. Reconstruct paths without
// recursive SQL, bound both depth and nodes, and ignore the Tags subtree.
bool Firefox(const Path& path, Preview& preview) {
  base::ScopedTempDir temp;
  sql::Database db(SnapshotOptions(), sql::Database::Tag{"FirefoxImporter"});
  if (!SnapshotDatabase(path, temp, db))
    return false;
  sql::Statement rows(db.GetUniqueStatement(
      "SELECT b.id,b.parent,b.type,b.title,b.guid,p.url,p.title "
      "FROM moz_bookmarks b LEFT JOIN moz_places p ON p.id=b.fk "
      "WHERE b.type IN (1,2) ORDER BY b.parent,b.position LIMIT 50001"));
  if (!rows.is_valid())
    return false;
  struct Folder {
    int64_t parent;
    std::u16string name;
    std::string guid;
  };
  std::map<int64_t, Folder> folders;
  std::vector<std::pair<int64_t, Entry>> links;
  while (rows.Step()) {
    if (rows.ColumnInt(2) == 2) {
      folders.emplace(rows.ColumnInt64(0),
                      Folder{rows.ColumnInt64(1), rows.ColumnString16(3),
                             rows.ColumnString(4)});
      continue;
    }
    GURL url(rows.ColumnStringView(5));
    if (!Web(url))
      continue;
    Entry entry;
    entry.url = url;
    entry.title = rows.ColumnString16(3);
    if (entry.title.empty())
      entry.title = rows.ColumnString16(6);
    links.emplace_back(rows.ColumnInt64(1), std::move(entry));
  }
  if (!rows.Succeeded())
    return false;
  std::vector<Entry> out;
  for (auto& [id, entry] : links) {
    for (int depth = 0; depth < 32; ++depth) {
      auto it = folders.find(id);
      if (it == folders.end() || it->second.guid == "tags________")
        break;
      if (it->second.guid == "root________") {
        std::ranges::reverse(entry.path);
        out.push_back(std::move(entry));
        break;
      }
      if (!it->second.name.empty())
        entry.path.push_back(it->second.name);
      id = it->second.parent;
    }
  }
  if (folders.size() + links.size() >= 50000)
    preview.warning = "Only the first 50,000 Firefox rows were checked.";
  Add(preview, "Bookmarks", std::move(out));
  return true;
}
}  // namespace

std::vector<Source> Discover(const Path& support) {
  std::vector<Source> out;
  for (const auto& [browser, subdir] :
       {std::pair{"Arc", "Arc/User Data"},
        {"Dia", "Dia/User Data"},
        {"Chrome", "Google/Chrome"},
        {"Firefox", "Firefox/Profiles"},
        {"Brave", "BraveSoftware/Brave-Browser"},
        {"Edge", "Microsoft Edge"},
        {"Vivaldi", "Vivaldi"},
        {"Zen", "zen/Profiles"}}) {
    const Path root = support.Append(subdir);
    const bool gecko = std::string_view(browser) == "Firefox" ||
                       std::string_view(browser) == "Zen";
    const bool arc = std::string_view(browser) == "Arc";
    auto state = base::JSONReader::ReadDict(Read(root.Append("Local State"), 8),
                                            base::JSON_PARSE_RFC);
    const auto* names =
        state ? state->FindDictByDottedPath("profile.info_cache") : nullptr;
    std::set<Path> paths;
    base::FileEnumerator dirs(root, false, base::FileEnumerator::DIRECTORIES);
    for (Path path = dirs.Next(); !path.empty() && paths.size() < 128;
         path = dirs.Next()) {
      auto name = path.BaseName().value();
      if (base::IsLink(path) ||
          (!gecko && name != "Default" && !name.starts_with("Profile ") &&
           !(names && names->contains(name))))
        continue;
      if (gecko && !Regular(path.Append("places.sqlite")))
        continue;
      paths.insert(path);
    }
    if (arc && paths.empty() &&
        Regular(root.DirName().Append("StorableSidebar.json")))
      paths.insert(root.Append("Default"));
    for (const auto& path : paths) {
      const auto dir = path.BaseName().value();
      std::string label = dir;
      if (names) {
        const auto* profile = names->FindDict(dir);
        if (profile && profile->FindString("name"))
          label = *profile->FindString("name");
      }
      if (gecko && dir.contains('.'))
        label = dir.substr(dir.find('.') + 1);
      if (!base::IsStringUTF8(label) || label.empty())
        label = "Default";
      out.push_back(
          {browser, label, path,
           Regular(path.Append(gecko ? "places.sqlite" : "History")),
           !CookieDbPathForProfile(path, gecko).empty()});
    }
  }
  return out;
}

Preview ReadCollections(const Source& source) {
  Preview result;
  const auto& path = source.path;
  if (source.browser == "Firefox" || source.browser == "Zen") {
    if (!Firefox(path.Append("places.sqlite"), result))
      result.warning = source.browser + " bookmarks couldn’t be read. ";
    return result;
  }
  if (source.browser == "Arc") {
    const auto sidebar =
        path.DirName().DirName().Append("StorableSidebar.json");
    auto arc =
        ParseArcSidebarSpacesJson(Read(sidebar, 32), path.BaseName().value());
    if (arc.spaces.empty() && arc.favorites.empty())
      result.warning = "No readable Arc sidebar for this profile. ";
    for (auto& space : arc.spaces) {
      for (auto& tab : space.open_entries) {
        tab.path.insert(tab.path.begin(), u"Open tabs");
        space.saved_entries.push_back(std::move(tab));
      }
      result.collections.push_back({std::move(space.title),
                                    std::move(space.saved_entries),
                                    std::move(space.style)});
    }
    if (!arc.favorites.empty()) {
      // Keep Arc's traversal order in Tangent's flat, profile-wide grid.
      for (auto& entry : arc.favorites)
        entry.path.clear();
      result.collections.push_back({"Favorites", std::move(arc.favorites),
                                    std::nullopt, /*favorite_tiles=*/true});
    }
  }
  for (const char* name : {"Bookmarks", "AccountBookmarks"}) {
    const auto bookmarks = path.Append(name);
    if (!Regular(bookmarks)) {
      if (Regular(path.Append(std::string("Encrypted") + name + "2")))
        result.warning += "Protected bookmarks couldn’t be read. ";
      continue;
    }
    bool valid = false;
    auto entries = ParseChromiumBookmarksJson(Read(bookmarks, 32), &valid);
    if (!valid)
      result.warning += "A bookmarks file couldn’t be read. ";
    Add(result, std::string_view(name) == "Bookmarks" ? "Bookmarks"
                                                      : "Account bookmarks",
        std::move(entries));
  }
  return result;
}

std::vector<CachedIcon> ReadCachedIcons(const Source& source,
                                        const std::vector<GURL>& pages) {
  // Chromium browsers can hold an exclusive lock on Favicons while running.
  // Query a private, short-lived snapshot. Never acquire a write lock or
  // copy the source's history, and never mix icons across source profiles.
  const auto path = source.path.Append("Favicons");
  base::ScopedTempDir temp;
  sql::Database db(SnapshotOptions(), sql::Database::Tag{"History"});
  if (pages.empty() || !SnapshotDatabase(path, temp, db))
    return {};
  // A saved URL often differs from the URL that populated the source
  // cache. Use the indexed page_url range for just this origin, preferring
  // the exact page and then a high-resolution bitmap.
  sql::Statement lookup(db.GetUniqueStatement(
      "SELECT f.url,b.image_data FROM icon_mapping m "
      "JOIN favicons f ON f.id=m.icon_id "
      "JOIN favicon_bitmaps b ON b.icon_id=m.icon_id "
      "WHERE m.page_url>=? AND m.page_url<? AND b.width BETWEEN 1 AND 256 "
      "AND b.height BETWEEN 1 AND 256 AND length(b.image_data) BETWEEN 1 AND 262144 "
      "ORDER BY (m.page_url=?) DESC,b.width DESC,b.last_updated DESC LIMIT 1"));
  if (!lookup.is_valid()) {
    return {};
  }
  std::vector<CachedIcon> result;
  size_t bytes = 0;
  for (const GURL& page : pages) {
    if (!Web(page)) {
      continue;
    }
    const std::string prefix = page.GetWithEmptyPath().spec();
    if (!prefix.ends_with('/')) {
      continue;
    }
    std::string upper = prefix;
    upper.back() = '0';  // Exclusive upper bound for a prefix ending in '/'.
    lookup.Reset(true);
    lookup.BindString(0, prefix);
    lookup.BindString(1, upper);
    lookup.BindString(2, page.spec());
    if (!lookup.Step()) {
      continue;
    }
    GURL icon(lookup.ColumnStringView(0));
    if (Web(icon)) {
      auto png = lookup.ColumnBlobAsVector(1);
      bytes += png.size();
      if (bytes > 8 * 1024 * 1024) {
        break;
      }
      result.push_back({page, std::move(icon), std::move(png)});
    }
  }
  return result;
}

std::optional<history::URLRows> ReadHistory(const Source& source) {
  const bool gecko = source.browser == "Firefox" || source.browser == "Zen";
  auto path = source.path.Append(gecko ? "places.sqlite" : "History");
  base::ScopedTempDir temp;
  sql::Database db(SnapshotOptions(), sql::Database::Tag{"History"});
  if (!SnapshotDatabase(path, temp, db))
    return std::nullopt;
  sql::Statement rows(
      gecko ? db.GetUniqueStatement(
                  "SELECT url,title,visit_count,typed,last_visit_date FROM "
                  "moz_places WHERE hidden=0 AND last_visit_date>0 ORDER BY "
                  "last_visit_date DESC LIMIT 5000")
            : db.GetUniqueStatement(
                  "SELECT url,title,visit_count,typed_count,last_visit_time "
                  "FROM urls WHERE hidden=0 AND last_visit_time>0 ORDER BY "
                  "last_visit_time DESC LIMIT 5000"));
  if (!rows.is_valid())
    return std::nullopt;
  // AddPagesWithDetails discards expired rows. Keep them out of the
  // submission count as well.
  const auto now = base::Time::Now();
  const auto cutoff =
      now - base::Days(history::HistoryBackend::kExpireDaysThreshold);
  history::URLRows history;
  while (rows.Step()) {
    GURL url(rows.ColumnStringView(0));
    if (!Web(url))
      continue;
    const auto delta = base::Microseconds(rows.ColumnInt64(4));
    const auto time = gecko ? base::Time::UnixEpoch() + delta
                            : base::Time::FromDeltaSinceWindowsEpoch(delta);
    if (time > now || time < cutoff)
      continue;
    auto& row = history.emplace_back(url);
    row.set_title(rows.ColumnString16(1));
    row.set_visit_count(std::clamp(rows.ColumnInt(2), 1, 1000000));
    row.set_typed_count(std::clamp(rows.ColumnInt(3), 0, row.visit_count()));
    row.set_last_visit(time);
  }
  if (!rows.Succeeded())
    return std::nullopt;
  return history;
}

CookieReadResult::CookieReadResult() = default;
CookieReadResult::CookieReadResult(CookieReadResult&&) = default;
CookieReadResult& CookieReadResult::operator=(CookieReadResult&&) = default;
CookieReadResult::~CookieReadResult() = default;

std::optional<SafeStorageKeychainSpec> SafeStorageKeychainForBrowser(
    std::string_view browser) {
  if (browser == "Arc") {
    return SafeStorageKeychainSpec{"Arc Safe Storage", "Arc"};
  }
  if (browser == "Chrome") {
    return SafeStorageKeychainSpec{"Chrome Safe Storage", "Chrome"};
  }
  if (browser == "Dia") {
    return SafeStorageKeychainSpec{"Dia Safe Storage", "Dia"};
  }
  if (browser == "Brave") {
    return SafeStorageKeychainSpec{"Brave Safe Storage", "Brave"};
  }
  if (browser == "Edge") {
    return SafeStorageKeychainSpec{"Microsoft Edge Safe Storage",
                                   "Microsoft Edge"};
  }
  if (browser == "Vivaldi") {
    return SafeStorageKeychainSpec{"Vivaldi Safe Storage", "Vivaldi"};
  }
  return std::nullopt;
}

std::optional<std::array<uint8_t, 16>> DeriveChromiumMacCookieKey(
    std::string_view keychain_password) {
  if (keychain_password.empty()) {
    return std::nullopt;
  }
  static constexpr uint8_t kSalt[] = {'s', 'a', 'l', 't', 'y',
                                      's', 'a', 'l', 't'};
  static constexpr unsigned kIterations = 1003;
  std::array<uint8_t, 16> key{};
  if (PKCS5_PBKDF2_HMAC_SHA1(
          keychain_password.data(), keychain_password.size(), kSalt,
          sizeof(kSalt), kIterations, key.size(), key.data()) != 1) {
    return std::nullopt;
  }
  return key;
}

namespace {

CookieReadResult ReadGeckoCookies(sql::Database& db) {
  CookieReadResult result;
  if (!db.DoesTableExist("moz_cookies")) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }
  const bool has_origin_attrs =
      db.DoesColumnExist("moz_cookies", "originAttributes");
  const bool has_samesite = db.DoesColumnExist("moz_cookies", "sameSite");
  const bool has_creation = db.DoesColumnExist("moz_cookies", "creationTime");
  const bool has_last_access =
      db.DoesColumnExist("moz_cookies", "lastAccessed");

  std::string query =
      "SELECT name, value, host, path, expiry, isSecure, isHttpOnly, ";
  query += has_samesite ? "sameSite, " : "3, ";
  query += has_creation ? "creationTime, " : "0, ";
  query += has_last_access ? "lastAccessed " : "0 ";
  query += "FROM moz_cookies ";
  if (has_origin_attrs) {
    query += "WHERE originAttributes = '' ";
  }
  if (has_last_access) {
    query += "ORDER BY lastAccessed DESC ";
  }
  query += "LIMIT " + base::NumberToString(kMaxImportedCookies);

  sql::Statement stmt(db.GetUniqueStatement(query));
  if (!stmt.is_valid()) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }

  const base::Time now = base::Time::Now();
  while (stmt.Step()) {
    std::string name = stmt.ColumnString(0);
    std::string value = stmt.ColumnString(1);
    std::string host = stmt.ColumnString(2);
    std::string path = stmt.ColumnString(3);
    if (name.empty() || host.empty()) {
      continue;
    }
    if (path.empty()) {
      path = "/";
    }
    const int64_t raw_expiry = stmt.ColumnInt64(4);
    base::Time expiration;
    if (raw_expiry > 0) {
      // Modern Firefox stores expiry in seconds; guard against millisecond
      // timestamps if a Gecko fork uses ms.
      expiration = raw_expiry > 100000000000LL
                       ? base::Time::FromMillisecondsSinceUnixEpoch(raw_expiry)
                       : base::Time::FromSecondsSinceUnixEpoch(raw_expiry);
      if (expiration <= now) {
        continue;
      }
    }
    const bool is_secure = stmt.ColumnInt(5) != 0;
    const bool is_httponly = stmt.ColumnInt(6) != 0;
    const net::CookieSameSite same_site = MapGeckoSameSite(stmt.ColumnInt(7));
    const int64_t raw_creation = stmt.ColumnInt64(8);
    const int64_t raw_last_access = stmt.ColumnInt64(9);

    base::Time creation =
        raw_creation > 0
            ? base::Time::UnixEpoch() + base::Microseconds(raw_creation)
            : now;
    base::Time last_access =
        raw_last_access > 0
            ? base::Time::UnixEpoch() + base::Microseconds(raw_last_access)
            : creation;
    base::Time last_update = creation;
    NormalizeCookieTimes(now, &creation, &last_access, &last_update);

    auto cookie = net::CanonicalCookie::FromStorage(
        std::move(name), std::move(value), std::move(host), std::move(path),
        creation, expiration, last_access, last_update, is_secure, is_httponly,
        same_site, net::CookiePriority::COOKIE_PRIORITY_MEDIUM,
        /*partition_key=*/std::nullopt,
        is_secure ? net::CookieSourceScheme::kSecure
                  : net::CookieSourceScheme::kNonSecure,
        url::PORT_UNSPECIFIED, net::CookieSourceType::kOther,
        net::CanonicalCookieFromStorageCallSite::kSqlitePersistentCookieStore);
    if (cookie) {
      result.cookies.push_back(std::move(cookie));
    }
  }
  if (!stmt.Succeeded()) {
    result.status = CookieReadStatus::kDatabaseError;
  }
  return result;
}

CookieReadResult ReadChromiumCookies(
    sql::Database& db,
    std::optional<base::span<const uint8_t, 16>> chromium_key) {
  CookieReadResult result;
  if (!db.DoesTableExist("cookies")) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }

  int db_version = 0;
  if (db.DoesTableExist("meta")) {
    sql::Statement ver_stmt(
        db.GetUniqueStatement("SELECT value FROM meta WHERE key = 'version'"));
    if (ver_stmt.is_valid() && ver_stmt.Step()) {
      base::StringToInt(ver_stmt.ColumnStringView(0), &db_version);
    }
  }

  const bool has_top_frame =
      db.DoesColumnExist("cookies", "top_frame_site_key");
  const bool has_source_scheme =
      db.DoesColumnExist("cookies", "source_scheme");
  const bool has_source_port = db.DoesColumnExist("cookies", "source_port");
  const bool has_last_update =
      db.DoesColumnExist("cookies", "last_update_utc");
  const bool has_source_type = db.DoesColumnExist("cookies", "source_type");
  const bool has_cross_site =
      db.DoesColumnExist("cookies", "has_cross_site_ancestor");
  const bool has_samesite = db.DoesColumnExist("cookies", "samesite");
  const bool has_priority = db.DoesColumnExist("cookies", "priority");
  const bool has_has_expires = db.DoesColumnExist("cookies", "has_expires");

  std::string query =
      "SELECT creation_utc, host_key, name, value, path, expires_utc, "
      "is_secure, is_httponly, last_access_utc, encrypted_value, ";
  query += has_has_expires ? "has_expires, " : "1, ";
  query += has_priority ? "priority, " : "1, ";
  query += has_samesite ? "samesite, " : "-1, ";
  query += has_top_frame ? "top_frame_site_key, " : "'', ";
  query += has_source_scheme ? "source_scheme, " : "0, ";
  query += has_source_port ? "source_port, " : "-1, ";
  query += has_last_update ? "last_update_utc, " : "0, ";
  query += has_source_type ? "source_type, " : "0, ";
  query += has_cross_site ? "has_cross_site_ancestor " : "0 ";
  query += "FROM cookies ORDER BY last_access_utc DESC LIMIT " +
           base::NumberToString(kMaxImportedCookies);

  sql::Statement stmt(db.GetUniqueStatement(query));
  if (!stmt.is_valid()) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }

  const base::Time now = base::Time::Now();
  bool saw_encrypted_without_key = false;
  while (stmt.Step()) {
    const int64_t raw_creation = stmt.ColumnInt64(0);
    std::string host_key = stmt.ColumnString(1);
    std::string name = stmt.ColumnString(2);
    std::string value = stmt.ColumnString(3);
    std::string path = stmt.ColumnString(4);
    const int64_t raw_expires = stmt.ColumnInt64(5);
    const bool is_secure = stmt.ColumnBool(6);
    const bool is_httponly = stmt.ColumnBool(7);
    const int64_t raw_last_access = stmt.ColumnInt64(8);
    const std::vector<uint8_t> encrypted_blob = stmt.ColumnBlobAsVector(9);
    const bool has_expires = stmt.ColumnBool(10);
    const int raw_priority = stmt.ColumnInt(11);
    const int raw_samesite = stmt.ColumnInt(12);
    const std::string top_frame_site_key = stmt.ColumnString(13);
    const int raw_source_scheme = stmt.ColumnInt(14);
    const int raw_source_port = stmt.ColumnInt(15);
    const int64_t raw_last_update = stmt.ColumnInt64(16);
    const int raw_source_type = stmt.ColumnInt(17);
    const bool has_cross_site_ancestor = stmt.ColumnBool(18);

    if (name.empty() || host_key.empty()) {
      continue;
    }
    if (path.empty()) {
      path = "/";
    }

    base::Time expiration;
    if (has_expires && raw_expires > 0) {
      expiration = base::Time::FromDeltaSinceWindowsEpoch(
          base::Microseconds(raw_expires));
      if (expiration <= now) {
        continue;
      }
    }

    if (!encrypted_blob.empty()) {
      if (!value.empty()) {
        // Malformed row with both plaintext and encrypted values.
        continue;
      }
      if (!chromium_key.has_value()) {
        saw_encrypted_without_key = true;
        continue;
      }
      auto decrypted = DecryptChromiumV10(encrypted_blob, *chromium_key,
                                          host_key, db_version);
      if (!decrypted.has_value()) {
        ++result.failed_decrypt;
        continue;
      }
      value = std::move(*decrypted);
    }

    std::optional<net::CookiePartitionKey> partition_key;
    if (!top_frame_site_key.empty()) {
      auto parsed_pk = net::CookiePartitionKey::FromStorage(
          top_frame_site_key, has_cross_site_ancestor);
      if (!parsed_pk.has_value()) {
        continue;
      }
      partition_key = std::move(*parsed_pk);
    }

    base::Time creation =
        raw_creation > 0 ? base::Time::FromDeltaSinceWindowsEpoch(
                               base::Microseconds(raw_creation))
                         : now;
    base::Time last_access =
        raw_last_access > 0 ? base::Time::FromDeltaSinceWindowsEpoch(
                                  base::Microseconds(raw_last_access))
                            : creation;
    base::Time last_update =
        raw_last_update > 0 ? base::Time::FromDeltaSinceWindowsEpoch(
                                  base::Microseconds(raw_last_update))
                            : base::Time();
    NormalizeCookieTimes(now, &creation, &last_access, &last_update);

    const int source_port =
        (raw_source_port >= -1 && raw_source_port <= 65535)
            ? raw_source_port
            : url::PORT_UNSPECIFIED;

    auto cookie = net::CanonicalCookie::FromStorage(
        std::move(name), std::move(value), std::move(host_key), std::move(path),
        creation, expiration, last_access, last_update, is_secure, is_httponly,
        MapChromiumSameSite(raw_samesite), MapChromiumPriority(raw_priority),
        std::move(partition_key),
        MapChromiumSourceScheme(raw_source_scheme, is_secure), source_port,
        MapChromiumSourceType(raw_source_type),
        net::CanonicalCookieFromStorageCallSite::kSqlitePersistentCookieStore);
    if (cookie) {
      result.cookies.push_back(std::move(cookie));
    }
  }
  if (!stmt.Succeeded()) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }
  if (result.cookies.empty()) {
    if (saw_encrypted_without_key) {
      result.status = CookieReadStatus::kKeychainRequired;
    } else if (result.failed_decrypt > 0) {
      result.status = CookieReadStatus::kDecryptFailed;
    }
  }
  return result;
}

}  // namespace

CookieReadResult ReadCookies(
    const Source& source,
    std::optional<base::span<const uint8_t, 16>> chromium_key) {
  CookieReadResult result;
  const bool gecko = source.browser == "Firefox" || source.browser == "Zen";
  const Path db_path = CookieDbPathForProfile(source.path, gecko);
  if (db_path.empty()) {
    result.status = CookieReadStatus::kNotFound;
    return result;
  }
  base::ScopedTempDir temp;
  Path copy;
  if (!temp.CreateUniqueTempDir() ||
      !CopySqliteWithSidecars(db_path, temp.GetPath(), &copy)) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }
  sql::Database db(SnapshotOptions(), sql::Database::Tag{"Cookie"});
  if (!db.Open(copy)) {
    result.status = CookieReadStatus::kDatabaseError;
    return result;
  }
  return gecko ? ReadGeckoCookies(db) : ReadChromiumCookies(db, chromium_key);
}
}  // namespace tangent::onboarding
