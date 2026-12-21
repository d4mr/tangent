// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/import_keychain.h"

#import <Foundation/Foundation.h>
#import <Security/Security.h>

#include <utility>

#include "base/apple/bridging.h"
#include "base/apple/foundation_util.h"
#include "base/apple/scoped_cftyperef.h"
#include "base/strings/sys_string_conversions.h"
#include "base/types/expected.h"
#include "crypto/apple/keychain_v2.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/secret_bytes.h"

namespace tangent::onboarding {
namespace {
base::expected<SecretBytes, OSStatus> FindPassword(
    const SafeStorageKeychainSpec& spec) {
  auto& keychain = crypto::apple::KeychainV2::GetInstance();
  auto found = keychain.FindGenericPassword(spec.service, spec.account);
  if (found.has_value())
    return SecretBytes(std::move(*found));
  if (found.error() != errSecItemNotFound)
    return base::unexpected(found.error());
  // Some browsers store the item under another account name. Nothing was
  // found and nobody was asked so far, so this is still the first prompt.
  NSDictionary* query = @{
    base::apple::CFToNSPtrCast(kSecClass) :
        base::apple::CFToNSPtrCast(kSecClassGenericPassword),
    base::apple::CFToNSPtrCast(kSecAttrService) :
        base::SysUTF8ToNSString(spec.service),
    base::apple::CFToNSPtrCast(kSecMatchLimit) :
        base::apple::CFToNSPtrCast(kSecMatchLimitOne),
    base::apple::CFToNSPtrCast(kSecReturnData) : @YES,
  };
  base::apple::ScopedCFTypeRef<CFTypeRef> result;
  const OSStatus status = keychain.ItemCopyMatching(
      base::apple::NSToCFPtrCast(query), result.InitializeInto());
  if (status != errSecSuccess)
    return base::unexpected(status);
  CFDataRef data = base::apple::CFCast<CFDataRef>(result.get());
  if (!data)
    return base::unexpected(errSecItemNotFound);
  return SecretBytes(base::apple::CFDataToSpan(data));
}
}  // namespace

KeychainAnswer AskForSafeStorageKey(std::string_view browser) {
  KeychainAnswer answer;
  const auto spec = SafeStorageKeychainForBrowser(browser);
  if (!spec)
    return answer;
  const auto password = FindPassword(*spec);
  if (password.has_value()) {
    answer.key = SafeStorageKey::FromPassword(password->view());
    answer.status = answer.key ? KeychainStatus::kOk : KeychainStatus::kError;
    return answer;
  }
  switch (password.error()) {
    case errSecUserCanceled:
    case errSecAuthFailed:
    case errSecInteractionNotAllowed:
      answer.status = KeychainStatus::kDenied;
      break;
    case errSecItemNotFound:
      answer.status = KeychainStatus::kNotFound;
      break;
    default:
      answer.status = KeychainStatus::kError;
  }
  return answer;
}
}  // namespace tangent::onboarding
