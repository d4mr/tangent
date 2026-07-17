// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_restore_plan.h"

#include <map>
#include <optional>
#include <set>

namespace tangent::workspace {

std::optional<bool> PlanTabMaterialization(RestoreTabLifecycle lifecycle,
                                           bool has_saved_guid,
                                           bool has_navigation_recovery) {
  switch (lifecycle) {
  case RestoreTabLifecycle::kLegacyUnspecified:
    return has_navigation_recovery;
  case RestoreTabLifecycle::kLive:
    return true;
  case RestoreTabLifecycle::kSavedUnloaded:
    return has_saved_guid ? std::optional<bool>(false) : std::nullopt;
  case RestoreTabLifecycle::kClosed:
    return std::nullopt;
  }
  return std::nullopt;
}

std::optional<std::vector<RestorePlacement>>
PlanProfileRestore(const std::string &profile_key,
                   const std::vector<RestoreSpaceRecord> &spaces,
                   const std::vector<RestoreTabRecord> &tabs) {
  if (profile_key.empty()) {
    return std::nullopt;
  }

  std::map<std::string, const RestoreTabRecord *> tabs_by_id;
  size_t materialized_tab_count = 0;
  for (const RestoreTabRecord &tab : tabs) {
    if (tab.profile_key != profile_key) {
      continue;
    }
    if (tab.tab_id.empty() || tab.space_id.empty() ||
        !tabs_by_id.emplace(tab.tab_id, &tab).second) {
      return std::nullopt;
    }
    materialized_tab_count += tab.materialize ? 1 : 0;
  }

  std::set<std::string> seen_spaces;
  std::set<std::string> seen_tab_placements;
  std::set<std::string> assigned_tabs;
  std::vector<RestorePlacement> plan;
  for (const RestoreSpaceRecord &space : spaces) {
    if (space.profile_key != profile_key) {
      continue;
    }
    if (space.space_id.empty() || !seen_spaces.insert(space.space_id).second) {
      return std::nullopt;
    }
    for (const std::string &tab_id : space.ordered_tab_ids) {
      auto tab = tabs_by_id.find(tab_id);
      if (tab == tabs_by_id.end() || tab->second->space_id != space.space_id ||
          !seen_tab_placements.insert(tab_id).second) {
        return std::nullopt;
      }
      if (!tab->second->materialize) {
        continue;
      }
      if (!assigned_tabs.insert(tab_id).second) {
        return std::nullopt;
      }
      plan.push_back(RestorePlacement{space.space_id, tab_id});
    }
  }
  if (assigned_tabs.size() != materialized_tab_count) {
    return std::nullopt;
  }
  return plan;
}

std::optional<NativeRestorePlan>
PlanNativeRestore(const NativeRestoreSpaceRecord &space) {
  std::map<std::string, int> index_by_tab;
  bool saw_unpinned = false;
  for (size_t index = 0; index < space.tabs.size(); ++index) {
    const NativeRestoreTabRecord &tab = space.tabs[index];
    if (tab.tab_id.empty() ||
        !index_by_tab.emplace(tab.tab_id, static_cast<int>(index)).second) {
      return std::nullopt;
    }
    if (saw_unpinned && tab.pinned) {
      return std::nullopt;
    }
    saw_unpinned = saw_unpinned || !tab.pinned;
  }

  NativeRestorePlan plan;
  std::map<std::string, size_t> group_plan_index;
  for (const NativeRestoreGroupRecord &group : space.groups) {
    if (group.group_id.empty() || group_plan_index.contains(group.group_id)) {
      return std::nullopt;
    }
    group_plan_index.emplace(group.group_id, plan.groups.size());
    plan.groups.push_back(NativeRestoreGroupPlacement{group.group_id, {}});
  }

  for (size_t index = 0; index < space.tabs.size(); ++index) {
    const NativeRestoreTabRecord &tab = space.tabs[index];
    if (!tab.group_id.empty()) {
      auto group = group_plan_index.find(tab.group_id);
      if (group == group_plan_index.end()) {
        return std::nullopt;
      }
      plan.groups[group->second].indices.push_back(static_cast<int>(index));
    }
    if (!tab.opener_tab_id.empty()) {
      auto opener = index_by_tab.find(tab.opener_tab_id);
      if (opener == index_by_tab.end() ||
          opener->second == static_cast<int>(index)) {
        return std::nullopt;
      }
      plan.openers.push_back(NativeRestoreOpenerPlacement{
          static_cast<int>(index), opener->second});
    }
  }

  for (const NativeRestoreGroupPlacement &group : plan.groups) {
    if (group.indices.empty()) {
      return std::nullopt;
    }
    const bool pinned = space.tabs[group.indices.front()].pinned;
    for (size_t offset = 0; offset < group.indices.size(); ++offset) {
      if (group.indices[offset] !=
              group.indices.front() + static_cast<int>(offset) ||
          space.tabs[group.indices[offset]].pinned != pinned) {
        return std::nullopt;
      }
    }
  }

  // Opener edges point from child to parent. Following parents from every tab
  // must terminate; otherwise replay order would preserve an impossible cycle.
  std::map<int, int> opener_by_tab;
  for (const NativeRestoreOpenerPlacement &opener : plan.openers) {
    opener_by_tab.emplace(opener.tab_index, opener.opener_index);
  }
  for (const auto &opener_entry : opener_by_tab) {
    std::set<int> path;
    int current = opener_entry.first;
    while (opener_by_tab.contains(current)) {
      if (!path.insert(current).second) {
        return std::nullopt;
      }
      current = opener_by_tab.at(current);
    }
  }

  std::set<int> split_members;
  for (const NativeRestoreSplitRecord &split : space.splits) {
    auto primary = index_by_tab.find(split.primary_tab_id);
    auto secondary = index_by_tab.find(split.secondary_tab_id);
    if (primary == index_by_tab.end() || secondary == index_by_tab.end() ||
        primary->second == secondary->second ||
        !split_members.insert(primary->second).second ||
        !split_members.insert(secondary->second).second) {
      return std::nullopt;
    }
    const NativeRestoreTabRecord &primary_tab = space.tabs[primary->second];
    const NativeRestoreTabRecord &secondary_tab = space.tabs[secondary->second];
    if (primary->second + 1 != secondary->second ||
        primary_tab.pinned != secondary_tab.pinned ||
        primary_tab.group_id != secondary_tab.group_id) {
      return std::nullopt;
    }
    plan.splits.push_back(
        NativeRestoreSplitPlacement{primary->second, secondary->second});
  }

  if (!space.active_tab_id.empty()) {
    auto active = index_by_tab.find(space.active_tab_id);
    if (active == index_by_tab.end()) {
      return std::nullopt;
    }
    plan.active_index = active->second;
  }
  return plan;
}

} // namespace tangent::workspace
