// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TAB_REPORTER_H_
#define TANGENT_BROWSER_SYNC_TAB_REPORTER_H_

#include <string>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/time/time.h"
#include "base/values.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"

namespace tangent {
struct SyncPort;

// One per permanent space host. A viewport is never an owner. Attach before
// restore and publish only after the workspace confirms the restored host.
class TabReporter final : public TabStripModelObserver {
 public:
  using Publish = base::RepeatingCallback<void(base::DictValue)>;
  TabReporter(TabStripModel& strip, std::string space, Publish publish);
  ~TabReporter() override;

  // Pass a report from Publish or {"catalog": true} after a catalog commit.
  // A waiting response needs Changed() when the space has joined.
  [[nodiscard]] static bool Submit(const SyncPort& port,
                                   base::DictValue report,
                                   Publish result);
  bool Observes(TabStripModel* strip) const { return strip_ == strip; }
  void Loaded();
  // Reports at once, also what was already reported.
  void Changed();
  void Stop();

 private:
  void OnTabStripModelChanged(TabStripModel*,
                              const TabStripModelChange&,
                              const TabStripSelectionChange&) override;
  void OnTabChangedAt(tabs::TabInterface*, TabChangeType) override;
  void OnSplitTabChanged(const SplitTabChange&) override;
  void WillCloseAllTabs(TabStripModel*) override;
  void OnTabStripModelDestroyed(TabStripModel*) override;
  // For what changes all the time. The first report after a quiet time takes a
  // second, and the next ones come every 30 seconds at most.
  void Soon();
  void Post(base::TimeDelta delay);
  void Report();
  void Send();

  raw_ptr<TabStripModel> strip_;
  const std::string space_;
  Publish publish_;
  enum class Phase { kLoading, kIdle, kPosted, kStopped };
  Phase phase_ = Phase::kLoading;
  base::TimeTicks sent_;
  base::WeakPtrFactory<TabReporter> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_TAB_REPORTER_H_
