// Copyright 2026 The Tangent Authors
#include <map>
#include <utility>

#include "base/files/file_util.h"
#include "base/strings/cstring_view.h"
#include "base/strings/string_util.h"
#include "sql/statement.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_logins.h"
#include "tangent/browser/import/onboarding_sources.h"

namespace tangent::onboarding {
namespace {
constexpr int64_t kMaxBytes = 256 * 1024 * 1024;
constexpr size_t kMaxLogins = 50000;
constexpr const char* kStores[] = {"Login Data", "Login Data For Account"};

bool ReadStore(const base::FilePath& path,
               const SafeStorageKey& key,
               LoginResult& result,
               DecryptTally& tally) {
  DatabaseCopy copy(sql::Database::Tag{"Passwords"});
  if (!copy.Open(path, kMaxBytes))
    return false;
  auto& db = copy.db();
  static constexpr base::cstring_view kColumns[] = {
      "origin_url",     "signon_realm",        "username_value",
      "password_value", "blacklisted_by_user", "date_created"};
  for (const auto column : kColumns) {
    if (!db.DoesColumnExist("logins", column))
      return false;
  }
  // Notes came later and are optional. Only the plain note of a password has
  // an empty key.
  std::map<int64_t, SecretBytes> notes;
  if (db.DoesColumnExist("password_notes", "value") &&
      db.DoesColumnExist("logins", "id")) {
    sql::Statement rows(db.GetUniqueStatement(
        "SELECT parent_id,value FROM password_notes WHERE key=''"));
    while (rows.is_valid() && rows.Step()) {
      auto note = key.Decrypt(rows.ColumnBlob(1));
      if (note && base::IsStringUTF8(note->view()))
        notes.insert_or_assign(rows.ColumnInt64(0), std::move(*note));
    }
  }
  std::string query =
      "SELECT origin_url,signon_realm,username_value,password_value,"
      "date_created,";
  query += db.DoesColumnExist("logins", "date_password_modified")
               ? "date_password_modified,"
               : "0,";
  query += db.DoesColumnExist("logins", "id") ? "id " : "0 ";
  query += "FROM logins WHERE blacklisted_by_user=0 LIMIT 50001";
  sql::Statement rows(db.GetUniqueStatement(query));
  if (!rows.is_valid())
    return false;
  while (rows.Step()) {
    const auto value = rows.ColumnBlob(3);
    // "Sign in with" entries name a provider and hold no password.
    if (value.empty())
      continue;
    if (result.logins.size() >= kMaxLogins) {
      ++result.skipped;
      continue;
    }
    auto password = key.Decrypt(value);
    if (!password || !base::IsStringUTF8(password->view())) {
      ++tally.failed;
      continue;
    }
    ++tally.opened;
    if (password->empty())
      continue;
    // An Android app is known by its realm. Web entries have a page.
    const std::string realm = rows.ColumnString(1);
    ImportedLogin login;
    login.url = GURL(base::StartsWith(realm, "android://")
                         ? realm
                         : rows.ColumnString(0));
    if (!login.url.is_valid())
      login.url = GURL(realm);
    if (!login.url.is_valid()) {
      ++result.skipped;
      continue;
    }
    login.username = rows.ColumnString(2);
    login.password = std::move(*password);
    const int64_t changed =
        std::max(rows.ColumnInt64(4), rows.ColumnInt64(5));
    login.changed =
        base::Time::FromDeltaSinceWindowsEpoch(base::Microseconds(changed));
    if (auto note = notes.find(rows.ColumnInt64(6)); note != notes.end())
      login.note = std::move(note->second);
    result.logins.push_back(std::move(login));
  }
  return rows.Succeeded();
}
}  // namespace

ImportedLogin::ImportedLogin() = default;
ImportedLogin::ImportedLogin(ImportedLogin&&) = default;
ImportedLogin& ImportedLogin::operator=(ImportedLogin&&) = default;
ImportedLogin::~ImportedLogin() = default;
LoginResult::LoginResult() = default;
LoginResult::LoginResult(LoginStatus status) : status(status) {}
LoginResult::LoginResult(LoginResult&&) = default;
LoginResult& LoginResult::operator=(LoginResult&&) = default;
LoginResult::~LoginResult() = default;

bool HasLoginStore(const Source& source) {
  // Helium turns its password manager off and never fills the file it has.
  if (source.browser == "Helium")
    return false;
  const bool gecko = source.browser == "Firefox" || source.browser == "Zen";
  auto has = [&](const char* name) {
    const auto path = source.path.Append(name);
    return !base::IsLink(path) && base::GetFileSize(path).value_or(0) > 0;
  };
  if (gecko)
    return has("key4.db") && (has("logins.json") || has("logins.db"));
  return has(kStores[0]) || has(kStores[1]);
}

void KeepNewestLogins(std::vector<ImportedLogin>& logins) {
  std::map<std::pair<std::string, std::string>, size_t> seen;
  std::vector<ImportedLogin> kept;
  kept.reserve(logins.size());
  for (auto& login : logins) {
    // The password store knows a site by its origin.
    const std::string site = login.url.SchemeIsHTTPOrHTTPS()
                                 ? login.url.GetWithEmptyPath().spec()
                                 : login.url.spec();
    auto [it, added] =
        seen.try_emplace(std::pair(site, login.username), kept.size());
    if (added)
      kept.push_back(std::move(login));
    else if (login.changed > kept[it->second].changed)
      kept[it->second] = std::move(login);
  }
  logins = std::move(kept);
}

LoginResult ReadChromiumLogins(const Source& source,
                               const SafeStorageKey& key) {
  LoginResult result;
  DecryptTally tally;
  bool found = false;
  bool failed = false;
  for (const char* name : kStores) {
    const auto path = source.path.Append(name);
    if (!base::IsLink(path) && base::GetFileSize(path).value_or(0) == 0)
      continue;
    found = true;
    if (!ReadStore(path, key, result, tally))
      failed = true;
  }
  if (tally.WrongKey())
    return LoginResult(LoginStatus::kWrongKey);
  result.skipped += tally.failed;
  KeepNewestLogins(result.logins);
  if (failed && result.logins.empty())
    return LoginResult(LoginStatus::kUnreadable);
  if (!found || (result.logins.empty() && !result.skipped))
    result.status = LoginStatus::kNone;
  else if (failed)
    result.status = LoginStatus::kUnreadable;
  return result;
}
}  // namespace tangent::onboarding
