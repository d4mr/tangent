// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_
#define TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/no_destructor.h"
#include "url/gurl.h"

namespace tangent {

// True only when a page mutation for `boost_origin` belongs on `page_url`.
// Kept browser-free so wrong-tab reload/reinjection routing is unit-testable.
bool BoostOriginMatchesUrl(std::string_view boost_origin, const GURL& page_url);

struct Boost {
  // Explicit durable identity scope (authority LAW 1). Profile directory
  // basename is unique inside this process's User Data domain.
  std::string profile_key;
  std::string origin;
  std::string css;
  std::string js;
  bool enabled = true;
};

enum class BoostMutationStatus {
  kUnchanged,
  kCommitted,
  kFailed,
};

// Receipt for the persistence effect at the sole Boost mutation gateway.
// kCommitted means the complete post-mutation vector reached durable storage;
// kFailed means the exact pre-mutation vector was restored in memory.
struct BoostMutationReceipt {
  BoostMutationStatus status = BoostMutationStatus::kUnchanged;
  std::string error;

  bool succeeded() const { return status != BoostMutationStatus::kFailed; }
};

// Process-global persistence adapter for profile-scoped Boost authorities,
// stored in User Data/TangentBoosts.json. Every lookup and mutation carries
// `(profile_key, origin)` at ingress; the singleton is an I/O owner, not a
// process-global identity scope.
class BoostRegistry {
 public:
  using WriteCallback =
      base::RepeatingCallback<bool(const base::FilePath&, std::string_view)>;

  static BoostRegistry* GetInstance();
  static std::unique_ptr<BoostRegistry> CreateForTesting(
      base::FilePath storage_path,
      WriteCallback write_callback);

  BoostRegistry(const BoostRegistry&) = delete;
  BoostRegistry& operator=(const BoostRegistry&) = delete;
  // Public so CreateForTesting() can return normal unique ownership. The
  // production NoDestructor singleton still intentionally never destroys it.
  ~BoostRegistry();

  const std::vector<Boost>& boosts() const { return boosts_; }
  std::vector<Boost> BoostsForProfile(const std::string& profile_key) const;

  // Returns the boost for `(profile_key, origin)`, or nullptr when none exists.
  // The pointer is valid until the next mutation.
  const Boost* FindByOrigin(const std::string& profile_key,
                            const std::string& origin) const;

  // Upserts the boost for `origin` (creates it, or replaces css/js/enabled on
  // an existing one) and persists immediately.
  BoostMutationReceipt SetBoost(const std::string& profile_key,
                                const std::string& origin,
                                const std::string& css,
                                const std::string& js,
                                bool enabled);

  // Flips the enabled flag of an existing boost and persists. No-op when the
  // origin has no boost.
  BoostMutationReceipt SetEnabled(const std::string& profile_key,
                                  const std::string& origin,
                                  bool enabled);

  // Removes the boost for `origin` (if any) and persists. No-op when the origin
  // has no boost. The persisted CSS/JS is dropped; an already-injected <style>
  // clears on the next document load.
  BoostMutationReceipt RemoveBoost(const std::string& profile_key,
                                   const std::string& origin);

 private:
  BoostRegistry();
  BoostRegistry(base::FilePath storage_path, WriteCallback write_callback);

  friend class base::NoDestructor<BoostRegistry>;

  void Load();
  bool Save(std::string* error);
  base::FilePath StoragePath() const;

  std::vector<Boost> boosts_;
  base::FilePath storage_path_for_testing_;
  WriteCallback write_callback_for_testing_;
  // An existing object whose complete durable truth could not be established
  // is not an empty registry. This covers I/O, size, JSON, schema, row, and
  // duplicate-key rejection. Mutations fail closed for this process so no
  // partial or invented vector can replace it.
  bool durable_authority_unestablished_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_
