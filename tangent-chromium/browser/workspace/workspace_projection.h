// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_PROJECTION_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_PROJECTION_H_

#include <optional>
#include <set>
#include <string>
#include <vector>

namespace tangent::workspace {

struct TodayProjection {
  std::vector<std::string> ordered_tab_ids;
  std::optional<std::string> active_tab_id;

  friend bool operator==(const TodayProjection&,
                         const TodayProjection&) = default;
};

struct SavedMaterializationInput {
  std::string saved_id;
  std::optional<std::string> live_tab_id;
};

struct SavedMaterializationProjection {
  std::string saved_id;
  bool is_loaded = false;
  bool is_active = false;
};

// Projects the host-owned live order into GPUI's Today section. Saved tabs may
// remain materially live in the host, but render only in Saved. Returns null
// when the authority input itself is invalid (empty/duplicate IDs or an active
// ID outside the host order).
inline std::optional<TodayProjection> ProjectTodayTabs(
    const std::vector<std::string>& live_order,
    const std::set<std::string>& saved_materialization_ids,
    const std::optional<std::string>& active_live_tab_id) {
  TodayProjection result;
  std::set<std::string> seen;
  for (const std::string& tab_id : live_order) {
    if (tab_id.empty() || !seen.insert(tab_id).second) {
      return std::nullopt;
    }
    if (!saved_materialization_ids.contains(tab_id)) {
      result.ordered_tab_ids.push_back(tab_id);
    }
  }
  if (active_live_tab_id) {
    if (!seen.contains(*active_live_tab_id)) {
      return std::nullopt;
    }
    if (!saved_materialization_ids.contains(*active_live_tab_id)) {
      result.active_tab_id = active_live_tab_id;
    }
  }
  return result;
}

// Projects saved-row load/selection from the same host order and host active
// identity used for Today. A live tab may back at most one saved row; allowing
// two durable rows to bind the same materialization is the multi-active bug in
// data form, so invalid authority input fails closed.
inline std::optional<std::vector<SavedMaterializationProjection>>
ProjectSavedMaterializations(
    const std::vector<std::string>& live_order,
    const std::vector<SavedMaterializationInput>& bindings,
    const std::optional<std::string>& active_live_tab_id) {
  std::set<std::string> live_ids;
  for (const std::string& tab_id : live_order) {
    if (tab_id.empty() || !live_ids.insert(tab_id).second) {
      return std::nullopt;
    }
  }
  if (active_live_tab_id && !live_ids.contains(*active_live_tab_id)) {
    return std::nullopt;
  }

  std::set<std::string> saved_ids;
  std::set<std::string> claimed_live_ids;
  std::vector<SavedMaterializationProjection> result;
  result.reserve(bindings.size());
  for (const SavedMaterializationInput& binding : bindings) {
    if (binding.saved_id.empty() ||
        !saved_ids.insert(binding.saved_id).second) {
      return std::nullopt;
    }
    if (binding.live_tab_id &&
        (!live_ids.contains(*binding.live_tab_id) ||
         !claimed_live_ids.insert(*binding.live_tab_id).second)) {
      return std::nullopt;
    }
    result.push_back(SavedMaterializationProjection{
        binding.saved_id, binding.live_tab_id.has_value(),
        binding.live_tab_id.has_value() &&
            binding.live_tab_id == active_live_tab_id});
  }
  return result;
}

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_WORKSPACE_PROJECTION_H_
