// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVER_H_
#define TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVER_H_

#include <deque>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/power_monitor/power_observer.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "components/prefs/pref_change_registrar.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class PrefRegistrySimple;
class Profile;

namespace base {
class Clock;
template <typename T>
class NoDestructor;
}  // namespace base

namespace content {
class WebContents;
}

namespace tangent {

// How long a tab may go unused, in hours. 0 is Never. Local State: one choice
// for the browser, on this Mac.
inline constexpr char kArchiveAfterHours[] = "tangent.tab_archive.after_hours";
inline constexpr base::TimeDelta kDefaultArchiveAfter = base::Hours(12);
// When this Mac first ran a Tangent that archives. No tab counts as unused
// from before, so an update archives nothing at once.
inline constexpr char kArchiveSince[] = "tangent.tab_archive.since";
// The one-time notice: {"profile", "tabs"} until it was answered, {"done"}.
inline constexpr char kArchiveNotice[] = "tangent.tab_archive.notice";

// The one way into and out of the archive, for the timed check and for people
// (docs/tab-model.md, "Archiving unused tabs"). Into it: validate, write the
// record, and only when that is on disk close the tab through the workspace's
// close gateway. Out of it: open the pages, check they opened, remove the
// record. It never owns a live tab and keeps no list of them.
class TabArchiver : public base::PowerSuspendObserver {
 public:
  static TabArchiver* GetInstance();
  static void RegisterLocalStatePrefs(PrefRegistrySimple& registry);

  // Whether nobody used a tab for `limit`. `since` is kArchiveSince.
  static bool IsUnused(base::Time last_in_front,
                       base::Time since,
                       base::Time now,
                       base::TimeDelta limit);

  TabArchiver(const TabArchiver&) = delete;
  TabArchiver& operator=(const TabArchiver&) = delete;

  // Each regular profile's archive, for the profile's life.
  void AddArchive(TabArchive* archive);
  void RemoveArchive(TabArchive* archive);

  // Archive Tab, Archive Tabs and Archive Tabs Below. Takes the open tabs of
  // Today it can record and returns the rest (favorites, saved tabs, private
  // windows, blank pages), which the caller closes as before. If the record
  // can't be written, the tab closes like Command-W and is in Recently Closed.
  std::vector<workspace::TabTarget> ArchiveTabs(
      base::span<const workspace::TabTarget> targets);

  // Whether ArchiveTabs would take this tab now.
  bool CanArchive(const workspace::TabTarget& target) const;

  // Opens an archived row again, in its own space, or in the space
  // `viewport_id` shows if that one is gone, and shows it there. `done` hears
  // whether it opened; if not, the row is still there.
  using RestoreDone = base::OnceCallback<void(bool opened)>;
  void Restore(Profile* profile,
               const base::Uuid& id,
               const std::string& viewport_id,
               RestoreDone done = {});

  // TangentTabId's news about one tab.
  void OnTabShown();
  void OnTabStays(content::WebContents* contents);
  void OnTabIsBack(content::WebContents* contents);

  // base::PowerSuspendObserver:
  void OnResume() override;

  // Tests move the clock and run the check themselves.
  void SetClockForTesting(const base::Clock* clock);
  void CheckForTesting() { Check(); }
  bool IsIdleForTesting() const { return in_flight_.empty(); }
  bool IsTimerRunningForTesting() const { return check_timer_.IsRunning(); }
  // The longest single task that closed tabs, since the last call.
  base::TimeDelta TakeLongestCloseForTesting() {
    return std::exchange(longest_close_, base::TimeDelta());
  }

 private:
  friend class base::NoDestructor<TabArchiver>;

  enum class Cause { kUnused, kPerson };
  // One row to be: a tab, or every pane of a split.
  struct Candidate {
    Candidate();
    Candidate(Candidate&&);
    Candidate& operator=(Candidate&&);
    ~Candidate();
    std::vector<workspace::TabTarget> panes;
    ArchivedTab record;
  };
  struct Batch;

  TabArchiver();
  ~TabArchiver() override;

  std::optional<base::TimeDelta> Limit() const;
  void OnSettingChanged();
  void CheckSoon(base::TimeDelta delay);
  void Check();
  void CheckProfile(TabArchive& archive, base::Time now, base::TimeDelta limit);
  bool IsDue(content::WebContents* contents,
             base::Time now,
             base::TimeDelta limit) const;

  std::optional<Candidate> MakeCandidate(
      Browser* host,
      const std::string& space_id,
      base::span<content::WebContents* const> panes) const;
  void Archive(TabArchive& archive, std::vector<Candidate> candidates, Cause);
  void OnRecorded(std::unique_ptr<Batch> batch, bool saved);
  void CloseSome(std::unique_ptr<Batch> batch);
  void PostCloseSome(std::unique_ptr<Batch> batch);

  void OnSpaceShown(base::WeakPtr<Profile> profile,
                    ArchivedTab tab,
                    std::string space_id,
                    std::string viewport_id);
  void OpenPages(base::WeakPtr<Profile> profile,
                 ArchivedTab tab,
                 std::string space_id,
                 std::string viewport_id,
                 std::vector<workspace::TabTarget> opened);
  void FinishRestore(base::WeakPtr<Profile> profile,
                     const ArchivedTab& tab,
                     bool restored);
  // The one end of every Restore: the row may be opened again, and whoever
  // asked is told.
  void EndRestore(const base::Uuid& id, bool opened);

  void CountForNotice(TabArchive& archive, int tabs);
  void ShowNotice();
  void OnNoticeAnswered();

  raw_ptr<const base::Clock> clock_;
  std::vector<raw_ptr<TabArchive>> archives_;
  PrefChangeRegistrar setting_;
  base::RepeatingTimer check_timer_;
  base::OneShotTimer check_soon_;
  base::OneShotTimer notice_timer_;
  // Tabs between "recorded" and "closed", and rows being opened with everyone
  // who pressed them: neither may be started twice.
  std::set<base::Uuid> in_flight_;
  std::map<base::Uuid, std::vector<RestoreDone>> restoring_;
  base::TimeDelta longest_close_;
  base::WeakPtrFactory<TabArchiver> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVER_H_
