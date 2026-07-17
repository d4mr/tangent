// Copyright 2026 The Tangent Authors.

#include "tangent/browser/workspace/saved_lifecycle_state.h"

#include <algorithm>
#include <utility>

namespace tangent::workspace {
namespace {

bool Fail(std::string *error, std::string message) {
  if (error) {
    *error = std::move(message);
  }
  return false;
}

} // namespace

SavedLifecycleState::SavedLifecycleState() = default;
SavedLifecycleState::~SavedLifecycleState() = default;

bool SavedLifecycleState::AddRow(std::string saved_id, std::string tab_id) {
  if (saved_id.empty() || tab_id.empty() || rows_.contains(saved_id) ||
      HostContains(tab_id)) {
    return false;
  }
  for (const auto &[id, row] : rows_) {
    if (row.tab_id == tab_id) {
      return false;
    }
  }
  Row row{saved_id, std::move(tab_id), std::nullopt};
  rows_.emplace(saved_id, std::move(row));
  return true;
}

bool SavedLifecycleState::Materialize(const std::string &saved_id) {
  Row *row = FindRow(saved_id);
  if (!row) {
    return false;
  }
  if (!HostContains(row->tab_id)) {
    host_order_.push_back(row->tab_id);
    if (row->unloaded_favorite.value_or(false)) {
      pinned_.insert(row->tab_id);
    }
  }
  row->unloaded_favorite.reset();
  pending_unloads_.erase(row->tab_id);
  active_tab_ = row->tab_id;
  return true;
}

bool SavedLifecycleState::SetFavorite(const std::string &saved_id,
                                      bool favorite) {
  Row *row = FindRow(saved_id);
  if (!row) {
    return false;
  }
  if (HostContains(row->tab_id)) {
    if (favorite) {
      pinned_.insert(row->tab_id);
    } else {
      pinned_.erase(row->tab_id);
    }
    row->unloaded_favorite.reset();
    pending_unloads_.erase(row->tab_id);
  } else {
    row->unloaded_favorite = favorite;
  }
  return true;
}

bool SavedLifecycleState::BeginUnload(const std::string &saved_id) {
  const Row *row = FindRow(saved_id);
  if (!row || !HostContains(row->tab_id)) {
    return false;
  }
  pending_unloads_[row->tab_id] =
      PendingUnload{saved_id, pinned_.contains(row->tab_id)};
  return true;
}

bool SavedLifecycleState::FinishUnload(const std::string &tab_id,
                                       bool proceed) {
  auto pending = pending_unloads_.find(tab_id);
  if (pending == pending_unloads_.end()) {
    return false;
  }
  const PendingUnload intent = pending->second;
  pending_unloads_.erase(pending);
  if (!proceed) {
    return true;
  }
  RemoveHostTab(tab_id);
  Row *row = FindRow(intent.saved_id);
  if (row && row->tab_id == tab_id) {
    row->unloaded_favorite = intent.favorite;
  }
  return true;
}

bool SavedLifecycleState::RemoveRow(const std::string &saved_id) {
  auto row = rows_.find(saved_id);
  if (row == rows_.end()) {
    return false;
  }
  pending_unloads_.erase(row->second.tab_id);
  rows_.erase(row);
  return true;
}

void SavedLifecycleState::RemoveGroup() {
  rows_.clear();
  pending_unloads_.clear();
}

bool SavedLifecycleState::AddOrdinaryTab(std::string tab_id, bool pinned) {
  if (tab_id.empty() || HostContains(tab_id)) {
    return false;
  }
  for (const auto &[id, row] : rows_) {
    if (row.tab_id == tab_id) {
      return false;
    }
  }
  host_order_.push_back(tab_id);
  if (pinned) {
    pinned_.insert(tab_id);
  }
  active_tab_ = std::move(tab_id);
  return true;
}

bool SavedLifecycleState::CloseOrdinaryTab(const std::string &tab_id) {
  if (!HostContains(tab_id)) {
    return false;
  }
  for (const auto &[id, row] : rows_) {
    if (row.tab_id == tab_id) {
      return false;
    }
  }
  RemoveHostTab(tab_id);
  return true;
}

bool SavedLifecycleState::Activate(const std::string &tab_id) {
  if (!HostContains(tab_id)) {
    return false;
  }
  active_tab_ = tab_id;
  return true;
}

std::vector<std::string> SavedLifecycleState::TodayProjection() const {
  std::set<std::string> saved_tabs;
  for (const auto &[id, row] : rows_) {
    saved_tabs.insert(row.tab_id);
  }
  std::vector<std::string> today;
  for (const std::string &tab_id : host_order_) {
    if (!saved_tabs.contains(tab_id)) {
      today.push_back(tab_id);
    }
  }
  return today;
}

bool SavedLifecycleState::IsLoaded(const std::string &saved_id) const {
  const Row *row = FindRow(saved_id);
  return row && HostContains(row->tab_id);
}

bool SavedLifecycleState::IsFavorite(const std::string &saved_id) const {
  const Row *row = FindRow(saved_id);
  if (!row) {
    return false;
  }
  return HostContains(row->tab_id) ? pinned_.contains(row->tab_id)
                                   : row->unloaded_favorite.value_or(false);
}

bool SavedLifecycleState::IsHostPinned(const std::string &tab_id) const {
  return pinned_.contains(tab_id);
}

bool SavedLifecycleState::HasPendingUnload(const std::string &tab_id) const {
  return pending_unloads_.contains(tab_id);
}

bool SavedLifecycleState::Validate(std::string *error) const {
  std::set<std::string> host_ids;
  for (const std::string &tab_id : host_order_) {
    if (tab_id.empty() || !host_ids.insert(tab_id).second) {
      return Fail(error, "duplicate or empty host tab id");
    }
  }
  if (active_tab_ && !host_ids.contains(*active_tab_)) {
    return Fail(error, "active tab is not in host");
  }
  for (const std::string &pinned : pinned_) {
    if (!host_ids.contains(pinned)) {
      return Fail(error, "pinned tab is not in host");
    }
  }
  std::set<std::string> row_tab_ids;
  for (const auto &[saved_id, row] : rows_) {
    if (saved_id.empty() || row.saved_id != saved_id || row.tab_id.empty() ||
        !row_tab_ids.insert(row.tab_id).second) {
      return Fail(error, "invalid or duplicate saved identity");
    }
    if (host_ids.contains(row.tab_id) && row.unloaded_favorite.has_value()) {
      return Fail(error, "live row carries unloaded favorite");
    }
  }
  for (const auto &[tab_id, pending] : pending_unloads_) {
    const Row *row = FindRow(pending.saved_id);
    if (!row || row->tab_id != tab_id || !host_ids.contains(tab_id)) {
      return Fail(error, "pending unload does not target a live saved row");
    }
  }
  return true;
}

SavedLifecycleState::Row *
SavedLifecycleState::FindRow(const std::string &saved_id) {
  auto it = rows_.find(saved_id);
  return it == rows_.end() ? nullptr : &it->second;
}

const SavedLifecycleState::Row *
SavedLifecycleState::FindRow(const std::string &saved_id) const {
  auto it = rows_.find(saved_id);
  return it == rows_.end() ? nullptr : &it->second;
}

bool SavedLifecycleState::HostContains(const std::string &tab_id) const {
  return std::ranges::find(host_order_, tab_id) != host_order_.end();
}

void SavedLifecycleState::RemoveHostTab(const std::string &tab_id) {
  auto it = std::ranges::find(host_order_, tab_id);
  if (it == host_order_.end()) {
    return;
  }
  const bool was_active = active_tab_ == tab_id;
  const size_t index = static_cast<size_t>(it - host_order_.begin());
  host_order_.erase(it);
  pinned_.erase(tab_id);
  if (was_active) {
    if (host_order_.empty()) {
      active_tab_.reset();
    } else {
      active_tab_ = host_order_[std::min(index, host_order_.size() - 1)];
    }
  }
}

} // namespace tangent::workspace
