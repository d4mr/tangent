// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
#define TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_

#include <memory>
#include <vector>

#include "tangent/browser/import/onboarding_sources.h"

namespace tangent::onboarding {
class SafeStorageKey;
struct ChromiumSession;

// Blocking. Everything of a source profile that can be read without a key:
// spaces first, then bookmarks and favorites. What the source encrypts is
// listed as a protected collection without entries.
struct PreviewFiles {
  explicit PreviewFiles(Source source);
  PreviewFiles(PreviewFiles&&);
  PreviewFiles& operator=(PreviewFiles&&);
  ~PreviewFiles();

  Source source;
  Preview preview;
  // Read, but not replayed yet.
  std::unique_ptr<ChromiumSession> session;
};
PreviewFiles ReadPreviewFiles(const Source& source);
// The second half, on the main thread. It only works in memory.
Preview FinishPreview(PreviewFiles files);

enum class ProtectedStatus { kOk, kNone, kUnreadable, kWrongKey };
struct ProtectedResult {
  ProtectedResult();
  explicit ProtectedResult(ProtectedStatus status);
  ProtectedResult(ProtectedResult&&);
  ProtectedResult& operator=(ProtectedResult&&);
  ~ProtectedResult();

  ProtectedStatus status = ProtectedStatus::kOk;
  std::vector<Collection> collections;
  // Read, but not replayed yet.
  std::unique_ptr<ChromiumSession> session;
};
// Blocking. What a protected collection stands for, read with the key the
// person approved. A wrong key never yields entries.
ProtectedResult ReadProtectedFiles(const Source& source,
                                   Protected what,
                                   const SafeStorageKey& key);
// The second half, on the main thread. It only works in memory.
ProtectedResult FinishProtected(const Source& source, ProtectedResult files);
}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
