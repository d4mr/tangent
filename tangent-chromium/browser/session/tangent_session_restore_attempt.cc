// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_session_restore_attempt.h"

#include <utility>

#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

SessionRestoreAttempt::Processing::Processing(Profile* profile,
                                              bool read_lost,
                                              bool read_error)
    : profile_(profile), read_lost_(read_lost), read_error_(read_error) {}

SessionRestoreAttempt::Processing::~Processing() {
  if (!read_lost_) {
    CompleteTangentSessionRestore(profile_, !read_error_);
  }
}

SessionRestoreAttempt::SessionRestoreAttempt(Profile* profile,
                                             base::OnceClosure end_restore)
    : profile_(profile), end_restore_(std::move(end_restore)) {}

SessionRestoreAttempt::~SessionRestoreAttempt() {
  AbandonTangentSessionRestore(profile_);
}

void SessionRestoreAttempt::WatchRead(SessionServiceBase* service) {
  reads_.AddObservation(service);
}

SessionRestoreAttempt::Processing SessionRestoreAttempt::BeginProcessing(
    bool read_error) {
  reads_.RemoveAllObservations();
  return Processing(profile_, read_lost_, read_error);
}

void SessionRestoreAttempt::OnDestroying(SessionServiceBase* service) {
  // This runs inside the service's destructor; `end_restore` must not delete
  // the restorer synchronously.
  reads_.RemoveAllObservations();
  read_lost_ = true;
  if (end_restore_) {
    std::move(end_restore_).Run();
  }
}

}  // namespace tangent
