// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_
#define TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_

#include <map>
#include <optional>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/observer_list.h"
#include "base/supports_user_data.h"
#include "base/uuid.h"
#include "components/saved_tab_groups/public/saved_tab_group.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"

class GURL;
class Profile;

namespace tab_groups {
class SavedTabGroupModel;
}

namespace tangent {

// This bridge observes the underlying service exactly once per Profile. Views
// observe this bridge only for invalidation; they never cache saved state.
class TangentSavedTabBridge final
    : public base::SupportsUserData::Data,
      public tab_groups::TabGroupSyncService::Observer {
 public:
  enum class State { kLoading, kReady, kDestroyed };

  class Observer : public base::CheckedObserver {
   public:
    virtual void OnTangentSavedTabsChanged() = 0;
    virtual void OnTangentSavedTabsDestroyed() = 0;
  };

  struct Row {
    base::Uuid group_id;
    tab_groups::SavedTabGroupTab tab;
  };

  static TangentSavedTabBridge* GetForProfile(Profile* profile);

  TangentSavedTabBridge(const TangentSavedTabBridge&) = delete;
  TangentSavedTabBridge& operator=(const TangentSavedTabBridge&) = delete;
  ~TangentSavedTabBridge() override;

  State state() const { return state_; }
  bool ready() const { return state_ == State::kReady; }

  void AddObserver(Observer* observer);
  void RemoveObserver(Observer* observer);

  std::optional<tab_groups::SavedTabGroup> GroupForSpace(
      const base::Uuid& space_id) const;
  std::optional<Row> RowForSavedId(const base::Uuid& space_id,
                                   const base::Uuid& saved_id) const;
  std::optional<Row> RowForTabId(const base::Uuid& space_id,
                                 const base::Uuid& tab_id) const;

  // Adds the first row and its group in one model mutation. Existing groups
  // receive a fully-bound row in one AddTab mutation. A remotely deleted group
  // is never resurrected under its old GUID.
  std::optional<base::Uuid> AddRow(const base::Uuid& space_id,
                                   const std::string& space_name,
                                   const GURL& url,
                                   const std::u16string& title,
                                   std::optional<size_t> position,
                                   const base::Uuid& tab_id);
  bool SetUnloadedFavorite(const base::Uuid& space_id,
                           const base::Uuid& saved_id,
                           std::optional<bool> favorite);
  bool RemoveRow(const base::Uuid& space_id, const base::Uuid& saved_id);
  bool BeginUnload(const base::Uuid& space_id,
                   const base::Uuid& saved_id,
                   const base::Uuid& tab_id,
                   bool favorite);
  void CommitUnload(const base::Uuid& tab_id);
  void CancelUnload(const base::Uuid& tab_id);

  // TabGroupSyncService::Observer:
  void OnInitialized() override;
  void OnWillBeDestroyed() override;
  void OnTabGroupAdded(const tab_groups::SavedTabGroup& group,
                       tab_groups::TriggerSource source) override;
  void OnTabGroupUpdated(const tab_groups::SavedTabGroup& group,
                         tab_groups::TriggerSource source) override;
  void OnTabGroupRemoved(const base::Uuid& sync_id,
                         tab_groups::TriggerSource source) override;
  void OnTabGroupMigrated(const tab_groups::SavedTabGroup& new_group,
                          const base::Uuid& old_sync_id,
                          tab_groups::TriggerSource source) override;
  void OnTabGroupsReordered(tab_groups::TriggerSource source) override;

 private:
  enum class LookupState { kAbsent, kFound, kConflict };
  struct GroupLookup {
    LookupState state = LookupState::kAbsent;
    std::optional<tab_groups::SavedTabGroup> group;
  };

  explicit TangentSavedTabBridge(Profile* profile);

  GroupLookup LookupGroupForSpace(const base::Uuid& space_id) const;
  tab_groups::SavedTabGroupModel* model() const;
  void MigrateLegacyMetadata();
  void NormalizeGroup(const tab_groups::SavedTabGroup& group);
  void NotifyChanged();

  raw_ptr<Profile> profile_;
  raw_ptr<tab_groups::TabGroupSyncService> service_ = nullptr;
  State state_ = State::kLoading;
  base::ObserverList<Observer> observers_;
  struct PendingUnload {
    base::Uuid space_id;
    base::Uuid saved_id;
    bool favorite = false;
  };
  std::map<base::Uuid, PendingUnload> pending_unloads_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_
