// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_
#define TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_

#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/no_destructor.h"

namespace tangent {

struct Boost {
  std::string origin;
  std::string css;
  std::string js;
  bool enabled = true;
};

// Process-global registry of Boosts, persisted OUTSIDE any profile (boosts are
// explicit per-origin, not per-profile) in User Data/TangentBoosts.json.
// Mirrors SpaceRegistry: NoDestructor singleton, synchronous JSON load on
// construction and Save() on every mutation.
class BoostRegistry {
 public:
  static BoostRegistry* GetInstance();

  BoostRegistry(const BoostRegistry&) = delete;
  BoostRegistry& operator=(const BoostRegistry&) = delete;

  const std::vector<Boost>& boosts() const { return boosts_; }

  // Returns the boost for `origin`, or nullptr when none exists. The pointer is
  // valid until the next mutation.
  const Boost* FindByOrigin(const std::string& origin) const;

  // Upserts the boost for `origin` (creates it, or replaces css/js/enabled on an
  // existing one) and persists immediately.
  void SetBoost(const std::string& origin,
                const std::string& css,
                const std::string& js,
                bool enabled);

  // Flips the enabled flag of an existing boost and persists. No-op when the
  // origin has no boost.
  void SetEnabled(const std::string& origin, bool enabled);

  // Removes the boost for `origin` (if any) and persists. No-op when the origin
  // has no boost. The persisted CSS/JS is dropped; an already-injected <style>
  // clears on the next document load.
  void RemoveBoost(const std::string& origin);

 private:
  BoostRegistry();
  ~BoostRegistry() = delete;  // NoDestructor singleton.

  friend class base::NoDestructor<BoostRegistry>;

  void Load();
  void Save();
  base::FilePath StoragePath() const;

  std::vector<Boost> boosts_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_BOOSTS_BOOST_REGISTRY_H_
