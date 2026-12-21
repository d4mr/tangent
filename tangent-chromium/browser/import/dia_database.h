// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_DIA_DATABASE_H_
#define TANGENT_BROWSER_IMPORT_DIA_DATABASE_H_

#include <cstdint>
#include <optional>
#include <string_view>
#include <vector>

#include "base/containers/span.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/secret_bytes.h"

namespace tangent::onboarding {
class SafeStorageKey;

// Dia's sidebar, <profile>/tabs.db: windows, tabs, groups, pins, favorites
// and spaces in one SQLCipher 4 database per profile.
enum class DiaStatus {
  kOk,
  kMissing,
  // Nothing opened. Either the key belongs to something else or the file
  // isn't in the format we know. It can't be told apart, and neither ever
  // yields tabs, because every page is authenticated.
  kWrongKeyOrFormat,
  // The first page opened, so the key is right, but the rest is damaged or
  // has another layout than we know.
  kDamaged,
};

struct DiaResult {
  DiaResult();
  DiaResult(DiaResult&&);
  DiaResult& operator=(DiaResult&&);
  ~DiaResult();

  DiaStatus status = DiaStatus::kOk;
  // Spaces first, then the profile's favorites.
  std::vector<Collection> collections;
};

bool HasDiaSidebar(const Source& source);
// Blocking. The decrypted pages exist in memory only.
DiaResult ReadDiaSidebar(const Source& source, const SafeStorageKey& key);

// The whole decrypted file, ready for SQLite, or nullopt with the reason.
std::optional<SecretBytes> DecryptSqlCipher(const DatabaseBytes& file,
                                            base::span<const uint8_t, 32> key,
                                            DiaStatus& status);
SecretBytes DeriveDiaKey(const SafeStorageKey& key, std::string_view folder);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_DIA_DATABASE_H_
