// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_WORKSPACE_MODEL_H_
#define TANGENT_BROWSER_SESSION_TANGENT_WORKSPACE_MODEL_H_

#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "base/timer/timer.h"
#include "tangent/browser/session/tangent_workspace.pb.h"

class Profile;
class TabStripModel;

namespace content {
class WebContents;
}

namespace tangent {

enum class WorkspaceMutationUrgency {
  kCoalesced,
  kImmediate,
};

// LEGACY custom workspace session stack — FROZEN, scheduled for deletion
//
// The target architecture persists space hosts through Chromium's regular
// SessionService with role/SpaceId/TabId extra data, plus a small
// account-global catalog. A competing Tangent serializer that copies
// tab/order/navigation facts is a forbidden pattern. Do NOT extend this
// class, the .proto, TangentSessionStore, or TangentSessionRestore with new
// facts or features; new persistence work goes through SessionService extra
// data or the catalog.
//
// Legacy description (valid until deletion):
// UI-sequence coordinator for Tangent's account-global logical workspace.
// SpaceRegistry and SpaceTabRegistry act as compatibility storage adapters.
// Every mutation must notify this coordinator, which captures one coherent,
// stable-UUID snapshot and persists it through TangentSessionStore. Once
// authoritative restore lands, those adapters become
// views over this model instead of independent persistence.
class TangentWorkspaceModel {
public:
  static TangentWorkspaceModel *GetInstance();

  // Call after a complete logical mutation, never while a tab transfer is
  // half-applied. Immediate mutations include close/delete/split/window close;
  // navigation/title/favicon churn is coalesced.
  void NotifyMutation(WorkspaceMutationUrgency urgency);

  // Authoritative restore mutates several Chromium models but is one logical
  // bootstrap commit. Persistence observers may call NotifyMutation during
  // replay; hold those writes until every final-host invariant is established.
  void BeginRestoreBatch();
  void EndRestoreBatch();

  // Forces the newest coherent snapshot to the store. The session store uses
  // BLOCK_SHUTDOWN IO, so the posted write completes during orderly shutdown.
  void FlushForShutdown();

  // During shadow migration, Chromium reconstructs WebContents while Tangent
  // restores only logical placement. Returns true once every non-placeholder
  // tab for the profile is present with its persisted Tangent UUID and the
  // complete partition has been installed atomically.
  bool MaybeImportShadowPlacement(Profile *profile);
  bool HasPendingShadowImport(Profile *profile);

  // Atomically moves a historical close from its live space partition into
  // the durable account-global journal. The returned immutable record lets
  // the runtime journal retain its SessionStorageNamespace until reopen.
  std::optional<proto::ClosedEntrySnapshot>
  RecordClosedTab(TabStripModel *tab_strip_model,
                  content::WebContents *contents, int model_index,
                  std::string_view reason);

  // Journal queries are scoped to the active display context. There is no
  // profile-global fallback: reopening in one space must never surface a tab
  // from another profile or inactive space.
  std::optional<proto::ClosedEntrySnapshot>
  MostRecentClosedEntry(std::string_view profile_key,
                        std::string_view space_id);
  bool RemoveClosedEntry(std::string_view closed_entry_id);
  void RemoveClosedEntriesForSpace(std::string_view space_id);

  proto::WorkspaceSnapshot CaptureSnapshotForTesting() const;
  static bool
  ValidateSnapshotForTesting(const proto::WorkspaceSnapshot &snapshot,
                             std::string *error);

private:
  friend class base::NoDestructor<TangentWorkspaceModel>;

  TangentWorkspaceModel();
  ~TangentWorkspaceModel();

  void EnsureStoreLoaded();
  bool AreShadowImportsComplete() const;
  bool ShadowPlacementMatchesLiveModel() const;
  void WriteNow();
  void OnWriteComplete(bool success);
  proto::WorkspaceSnapshot CaptureSnapshot() const;

  bool store_loaded_ = false;
  bool write_in_flight_ = false;
  bool dirty_during_write_ = false;
  bool shutdown_snapshot_enqueued_ = false;
  int restore_batch_depth_ = 0;
  bool dirty_during_restore_ = false;
  std::string migration_state_ = "legacy";
  std::optional<proto::WorkspaceSnapshot> loaded_snapshot_;
  std::set<std::string> imported_profiles_;
  std::vector<proto::ClosedEntrySnapshot> closed_entries_;
  base::OneShotTimer coalesce_timer_;

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<TangentWorkspaceModel> weak_factory_{this};
};

} // namespace tangent

#endif // TANGENT_BROWSER_SESSION_TANGENT_WORKSPACE_MODEL_H_
