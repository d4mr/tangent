// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_

#include <cstddef>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_service_observer.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/ui/views/tangent_history_pager.h"

namespace content {
class NavigationHandle;
class WebContents;
}  // namespace content

namespace history {
class QueryResults;
}

class Profile;

namespace tangent {

class TangentBrowserView;

// What the History pages of one Tangent window's tabs list (tangent://history,
// which GPUI draws), split off TangentBrowserView (the ReadingListBridge shape:
// owned unique_ptr, raw_ptr back-reference). A query is one tab's and reads
// that tab's profile, whatever the window shows by the time it is answered; a
// window has one at a time. Reloading the tab runs it again.
// `history_query` runs a HistoryService::QueryHistory (empty text = most
// recent) whose async result callback pushes set_history; `history_open` opens
// the URL in a new tab of the active space; `history_delete` DeleteURLs then
// reads the loaded rows again. Queries are cancelable (prior in-flight query
// cancelled on each new one, and when the tab is gone) via
// history_task_tracker_.
// `history_query` with `more` loads the next older page through
// TangentHistoryPager, and each push is the whole loaded window under the same
// generation, with the pager's has_more fact.
//
// The loaded rows are read again as HistoryService reports visits and titles,
// from any window, tab or device. A list that is scrolled away from its top, or
// whose tab is hidden, waits (`history_follow`), so that nothing moves under
// what someone reads; what was deleted leaves at once wherever they are.
//
// Tabs that were archived are TabArchive's facts. They are joined onto the
// loaded rows at each push, so paging never sees them; with `archived` the
// rows are TabArchive's alone and HistoryService isn't asked. A change of the
// archive pushes again.
class TangentHistoryController : public TabArchive::Observer,
                                 public history::HistoryServiceObserver,
                                 public content::WebContentsObserver {
 public:
  explicit TangentHistoryController(TangentBrowserView* view);
  TangentHistoryController(const TangentHistoryController&) = delete;
  TangentHistoryController& operator=(const TangentHistoryController&) = delete;
  ~TangentHistoryController() override;

  // Only the originating pane's navigation stack, nearest entry first.
  // The view resolves the targeted pane again on selection.
  base::ListValue NavigationEntries(content::WebContents* page,
                                    int request,
                                    bool dark_background,
                                    bool forward);
  void ChooseNavigationEntry(content::WebContents* page,
                             int request,
                             int entry_id);

  // `page` is the tab that shows History. `generation` names the query; the
  // push answering it echoes it.
  void HandleHistoryQuery(content::WebContents* page,
                          const std::string& text,
                          uint64_t generation,
                          bool archived = false);
  // Loads the next older page of the current query. A request for a
  // superseded generation, or while a page is in flight, is dropped. While
  // the loaded rows are read again, it follows that.
  void HandleHistoryLoadMore(uint64_t generation);
  // Whether the page is shown with its list at the top.
  void HandleHistoryFollow(uint64_t generation, bool following);
  // Brings back the archived tab, or opens `url` if `archived` names none.
  void HandleHistoryOpen(const std::string& url, const std::string& archived);
  // Removes every visit to `urls`, or, where only archived tabs are listed,
  // those `tabs` and every visit to their pages.
  void HandleHistoryDelete(const base::ListValue& urls,
                           const base::ListValue& tabs,
                           uint64_t generation);

  // The query's tab is gone. Cancels any in-flight HistoryService query (the
  // StopPaletteAutocomplete precedent) and stops following history and the
  // archive.
  void HandleHistoryClosed();

  // TabArchive::Observer:
  void OnTabArchiveChanged() override;
  void OnTabArchiveShutdown() override;

  // history::HistoryServiceObserver:
  void OnURLVisited(history::HistoryService* history,
                    const history::VisitedURLInfo& visit) override;
  void OnURLsModified(history::HistoryService* history,
                      const history::URLRows& changed) override;
  void OnHistoryDeletions(history::HistoryService* history,
                          const history::DeletionInfo& deletion) override;
  void HistoryServiceBeingDeleted(history::HistoryService* history) override;

  // content::WebContentsObserver, of the query's tab:
  void DidFinishNavigation(content::NavigationHandle* navigation) override;
  void WebContentsDestroyed() override;

 private:
  enum class Query { kFirstPage, kOlderPage, kRefresh };
  // The profile of the query's tab, or null without one.
  Profile* profile() const;
  // Reads the current query's first page.
  void Start();
  void RunQuery(Profile* profile,
                history::QueryOptions options,
                uint64_t generation,
                Query query);
  void OnHistoryQueryComplete(uint64_t generation,
                              Query query,
                              history::QueryResults results);

  bool Lists(const GURL& url) const;
  // HistoryService has something newer than what is loaded, or, with `gone`,
  // no longer has something that is.
  void FallBehind(bool gone = false);
  // Soon reads the loaded rows again if they are behind and may move. Any
  // number of visits make one read, and none is asked for before the last is
  // answered.
  void CatchUp();
  void Refresh();
  void StopFollowingHistory();

  void ObserveArchive(TabArchive* archive);
  // Everything loaded for the current query.
  void Push();
  // The archived tabs of the current query and page, and whether there are
  // more.
  std::vector<const ArchivedTab*> MatchingTabs(bool* has_more) const;
  void OnRestored(bool opened);
  void OnTabsRemoved(bool saved);

  raw_ptr<TangentBrowserView> view_;

  base::WeakPtr<content::WebContents> nav_page_;
  int nav_request_ = 0;
  int nav_origin_ = 0;
  int nav_step_ = -1;
  std::vector<int> nav_ids_;

  // Cancels the prior in-flight HistoryService query on each new query and
  // when its tab is gone. `history_query_text_` is the current search text,
  // retained so a delete can re-run the same query to reconcile the pushed
  // result set.
  base::CancelableTaskTracker history_task_tracker_;
  std::u16string history_query_text_;
  // The generation of the current query.
  uint64_t query_generation_ = 0;
  TangentHistoryPager pager_;
  base::ScopedObservation<history::HistoryService,
                          history::HistoryServiceObserver>
      history_observation_{this};
  base::OneShotTimer catch_up_;
  // The list is at its top; each new query's starts there.
  bool following_ = true;
  bool behind_ = false;
  bool gone_ = false;
  // The query that isn't answered yet.
  std::optional<Query> under_way_;
  // An older page was asked for while the loaded rows were read again.
  bool more_after_refresh_ = false;
  raw_ptr<TabArchive> archive_ = nullptr;
  bool archived_only_ = false;
  size_t archived_limit_ = TangentHistoryPager::kPageSize;

  base::WeakPtrFactory<TangentHistoryController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
