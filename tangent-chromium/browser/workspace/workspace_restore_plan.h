// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_RESTORE_PLAN_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_RESTORE_PLAN_H_

#include <optional>
#include <string>
#include <vector>

namespace tangent::workspace {

struct RestoreTabRecord {
  std::string tab_id;
  std::string profile_key;
  std::string space_id;
  bool materialize = true;
};

struct RestoreSpaceRecord {
  std::string space_id;
  std::string profile_key;
  std::vector<std::string> ordered_tab_ids;
};

struct RestorePlacement {
  std::string space_id;
  std::string tab_id;

  friend bool operator==(const RestorePlacement &,
                         const RestorePlacement &) = default;
};

struct NativeRestoreTabRecord {
  std::string tab_id;
  bool pinned = false;
  std::string group_id;
  std::string opener_tab_id;
};

struct NativeRestoreGroupRecord {
  std::string group_id;
};

struct NativeRestoreSplitRecord {
  std::string primary_tab_id;
  std::string secondary_tab_id;
};

struct NativeRestoreSpaceRecord {
  std::vector<NativeRestoreTabRecord> tabs;
  std::vector<NativeRestoreGroupRecord> groups;
  std::vector<NativeRestoreSplitRecord> splits;
  std::string active_tab_id;
};

struct NativeRestoreGroupPlacement {
  std::string group_id;
  std::vector<int> indices;

  friend bool operator==(const NativeRestoreGroupPlacement &,
                         const NativeRestoreGroupPlacement &) = default;
};

struct NativeRestoreSplitPlacement {
  int primary_index = -1;
  int secondary_index = -1;

  friend bool operator==(const NativeRestoreSplitPlacement &,
                         const NativeRestoreSplitPlacement &) = default;
};

struct NativeRestoreOpenerPlacement {
  int tab_index = -1;
  int opener_index = -1;

  friend bool operator==(const NativeRestoreOpenerPlacement &,
                         const NativeRestoreOpenerPlacement &) = default;
};

struct NativeRestorePlan {
  std::vector<NativeRestoreGroupPlacement> groups;
  std::vector<NativeRestoreSplitPlacement> splits;
  std::vector<NativeRestoreOpenerPlacement> openers;
  std::optional<int> active_index;

  friend bool operator==(const NativeRestorePlan &,
                         const NativeRestorePlan &) = default;
};

enum class RestoreTabLifecycle {
  kLegacyUnspecified,
  kLive,
  kSavedUnloaded,
  kClosed,
};

// Returns whether a snapshot tab must have a live WebContents. nullopt means
// the record is structurally invalid. Recovery payload presence is consulted
// only for schema-v1 records whose lifecycle was not explicit.
std::optional<bool> PlanTabMaterialization(RestoreTabLifecycle lifecycle,
                                           bool has_saved_guid,
                                           bool has_navigation_recovery);

// Pure validation and ordering for authoritative restore. A valid profile plan
// assigns every profile tab exactly once to the matching space and preserves
// each space's authoritative order. Any partial or ambiguous snapshot fails
// closed; callers must not reconstruct a best-effort live topology.
std::optional<std::vector<RestorePlacement>>
PlanProfileRestore(const std::string &profile_key,
                   const std::vector<RestoreSpaceRecord> &spaces,
                   const std::vector<RestoreTabRecord> &tabs);

// Validates one final host's native tab invariants and resolves every
// cross-reference to an index before Browser mutation begins. Groups must be
// contiguous, pinned tabs must form a prefix, split members must be adjacent
// with identical pin/group state, and opener graphs must be acyclic.
std::optional<NativeRestorePlan>
PlanNativeRestore(const NativeRestoreSpaceRecord &space);

} // namespace tangent::workspace

#endif // TANGENT_BROWSER_WORKSPACE_WORKSPACE_RESTORE_PLAN_H_
