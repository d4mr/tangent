// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TAB_REPORTER_H_
#define TANGENT_BROWSER_SYNC_TAB_REPORTER_H_

#include <cstdint>
#include <map>
#include <string>
#include <utility>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/power_monitor/power_observer.h"
#include "base/time/time.h"
#include "base/values.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "url/gurl.h"

namespace tangent {
struct SyncPort;

// One per permanent space host. A viewport is never an owner. Attach before
// restore and publish only after the workspace confirms the restored host.
class TabReporter final : public TabStripModelObserver,
                          public base::PowerSuspendObserver {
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
  // Reports in this turn.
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
  void OnSuspend() override;
  // For a title or an icon. Some pages change theirs every second.
  void Retitled();
  void Post(base::TimeDelta delay);
  void Report();
  void Send();

  raw_ptr<TabStripModel> strip_;
  const std::string space_;
  Publish publish_;
  // kPosted reports in this turn, and kHeld within 30 seconds.
  enum class Phase { kLoading, kIdle, kHeld, kPosted, kStopped };
  Phase phase_ = Phase::kLoading;
  base::TimeTicks sent_;
  base::TimeTicks settled_;
  // The address of each tab in the last report, and the name a person gave it.
  using Named = std::pair<GURL, std::u16string>;
  static Named NameOf(const tabs::TabInterface& tab);
  std::map<int32_t, Named> named_;
  base::WeakPtrFactory<TabReporter> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_TAB_REPORTER_H_
