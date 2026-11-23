// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_

#include <string>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/task/cancelable_task_tracker.h"
#include "tangent/browser/ui/views/tangent_history_pager.h"

namespace history {
class QueryResults;
}

class Profile;

namespace tangent {

class TangentBrowserView;

class TangentHistoryController {
 public:
  explicit TangentHistoryController(TangentBrowserView* view);
  TangentHistoryController(const TangentHistoryController&) = delete;
  TangentHistoryController& operator=(const TangentHistoryController&) = delete;
  ~TangentHistoryController();

  // `generation` names the query; the push answering it echoes it.
  void HandleHistoryQuery(const std::string& text, uint64_t generation);
  // Loads the next older page of the panel's current query. A request for a
  // superseded generation, or while a page is in flight, is dropped.
  void HandleHistoryLoadMore(uint64_t generation);
  void HandleHistoryOpen(const std::string& url);
  void HandleHistoryDelete(const std::string& url);
  void RebindProfile(Profile* profile);

  // Panel closed: cancel any in-flight HistoryService query (the
  // StopPaletteAutocomplete precedent).
  void CancelPendingQuery();

 private:
  void RunQuery(Profile* profile,
                history::QueryOptions options,
                uint64_t generation);
  void OnHistoryQueryComplete(uint64_t generation,
                              history::QueryResults results);

  raw_ptr<TangentBrowserView> view_;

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

  base::WeakPtrFactory<TangentHistoryController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_CONTROLLER_H_
