// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
#define TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_

#include <array>
#include <optional>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/no_destructor.h"

class Profile;

namespace tangent {

// A space (workspace): a named set of tabs pinned to exactly one Chrome
// profile. Profiles give full isolation (storage, cookies, extensions) and
// per-profile Chrome sync — which is how multi-profile cross-device sync
// works without any custom backend.
struct Space {
  Space();
  ~Space();
  Space(const Space&);
  Space& operator=(const Space&);

  std::array<uint8_t, 16> id{};
  std::string name;
  std::string icon;
  // Profile directory basename (e.g. "Default", "Profile 1").
  std::string profile_key;
  // Lowercase UUID of the backing components/saved_tab_groups SavedTabGroup
  // (the space's persistent, synced "saved tabs" membership). Empty until the
  // group is created for the space.
  std::string saved_group_guid;
  // Per-space theme (persisted). `theme_colors` holds up to 4 "#rrggbb" seed
  // strings (empty = default dark), `theme_grain` is 0..1, `theme_appearance`
  // is 0 (dark) or 1 (light).
  std::vector<std::string> theme_colors;
  double theme_grain = 0.0;
  int theme_appearance = 0;
};

// Process-global registry of spaces, persisted OUTSIDE any profile (spaces
// span profiles) in User Data/TangentSpaces.json.
//
// Scope note: this owns the space model + profile mapping. The window
// orchestration for cross-profile space switching (activating a Browser of
// the target profile in place) lives with the browser view, not here.
class SpaceRegistry {
 public:
  static SpaceRegistry* GetInstance();

  SpaceRegistry(const SpaceRegistry&) = delete;
  SpaceRegistry& operator=(const SpaceRegistry&) = delete;

  const std::vector<Space>& spaces() const { return spaces_; }
  std::optional<Space> FindSpace(const std::string& id_string) const;

  const std::array<uint8_t, 16>& active_space_id() const {
    return active_space_id_;
  }
  void SetActiveSpace(const std::string& id_string);

  // Re-pin a space to a different profile. The caller is responsible for
  // window orchestration afterwards.
  void SetSpaceProfile(const std::string& id_string,
                       const std::string& profile_key);

  // Space management mutators (context menu). Each persists immediately.
  void RenameSpace(const std::string& id_string, const std::string& name);
  void SetSpaceIcon(const std::string& id_string, const std::string& icon);
  void SetSpaceSavedGroup(const std::string& id_string,
                          const std::string& saved_group_guid);
  // Replaces a space's persisted theme (interim alt-click affordance / future
  // picker). `colors` are "#rrggbb" seed strings.
  void SetSpaceTheme(const std::string& id_string,
                     const std::vector<std::string>& colors,
                     double grain,
                     int appearance);
  // Removes the space from the registry (the underlying profile and its
  // SavedTabGroup are left intact). If the removed space was active, the first
  // remaining space becomes active; returns the new active id string (empty if
  // none remain).
  std::string RemoveSpace(const std::string& id_string);
  // Reorders `id_string` to sit at `new_index` in the rail.
  void MoveSpace(const std::string& id_string, size_t new_index);

  // Canonical lowercase-UUID string for a space id (for callers that hold a
  // Space/active-id and need the string form used across the FFI + handlers).
  static std::string IdToString(const std::array<uint8_t, 16>& id);

  // Creates a default space pinned to `profile` when the registry is empty
  // (first run).
  void EnsureDefaultSpace(Profile* profile);

  // Appends a new space pinned to `profile_key`; returns it (reference valid
  // until the next mutation).
  const Space& AddSpace(const std::string& name,
                        const std::string& icon,
                        const std::string& profile_key,
                        bool set_active);

 private:
  SpaceRegistry();
  ~SpaceRegistry() = delete;  // NoDestructor singleton.

  friend class base::NoDestructor<SpaceRegistry>;

  void Load();
  void Save();
  base::FilePath StoragePath() const;

  std::vector<Space> spaces_;
  std::array<uint8_t, 16> active_space_id_{};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
