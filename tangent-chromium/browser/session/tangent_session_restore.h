// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_
#define TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_

#include <optional>
#include <set>
#include <string>

#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "tangent/browser/session/tangent_workspace.pb.h"

class Browser;
class Profile;

namespace tangent {

// Authoritative session cutover and restore coordinator. The predicate is
// false for legacy/shadow snapshots, so Chromium remains the recovery path
// until a complete shadow round-trip has been verified. Once authoritative,
// regular Tangent browsers restore exclusively from the Tangent snapshot.
class TangentSessionRestoreCoordinator {
 public:
  static TangentSessionRestoreCoordinator* GetInstance();

  bool OwnsRegularSession(Profile* profile);

  // Restores all tabs belonging to `browser->profile()` into `browser` once.
  // The caller chooses the physical parking/presenter target; logical space
  // placement comes from stable UUIDs in the workspace snapshot.
  bool RestoreProfileInto(Browser* browser);

 private:
  friend class base::NoDestructor<TangentSessionRestoreCoordinator>;

  TangentSessionRestoreCoordinator();
  ~TangentSessionRestoreCoordinator();

  void EnsureLoaded();

  bool loaded_ = false;
  std::optional<proto::WorkspaceSnapshot> snapshot_;
  std::set<std::string> restored_profiles_;

  SEQUENCE_CHECKER(sequence_checker_);
};

bool OwnsRegularSession(Profile* profile);
bool RestoreTangentProfileInto(Browser* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_H_
