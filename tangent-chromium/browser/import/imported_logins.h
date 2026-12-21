// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORTED_LOGINS_H_
#define TANGENT_BROWSER_IMPORT_IMPORTED_LOGINS_H_

#include <cstddef>
#include <string>
#include <string_view>
#include <vector>

#include "base/time/time.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/secret_bytes.h"
#include "url/gurl.h"

namespace tangent::onboarding {
struct Source;

struct ImportedLogin {
  ImportedLogin();
  ImportedLogin(ImportedLogin&&);
  ImportedLogin& operator=(ImportedLogin&&);
  ~ImportedLogin();

  GURL url;
  std::string username;
  SecretBytes password;
  SecretBytes note;
  base::Time changed;
};

enum class LoginStatus {
  kOk,
  // No store, or one without a single saved password.
  kNone,
  kUnreadable,
  kWrongKey,
  // Firefox and Zen only. The profile has a primary password, and the one
  // given (if any) isn't it.
  kPrimaryPassword,
};

struct LoginResult {
  LoginResult();
  explicit LoginResult(LoginStatus status);
  LoginResult(LoginResult&&);
  LoginResult& operator=(LoginResult&&);
  ~LoginResult();

  LoginStatus status = LoginStatus::kOk;
  std::vector<ImportedLogin> logins;
  // Saved entries that couldn't be opened. Never says which.
  size_t skipped = 0;
};

// Whether the profile has a password store at all. Looks at file names only,
// so it says nothing about how many passwords there are.
bool HasLoginStore(const Source& source);

// Blocking. Both work on private copies.
LoginResult ReadChromiumLogins(const Source& source, const SafeStorageKey& key);
LoginResult ReadGeckoLogins(const Source& source,
                            std::string_view primary_password);

// One entry per site and username. The most recently changed one stays.
void KeepNewestLogins(std::vector<ImportedLogin>& logins);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_IMPORTED_LOGINS_H_
