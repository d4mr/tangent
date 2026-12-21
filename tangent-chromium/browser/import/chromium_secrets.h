// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_CHROMIUM_SECRETS_H_
#define TANGENT_BROWSER_IMPORT_CHROMIUM_SECRETS_H_

#include <array>
#include <cstdint>
#include <optional>
#include <string_view>
#include <vector>

#include "base/containers/span.h"
#include "tangent/browser/import/secret_bytes.h"

namespace tangent::onboarding {

// The key one browser protects its files with, derived from its Safe Storage
// item. One approval gives one of these. It opens cookies, passwords,
// protected sessions and bookmarks, and is the root of Dia's own keys.
class SafeStorageKey {
 public:
  static constexpr size_t kSize = 16;

  static std::optional<SafeStorageKey> FromPassword(std::string_view password);
  SafeStorageKey(SafeStorageKey&&) = default;
  SafeStorageKey& operator=(SafeStorageKey&&) = default;
  ~SafeStorageKey();

  base::span<const uint8_t, kSize> bytes() const;
  // For handing one approval to a worker. The copy is wiped like this one.
  SafeStorageKey Clone() const;

  // Opens a "v10" value. AES-CBC has no authentication, so another key gives
  // garbage once in about 256 values. Callers check what they get.
  std::optional<SecretBytes> Decrypt(base::span<const uint8_t> value) const;

 private:
  explicit SafeStorageKey(SecretBytes key);
  SecretBytes key_;
};

// Counts what opened and what didn't. A real store has a few stale rows, a
// wrong key opens nearly none, and the few it does open are garbage.
struct DecryptTally {
  size_t opened = 0;
  size_t failed = 0;
  bool WrongKey() const { return failed && failed >= opened; }
};

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_CHROMIUM_SECRETS_H_
