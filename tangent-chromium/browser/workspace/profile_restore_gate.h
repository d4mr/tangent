// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_PROFILE_RESTORE_GATE_H_
#define TANGENT_BROWSER_WORKSPACE_PROFILE_RESTORE_GATE_H_

#include <deque>
#include <map>
#include <vector>

#include "base/functional/callback.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent::workspace {

// Browser-free per-profile gate used by the production SpaceHostBackend.
// Prepare callbacks wait here while Chromium replays the profile session;
// only a completed restore may proceed to host materialization.
class ProfileRestoreGate {
 public:
  enum class State {
    kNotStarted,
    kInFlight,
    kCompleted,
  };

  enum class RequestDisposition {
    kStartRestore,
    kQueued,
    kCompleted,
  };

  using Callback = base::OnceCallback<void(bool)>;

  ProfileRestoreGate();
  ~ProfileRestoreGate();

  ProfileRestoreGate(const ProfileRestoreGate&) = delete;
  ProfileRestoreGate& operator=(const ProfileRestoreGate&) = delete;

  // Queues `callback` unless the profile already completed. The first
  // request transitions NotStarted -> InFlight and tells the caller to
  // trigger (or join) Chromium restore.
  RequestDisposition Request(const ProfileKey& profile_key, Callback callback);

  // Completes the attempt; Completed is final whatever the outcome. A restore
  // that hit a read error has already offered whatever windows it could read,
  // so replaying it would only materialize those hosts again. Waiters are
  // returned instead of invoked so production can post them individually,
  // allowing the coordinator to bind a newly created host before the next
  // waiter runs.
  std::vector<Callback> Complete(const ProfileKey& profile_key);

  // The restorer exited before processing any window (its browser closed
  // mid-restore, or its profile went away). Nothing was materialized, so an
  // in-flight attempt returns to NotStarted and the next request restores
  // afresh; the waiters are returned to be failed. A no-op unless in flight,
  // so a restorer's exit after its completion changes nothing.
  std::vector<Callback> Abandon(const ProfileKey& profile_key);

  // Used only when the profile demonstrably completed restore before this
  // backend saw its first request (normal startup restore).
  void MarkCompleted(const ProfileKey& profile_key);

  State state(const ProfileKey& profile_key) const;
  bool has_profile(const ProfileKey& profile_key) const;

 private:
  struct Entry {
    State state = State::kNotStarted;
    std::deque<Callback> waiters;
  };

  static std::vector<Callback> TakeWaiters(Entry& entry);

  std::map<ProfileKey, Entry> entries_;
};

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_PROFILE_RESTORE_GATE_H_
