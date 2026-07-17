// Copyright 2026 The Tangent Authors.

#ifndef TANGENT_BROWSER_WORKSPACE_SAVED_LIFECYCLE_STATE_H_
#define TANGENT_BROWSER_WORKSPACE_SAVED_LIFECYCLE_STATE_H_

#include <map>
#include <optional>
#include <set>
#include <string>
#include <vector>

namespace tangent::workspace {

// Browser-free executable specification for one space's Saved lifecycle.
// Host membership/order/selection/pin stand in for the authoritative
// TabStripModel; rows stand in for SavedTabGroup local metadata.
class SavedLifecycleState {
public:
  SavedLifecycleState();
  ~SavedLifecycleState();

  struct Row {
    std::string saved_id;
    std::string tab_id;
    std::optional<bool> unloaded_favorite;
  };

  bool AddRow(std::string saved_id, std::string tab_id);
  bool Materialize(const std::string &saved_id);
  bool SetFavorite(const std::string &saved_id, bool favorite);
  bool BeginUnload(const std::string &saved_id);
  bool FinishUnload(const std::string &tab_id, bool proceed);
  bool RemoveRow(const std::string &saved_id);
  void RemoveGroup();
  bool AddOrdinaryTab(std::string tab_id, bool pinned = false);
  bool CloseOrdinaryTab(const std::string &tab_id);
  bool Activate(const std::string &tab_id);

  const std::map<std::string, Row> &rows() const { return rows_; }
  const std::vector<std::string> &host_order() const { return host_order_; }
  const std::optional<std::string> &active_tab() const { return active_tab_; }
  std::vector<std::string> TodayProjection() const;
  bool IsLoaded(const std::string &saved_id) const;
  bool IsFavorite(const std::string &saved_id) const;
  bool IsHostPinned(const std::string &tab_id) const;
  bool HasPendingUnload(const std::string &tab_id) const;
  bool Validate(std::string *error = nullptr) const;

private:
  struct PendingUnload {
    std::string saved_id;
    bool favorite = false;
  };

  Row *FindRow(const std::string &saved_id);
  const Row *FindRow(const std::string &saved_id) const;
  bool HostContains(const std::string &tab_id) const;
  void RemoveHostTab(const std::string &tab_id);

  std::map<std::string, Row> rows_;
  std::vector<std::string> host_order_;
  std::set<std::string> pinned_;
  std::optional<std::string> active_tab_;
  std::map<std::string, PendingUnload> pending_unloads_;
};

} // namespace tangent::workspace

#endif // TANGENT_BROWSER_WORKSPACE_SAVED_LIFECYCLE_STATE_H_
