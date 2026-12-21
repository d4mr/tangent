// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
#define TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_

#include <vector>

#include "tangent/browser/import/onboarding_sources.h"

namespace tangent::onboarding {
class SafeStorageKey;

// Blocking. Everything of a source profile that can be read without a key:
// spaces first, then bookmarks and favorites. What the source encrypts is
// listed as a protected collection without entries.
Preview ReadBrowserPreview(const Source& source);

enum class ProtectedStatus { kOk, kNone, kUnreadable, kWrongKey };
struct ProtectedResult {
  ProtectedResult();
  explicit ProtectedResult(ProtectedStatus status);
  ProtectedResult(ProtectedResult&&);
  ProtectedResult& operator=(ProtectedResult&&);
  ~ProtectedResult();

  ProtectedStatus status = ProtectedStatus::kOk;
  std::vector<Collection> collections;
};
// Blocking. What a protected collection stands for, read with the key the
// person approved. A wrong key never yields entries.
ProtectedResult ReadProtected(const Source& source,
                              Protected what,
                              const SafeStorageKey& key);
}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
