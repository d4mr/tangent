// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/profile_restore_gate.h"

#include <utility>

namespace tangent::workspace {

ProfileRestoreGate::ProfileRestoreGate() = default;
ProfileRestoreGate::~ProfileRestoreGate() = default;

ProfileRestoreGate::RequestDisposition ProfileRestoreGate::Request(
    const ProfileKey& profile_key,
    Callback callback) {
  Entry& entry = entries_[profile_key];
  if (entry.state == State::kCompleted) {
    std::move(callback).Run(true);
    return RequestDisposition::kCompleted;
  }
  entry.waiters.push_back(std::move(callback));
  if (entry.state == State::kInFlight) {
    return RequestDisposition::kQueued;
  }
  entry.state = State::kInFlight;
  return RequestDisposition::kStartRestore;
}

std::vector<ProfileRestoreGate::Callback> ProfileRestoreGate::Complete(
    const ProfileKey& profile_key) {
  Entry& entry = entries_[profile_key];
  entry.state = State::kCompleted;
  return TakeWaiters(entry);
}

std::vector<ProfileRestoreGate::Callback> ProfileRestoreGate::Abandon(
    const ProfileKey& profile_key) {
  auto it = entries_.find(profile_key);
  if (it == entries_.end() || it->second.state != State::kInFlight) {
    return {};
  }
  it->second.state = State::kNotStarted;
  return TakeWaiters(it->second);
}

// static
std::vector<ProfileRestoreGate::Callback> ProfileRestoreGate::TakeWaiters(
    Entry& entry) {
  std::vector<Callback> waiters;
  waiters.reserve(entry.waiters.size());
  while (!entry.waiters.empty()) {
    waiters.push_back(std::move(entry.waiters.front()));
    entry.waiters.pop_front();
  }
  return waiters;
}

void ProfileRestoreGate::MarkCompleted(const ProfileKey& profile_key) {
  Entry& entry = entries_[profile_key];
  if (entry.state == State::kNotStarted) {
    entry.state = State::kCompleted;
  }
}

ProfileRestoreGate::State ProfileRestoreGate::state(
    const ProfileKey& profile_key) const {
  auto it = entries_.find(profile_key);
  return it == entries_.end() ? State::kNotStarted : it->second.state;
}

bool ProfileRestoreGate::has_profile(
    const ProfileKey& profile_key) const {
  return entries_.contains(profile_key);
}

}  // namespace tangent::workspace
