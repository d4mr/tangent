// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
#define TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_

#include <array>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/memory/raw_ptr.h"
#include "base/no_destructor.h"
#include "chrome/browser/profiles/profile_manager_observer.h"

class Profile;
class ProfileManager;
class ScopedProfileKeepAlive;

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
//
// Profile lifetime: with DestroyProfileOnBrowserClose (default-on for macOS)
// Chromium destroys a Profile when its last browser window closes — but a
// profile that BACKS A SPACE must stay loaded (its KeyedServices feed
// ActiveSpaceProfile / saved tabs / favicons even while it has zero windows,
// e.g. between the new-profile ceremony window closing and the space's hidden
// home browser existing). The registry therefore owns one
// ScopedProfileKeepAlive per referenced profile: acquired when a referenced
// profile is (or becomes) loaded, released when no space references it, when
// the user permanently deletes the profile, or at ProfileManager teardown.
class SpaceRegistry : public ProfileManagerObserver {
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

  // ProfileManagerObserver — keeps profile_keep_alives_ in sync with which
  // referenced profiles are actually loaded, and implements the
  // profile-deletion rebind (docs/cross-profile-spaces.md rule 4): spaces
  // bound to a permanently-deleted profile re-bind to the default profile
  // with their tab partitions reset.
  void OnProfileAdded(Profile* profile) override;
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override;
  void OnProfileManagerDestroying() override;

  // How the registry tells the UI layer that spaces changed OUTSIDE a GPUI
  // event (today: the profile-deletion rebind). Installed by
  // TangentBrowserView at startup (avoids a spaces/ -> ui/views dependency,
  // same shape as SpaceTabRegistry::SetWindowSpaceResolver); invoked from a
  // posted task so it never runs mid profile-teardown notification.
  using ChangedExternallyCallback = void (*)();
  static void SetChangedExternallyCallback(ChangedExternallyCallback callback);

 private:
  SpaceRegistry();
  // NoDestructor singleton: never runs (kept defined — a deleted destructor
  // cannot override CheckedObserver's virtual one).
  ~SpaceRegistry() override;

  friend class base::NoDestructor<SpaceRegistry>;

  void Load();
  void Save();
  base::FilePath StoragePath() const;

  // Re-derives the keep-alive set from spaces_: acquires for every referenced
  // profile currently loaded, releases for keys no space references. Lazily
  // registers the ProfileManager observation on first use (GetInstance can
  // run before/without a ProfileManager, e.g. unit tests).
  void UpdateProfileKeepAlives();

  std::vector<Space> spaces_;
  std::array<uint8_t, 16> active_space_id_{};

  // profile_key (user-data-dir basename) -> keep-alive pinning that profile
  // while at least one space references it. See the class comment.
  std::map<std::string, std::unique_ptr<ScopedProfileKeepAlive>>
      profile_keep_alives_;
  // The manager this registry observes (null until the lazy registration in
  // UpdateProfileKeepAlives). Kept explicitly so OnProfileManagerDestroying
  // can unregister from the SAME object even if g_browser_process has already
  // dropped its pointer mid-teardown (the observer list CHECKs emptiness on
  // destruction).
  raw_ptr<ProfileManager> observed_profile_manager_ = nullptr;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
