// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_PAGER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_PAGER_H_

#include <cstddef>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/time/time.h"
#include "components/history/core/browser/history_types.h"
#include "url/gurl.h"

namespace tangent {

// The history panel's loaded window over one search. HistoryService is the
// authority for visits; this is a disposable projection of the pages asked for
// so far, and it decides only what to ask for next.
//
// A later page starts where the last one ended (`end_time` is exclusive when
// newest-first), so each page is strictly older and paging always terminates.
// HistoryService removes duplicates per (URL, day) inside one query only, so
// the seam between two pages is deduplicated here. The window is bounded: it
// never holds more than kMaxRows.
class TangentHistoryPager {
 public:
  static constexpr int kPageSize = 100;
  static constexpr size_t kMaxRows = 1000;

  struct Row {
    GURL url;
    std::u16string title;
    base::Time visit_time;
  };

  TangentHistoryPager();
  TangentHistoryPager(const TangentHistoryPager&) = delete;
  TangentHistoryPager& operator=(const TangentHistoryPager&) = delete;
  ~TangentHistoryPager();

  // Forgets every loaded row and returns the options for a first page.
  history::QueryOptions BeginQuery();

  // The options for reading what is loaded again: from the newest visit, and
  // as deep as now, so a panel someone scrolled doesn't collapse. The rows
  // stay until AcceptRefresh, as they are what the panel shows.
  history::QueryOptions Refresh() const;

  // The options for the next older page; nullopt when there is none.
  std::optional<history::QueryOptions> NextPage() const;

  // Takes one page the HistoryService answered, in its newest-first order.
  void AcceptPage(history::QueryResults& results);
  // Takes the answer to Refresh() in place of every loaded row.
  void AcceptRefresh(history::QueryResults& results);

  const std::vector<Row>& rows() const { return rows_; }
  bool has_more() const { return has_more_; }

 private:
  void Forget();
  history::QueryOptions OptionsFor(int max_count) const;

  std::vector<Row> rows_;
  // (spec, local midnight): chrome://history's one entry per URL per day,
  // held across pages.
  std::set<std::pair<std::string, base::Time>> seen_;
  // The oldest visit any page has returned: the next page's exclusive end.
  std::optional<base::Time> oldest_visit_;
  bool has_more_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_HISTORY_PAGER_H_
