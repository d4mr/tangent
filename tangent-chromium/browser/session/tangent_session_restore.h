// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_
#define TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_

#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "base/uuid.h"
#include "tangent/browser/session/tangent_workspace.pb.h"

class Browser;
class Profile;

namespace tangent {

// LEGACY — part of the frozen custom session stack scheduled for deletion;
// see the marker on TangentWorkspaceModel (tangent_workspace_model.h) and
// docs/tab-model.md §"Persistence and restore". Restore's replacement is
// Chromium SessionService restoring tagged hidden space hosts. Do not extend.

// Read-only migration hint from an older Tangent workspace generation. It is
// consumed by the SavedTabGroup bridge after the DataTypeStore becomes Ready;
// it is never installed as runtime state.
struct SavedTabMigrationRecord {
  std::string profile_key;
  base::Uuid space_id;
  base::Uuid group_id;
  base::Uuid saved_id;
  base::Uuid tab_id;
  std::optional<bool> unloaded_favorite;
};

// Authoritative session cutover and restore coordinator. The predicate is
// false for legacy/shadow snapshots, so Chromium remains the recovery path
// until a complete shadow round-trip has been verified. Once authoritative,
// regular Tangent browsers restore exclusively from the Tangent snapshot.
class TangentSessionRestoreCoordinator {
public:
  static TangentSessionRestoreCoordinator *GetInstance();

  bool OwnsRegularSession(Profile *profile);
  bool HasRestoredProfile(Profile *profile);

  using SpaceHostResolver =
      base::RepeatingCallback<Browser *(const std::string &, Profile *)>;

  // Restores a profile once, directly into the permanent Browser belonging to
  // each snapshot space. Authoritative restore never constructs an
  // intermediate live tab collection in a viewport or parking Browser.
  bool RestoreProfileIntoSpaceHosts(Profile *profile,
                                    SpaceHostResolver resolve_host);

  std::vector<SavedTabMigrationRecord>
  SavedTabMigrationRecords(const std::string &profile_key);

private:
  friend class base::NoDestructor<TangentSessionRestoreCoordinator>;

  TangentSessionRestoreCoordinator();
  ~TangentSessionRestoreCoordinator();

  void EnsureLoaded();

  bool loaded_ = false;
  bool cutover_active_ = false;
  std::optional<proto::WorkspaceSnapshot> migration_snapshot_;
  std::optional<proto::WorkspaceSnapshot> snapshot_;
  std::set<std::string> restored_profiles_;

  SEQUENCE_CHECKER(sequence_checker_);
};

bool OwnsRegularSession(Profile *profile);
bool HasRestoredTangentProfile(Profile *profile);
bool RestoreTangentProfileIntoSpaceHosts(
    Profile *profile,
    TangentSessionRestoreCoordinator::SpaceHostResolver resolve_host);

} // namespace tangent

#endif // TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_
