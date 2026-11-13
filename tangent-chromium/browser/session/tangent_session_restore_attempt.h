// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_ATTEMPT_H_
#define TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_ATTEMPT_H_

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/scoped_multi_source_observation.h"
#include "chrome/browser/sessions/session_service_base.h"
#include "chrome/browser/sessions/session_service_base_observer.h"

class Profile;

namespace tangent {

// One SessionRestoreImpl's attempt at its profile's session, as Tangent sees it
// (docs/tab-model.md, "Persistence and restore"). A SessionRestoreImpl owns
// exactly one, so session_restore.cc carries calls into it, never the logic:
//
// - Reads. A session service destroyed under an outstanding read (quit during
//   a lazy restore) never answers it. The attempt watches every service it
//   reads from until processing begins. A destruction before then is a lost
//   read: `end_restore` runs once (the restorer's own exit: it quits the
//   nested loop of a synchronous restore, or deletes an asynchronous one), and
//   processing restores nothing.
// - The per-profile PrepareSpace gate. Processing that ran answers it with
//   CompleteTangentSessionRestore when it ends; destroying the attempt (every
//   restorer exit) answers AbandonTangentSessionRestore, a no-op after the
//   completion.
//
// The gate's state is owned by the workspace service; this object only
// answers it.
class SessionRestoreAttempt final : public SessionServiceBaseObserver {
 public:
  // The scope of one ProcessSessionWindowsAndNotify. Unless the read was
  // lost, it completes the gate when it goes out of scope: after every
  // restored window passed the adoption hand-over and the restored callbacks
  // ran. Completion is final; a read error is logged, never replayed.
  class Processing {
   public:
    Processing(const Processing&) = delete;
    Processing& operator=(const Processing&) = delete;
    ~Processing();

    // A session service was destroyed under a read: restore nothing.
    bool read_lost() const { return read_lost_; }

   private:
    friend class SessionRestoreAttempt;
    Processing(Profile* profile, bool read_lost, bool read_error);

    const raw_ptr<Profile> profile_;
    const bool read_lost_;
    const bool read_error_;
  };

  // `profile` is the restorer's profile (null or off-the-record answers
  // nothing). `end_restore` ends the restore after a lost read.
  SessionRestoreAttempt(Profile* profile, base::OnceClosure end_restore);
  SessionRestoreAttempt(const SessionRestoreAttempt&) = delete;
  SessionRestoreAttempt& operator=(const SessionRestoreAttempt&) = delete;
  ~SessionRestoreAttempt() override;

  // Called just before `service->GetLastSession(...)`.
  void WatchRead(SessionServiceBase* service);

  // The first statement of ProcessSessionWindowsAndNotify. Every read is in
  // (or lost), so no service destruction can lose one now.
  [[nodiscard]] Processing BeginProcessing(bool read_error);

  // SessionServiceBaseObserver:
  void OnDestroying(SessionServiceBase* service) override;

 private:
  const raw_ptr<Profile> profile_;
  base::OnceClosure end_restore_;
  bool read_lost_ = false;
  base::ScopedMultiSourceObservation<SessionServiceBase,
                                     SessionServiceBaseObserver>
      reads_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_SESSION_RESTORE_ATTEMPT_H_
