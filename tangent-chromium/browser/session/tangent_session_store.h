// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_SESSION_STORE_H_
#define TANGENT_BROWSER_SESSION_TANGENT_SESSION_STORE_H_

#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <string>

#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/memory/scoped_refptr.h"
#include "base/sequence_checker.h"
#include "tangent/browser/session/tangent_workspace.pb.h"

namespace base {
template <typename T> class NoDestructor;
class SequencedTaskRunner;
} // namespace base

namespace tangent {

// LEGACY — part of the frozen custom session stack scheduled for deletion;
// see the marker on TangentWorkspaceModel (tangent_workspace_model.h) and
// docs/tab-model.md §"Persistence and restore". Do not extend.
//
// Durable account-global workspace store. Two alternating, independently
// checksummed generations ensure a torn/corrupt latest write always has one
// previous recovery point. Model capture happens on the UI sequence; all file
// IO runs on a BLOCK_SHUTDOWN sequenced worker.
class TangentSessionStore {
public:
  using WriteCallback = base::OnceCallback<void(bool)>;

  static TangentSessionStore *GetInstance();

  // Creates an isolated store rooted at `storage_dir`. Production callers use
  // GetInstance(); tests use this factory so they never touch the real user
  // data directory. `io_task_runner` may be null to use the production
  // BLOCK_SHUTDOWN sequenced runner.
  static std::unique_ptr<TangentSessionStore> CreateForTesting(
      base::FilePath storage_dir,
      scoped_refptr<base::SequencedTaskRunner> io_task_runner = nullptr);

  ~TangentSessionStore();

  // Synchronously loads and validates both generations during startup, then
  // returns the highest valid sequence. This is the only synchronous IO path.
  std::optional<proto::WorkspaceSnapshot> LoadLatest();

  // Monotonic ownership marker. Once written, Tangent remains the regular
  // session authority even when both recovery generations are unreadable; in
  // that case startup must show recovery/Landing instead of reviving stale
  // Chromium physical-window state.
  bool HasAuthoritativeCutover() const;
  bool MarkAuthoritativeCutover() const;

  // Assigns sequence/time, serializes an immutable envelope, and writes it on
  // the store's sequenced worker. Callback runs on the calling sequence.
  void Write(proto::WorkspaceSnapshot snapshot, WriteCallback callback = {});

  uint64_t next_sequence_for_testing() const { return next_sequence_; }

private:
  friend class base::NoDestructor<TangentSessionStore>;

  TangentSessionStore();
  TangentSessionStore(base::FilePath storage_dir,
                      scoped_refptr<base::SequencedTaskRunner> io_task_runner);

  base::FilePath StoragePathForGeneration(size_t generation) const;
  base::FilePath CutoverMarkerPath() const;
  std::optional<proto::WorkspaceSnapshot>
  ReadGeneration(size_t generation) const;
  static bool WriteEnvelope(const base::FilePath &path,
                            std::string serialized_envelope);

  const base::FilePath storage_dir_;
  scoped_refptr<base::SequencedTaskRunner> io_task_runner_;
  uint64_t next_sequence_ = 1;
  bool has_loaded_ = false;

  SEQUENCE_CHECKER(sequence_checker_);
};

} // namespace tangent

#endif // TANGENT_BROWSER_SESSION_TANGENT_SESSION_STORE_H_
