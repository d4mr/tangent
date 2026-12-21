// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORT_KEYCHAIN_H_
#define TANGENT_BROWSER_IMPORT_IMPORT_KEYCHAIN_H_

#include <optional>
#include <string_view>

#include "tangent/browser/import/chromium_secrets.h"

namespace tangent::onboarding {

enum class KeychainStatus {
  kOk,
  // The person pressed Deny, or closed the macOS prompt.
  kDenied,
  kNotFound,
  kError,
};
struct KeychainAnswer {
  KeychainStatus status = KeychainStatus::kError;
  std::optional<SafeStorageKey> key;
};

// Blocking, for as long as macOS shows its prompt. The one place that asks
// for another browser's Keychain item. Call it once per approval, after the
// person chose to import.
KeychainAnswer AskForSafeStorageKey(std::string_view browser);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_IMPORT_KEYCHAIN_H_
