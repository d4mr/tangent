// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_READING_LIST_READING_LIST_BRIDGE_H_
#define TANGENT_BROWSER_READING_LIST_READING_LIST_BRIDGE_H_

#include "base/functional/callback.h"
#include "base/scoped_observation.h"
#include "components/reading_list/core/reading_list_model.h"
#include "components/reading_list/core/reading_list_model_observer.h"

class Profile;

namespace tangent {

// Observes a profile's synced ReadingListModel and drives a re-push of the full
// entry list into the GPUI chrome. One bridge per Tangent window, owned by its
// TangentBrowserView (so its observation lifetime is bounded by the window's).
//
// The model loads asynchronously from the sync DataTypeStore, so a push issued
// at window-init time can race an unloaded model and render an empty list. This
// mirrors how TangentBrowserView waits on TabGroupSyncService for saved tabs:
// `on_changed` fires from ReadingListModelLoaded once the store is ready (and,
// if the model already loaded before this bridge attached, once from the
// constructor), and again on every add / remove / read-status change via
// ReadingListDidApplyChanges.
class ReadingListBridge : public ReadingListModelObserver {
 public:
  using ChangedClosure = base::RepeatingClosure;

  // Attaches to `profile`'s ReadingListModel. `on_changed` is invoked on the UI
  // thread on load and after every entry change. Safe when `profile` has no
  // model (the bridge simply never fires).
  ReadingListBridge(Profile* profile, ChangedClosure on_changed);
  ReadingListBridge(const ReadingListBridge&) = delete;
  ReadingListBridge& operator=(const ReadingListBridge&) = delete;
  ~ReadingListBridge() override;

  // ReadingListModelObserver:
  void ReadingListModelLoaded(const ReadingListModel* model) override;
  void ReadingListDidApplyChanges(ReadingListModel* model) override;
  // The model's profile can be destroyed while this bridge is alive (the
  // window it serves presented a space whose profile was rebound or
  // deleted). Stop observing then, so destruction never touches a freed
  // model.
  void ReadingListModelBeingShutdown(const ReadingListModel* model) override;

 private:
  ChangedClosure on_changed_;
  base::ScopedObservation<ReadingListModel, ReadingListModelObserver>
      observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_READING_LIST_READING_LIST_BRIDGE_H_
