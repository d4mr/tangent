// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_history_pager.h"

#include <algorithm>

namespace tangent {

TangentHistoryPager::TangentHistoryPager() = default;
TangentHistoryPager::~TangentHistoryPager() = default;

history::QueryOptions TangentHistoryPager::OptionsFor(int max_count) const {
  history::QueryOptions options;
  options.max_count = max_count;
  // chrome://history's rule: one entry per (url, day), keeping the latest
  // visit, so GPUI's `id("hist-{days_ago}-{url}")` stays unique per bucket.
  options.duplicate_policy = history::QueryOptions::REMOVE_DUPLICATES_PER_DAY;
  return options;
}

void TangentHistoryPager::Forget() {
  rows_.clear();
  seen_.clear();
  oldest_visit_.reset();
  has_more_ = false;
}

history::QueryOptions TangentHistoryPager::BeginQuery() {
  Forget();
  return OptionsFor(kPageSize);
}

history::QueryOptions TangentHistoryPager::Refresh() const {
  return OptionsFor(static_cast<int>(
      std::clamp(rows_.size(), static_cast<size_t>(kPageSize), kMaxRows)));
}

std::optional<history::QueryOptions> TangentHistoryPager::NextPage() const {
  if (!has_more_ || !oldest_visit_) {
    return std::nullopt;
  }
  history::QueryOptions options = OptionsFor(
      static_cast<int>(std::min(static_cast<size_t>(kPageSize),
                                kMaxRows - rows_.size())));
  options.end_time = *oldest_visit_;
  return options;
}

void TangentHistoryPager::AcceptRefresh(history::QueryResults& results) {
  Forget();
  AcceptPage(results);
}

void TangentHistoryPager::AcceptPage(history::QueryResults& results) {
  const std::optional<base::Time> previous_oldest = oldest_visit_;
  for (const history::URLResult& result : results) {
    const base::Time visit = result.visit_time();
    if (!oldest_visit_ || visit < *oldest_visit_) {
      oldest_visit_ = visit;
    }
    if (rows_.size() < kMaxRows &&
        seen_.emplace(result.url().spec(), visit.LocalMidnight()).second) {
      rows_.push_back({result.url(), result.title(), visit});
    }
  }
  // A page that did not move the cursor would be asked for again forever.
  const bool advanced =
      oldest_visit_ && (!previous_oldest || *oldest_visit_ < *previous_oldest);
  has_more_ = results.has_more_results() && advanced && rows_.size() < kMaxRows;
}

}  // namespace tangent
