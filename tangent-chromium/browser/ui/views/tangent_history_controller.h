// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_

#include <cstddef>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/values.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/ui/views/tangent_history_pager.h"

namespace content {
class WebContents;
}

namespace history {
class QueryResults;
}

class Profile;

namespace tangent {

class TangentBrowserView;

// History browse panel for one Tangent window, split off TangentBrowserView
// (the ReadingListBridge shape: owned unique_ptr, raw_ptr back-reference).
// `history_query` runs a HistoryService::QueryHistory (empty text = most
// recent) whose async result callback pushes set_history; `history_open` opens
// the URL in a new tab of the active space; `history_delete` DeleteURLs then
// re-runs the current query. Queries are cancelable (prior in-flight query
// cancelled on each new one, and on panel close) via history_task_tracker_.
// `history_query` with `more` loads the next older page through
// TangentHistoryPager, and each push is the whole loaded window under the same
// generation, with the pager's has_more fact.
//
// Tabs that were archived are TabArchive's facts. They are joined onto the
// loaded rows at each push, so paging never sees them; with `archived` the
// rows are TabArchive's alone and HistoryService isn't asked. While the panel
// is open, a change of the archive pushes again.
class TangentHistoryController : public TabArchive::Observer {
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

  // `generation` names the query; the push answering it echoes it.
  void HandleHistoryQuery(const std::string& text,
                          uint64_t generation,
                          bool archived = false);
  // Loads the next older page of the panel's current query. A request for a
  // superseded generation, or while a page is in flight, is dropped.
  void HandleHistoryLoadMore(uint64_t generation);
  // Brings back the archived tab, or opens `url` if `archived` names none.
  void HandleHistoryOpen(const std::string& url, const std::string& archived);
  // Removes every visit to `urls`, or, where only archived tabs are listed,
  // those `tabs` and every visit to their pages.
  void HandleHistoryDelete(const base::ListValue& urls,
                           const base::ListValue& tabs,
                           uint64_t generation);
  void RebindProfile(Profile* profile);

  // Cancels any in-flight HistoryService query (the StopPaletteAutocomplete
  // precedent) and stops following the archive.
  void HandleHistoryClosed();

  // TabArchive::Observer:
  void OnTabArchiveChanged() override;
  void OnTabArchiveShutdown() override;

 private:
  void RunQuery(Profile* profile,
                history::QueryOptions options,
                uint64_t generation);
  void OnHistoryQueryComplete(uint64_t generation,
                              history::QueryResults results);

  void ObserveArchive(TabArchive* archive);
  // Everything loaded for the panel's current query.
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

  // Cancels the prior in-flight HistoryService query on each new query and on
  // panel close. `history_query_text_` is the panel's current search text,
  // retained so a delete can re-run the same query to reconcile the pushed
  // result set.
  base::CancelableTaskTracker history_task_tracker_;
  std::u16string history_query_text_;
  std::string profile_key_;
  std::string query_profile_key_;
  // The generation of the panel's current query.
  uint64_t query_generation_ = 0;
  TangentHistoryPager pager_;
  raw_ptr<TabArchive> archive_ = nullptr;
  bool archived_only_ = false;
  size_t archived_limit_ = TangentHistoryPager::kPageSize;

  base::WeakPtrFactory<TangentHistoryController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
