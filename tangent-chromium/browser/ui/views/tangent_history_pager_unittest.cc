// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_history_pager.h"

#include <string>
#include <utility>
#include <vector>

#include "base/strings/string_number_conversions.h"
#include "base/time/time.h"
#include "components/history/core/browser/history_types.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent {
namespace {

// Noon, so a few minutes either way stays on one local day.
base::Time Noon() {
  return base::Time::Now().LocalMidnight() + base::Hours(12);
}

history::URLResult Visit(const std::string& host, base::Time time) {
  return history::URLResult(GURL("https://" + host + ".test/"), time);
}

history::QueryResults Page(std::vector<history::URLResult> visits,
                           bool reached_beginning) {
  history::QueryResults results;
  results.SetURLResults(std::move(visits));
  results.set_has_more_results(!reached_beginning);
  return results;
}

// `count` distinct URLs, newest first, one second apart, ending at `newest`.
std::vector<history::URLResult> Visits(int count,
                                       base::Time newest,
                                       const std::string& prefix = "site") {
  std::vector<history::URLResult> visits;
  for (int i = 0; i < count; ++i) {
    visits.push_back(
        Visit(prefix + base::NumberToString(i), newest - base::Seconds(i)));
  }
  return visits;
}

TEST(TangentHistoryPagerTest, FirstPageIsBoundedAndNewestFirst) {
  TangentHistoryPager pager;
  const history::QueryOptions options = pager.BeginQuery();

  EXPECT_EQ(options.max_count, TangentHistoryPager::kPageSize);
  EXPECT_EQ(options.duplicate_policy,
            history::QueryOptions::REMOVE_DUPLICATES_PER_DAY);
  EXPECT_TRUE(options.end_time.is_null());
  EXPECT_FALSE(pager.has_more());
  EXPECT_FALSE(pager.NextPage());
}

TEST(TangentHistoryPagerTest, NextPageStartsWhereTheLastOneEnded) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  history::QueryResults first = Page(Visits(3, noon), false);
  pager.AcceptPage(first);

  ASSERT_TRUE(pager.has_more());
  const std::optional<history::QueryOptions> next = pager.NextPage();
  ASSERT_TRUE(next);
  EXPECT_EQ(next->end_time, noon - base::Seconds(2));
  EXPECT_EQ(next->max_count, TangentHistoryPager::kPageSize);
}

TEST(TangentHistoryPagerTest, PagesAccumulateInOrderUntilTheBeginning) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  history::QueryResults first = Page(Visits(2, noon, "new"), false);
  pager.AcceptPage(first);
  history::QueryResults second =
      Page(Visits(2, noon - base::Minutes(5), "old"), true);
  pager.AcceptPage(second);

  ASSERT_EQ(pager.rows().size(), 4u);
  EXPECT_EQ(pager.rows()[0].url.host(), "new0.test");
  EXPECT_EQ(pager.rows()[3].url.host(), "old1.test");
  EXPECT_FALSE(pager.has_more());
  EXPECT_FALSE(pager.NextPage());
}

TEST(TangentHistoryPagerTest, TheSeamBetweenPagesKeepsOneEntryPerUrlPerDay) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  std::vector<history::URLResult> newer;
  newer.push_back(Visit("repeat", noon));
  history::QueryResults first = Page(std::move(newer), false);
  pager.AcceptPage(first);

  std::vector<history::URLResult> older;
  older.push_back(Visit("repeat", noon - base::Minutes(1)));
  older.push_back(Visit("other", noon - base::Minutes(2)));
  history::QueryResults second = Page(std::move(older), true);
  pager.AcceptPage(second);

  ASSERT_EQ(pager.rows().size(), 2u);
  EXPECT_EQ(pager.rows()[0].visit_time, noon) << "the latest visit is kept";
  EXPECT_EQ(pager.rows()[1].url.host(), "other.test");
}

TEST(TangentHistoryPagerTest, TheSameUrlOnAnotherDayIsItsOwnEntry) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  std::vector<history::URLResult> visits;
  visits.push_back(Visit("repeat", noon));
  visits.push_back(Visit("repeat", noon - base::Days(2)));
  history::QueryResults page = Page(std::move(visits), true);
  pager.AcceptPage(page);

  EXPECT_EQ(pager.rows().size(), 2u);
}

TEST(TangentHistoryPagerTest, APageThatDoesNotAdvanceStopsPaging) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  history::QueryResults first = Page(Visits(1, noon), false);
  pager.AcceptPage(first);
  ASSERT_TRUE(pager.has_more());

  history::QueryResults stuck = Page(Visits(1, noon), false);
  pager.AcceptPage(stuck);

  EXPECT_FALSE(pager.has_more()) << "an unmoved cursor would loop forever";
}

TEST(TangentHistoryPagerTest, AnEmptyPageEndsPaging) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  history::QueryResults empty = Page({}, false);
  pager.AcceptPage(empty);

  EXPECT_FALSE(pager.has_more());
  EXPECT_FALSE(pager.NextPage());
}

TEST(TangentHistoryPagerTest, TheLoadedWindowIsBounded) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  history::QueryResults huge =
      Page(Visits(TangentHistoryPager::kMaxRows + 50, noon), false);
  pager.AcceptPage(huge);

  EXPECT_EQ(pager.rows().size(), TangentHistoryPager::kMaxRows);
  EXPECT_FALSE(pager.has_more());
  EXPECT_FALSE(pager.NextPage());
}

TEST(TangentHistoryPagerTest, ALastPageNeverOverfillsTheWindow) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  history::QueryResults almost =
      Page(Visits(TangentHistoryPager::kMaxRows - 10, Noon()), false);
  pager.AcceptPage(almost);

  const std::optional<history::QueryOptions> next = pager.NextPage();
  ASSERT_TRUE(next);
  EXPECT_EQ(next->max_count, 10);
}

TEST(TangentHistoryPagerTest, ARefreshKeepsTheDepthTheUserHadLoaded) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  const base::Time noon = Noon();
  history::QueryResults page = Page(Visits(250, noon), false);
  pager.AcceptPage(page);

  const history::QueryOptions refresh = pager.Refresh();

  EXPECT_EQ(refresh.max_count, 250);
  EXPECT_TRUE(refresh.end_time.is_null()) << "a refresh reads from the top";
  EXPECT_EQ(pager.rows().size(), 250u) << "shown until the answer is here";

  // Two new visits, one of them to a page that was listed already.
  std::vector<history::URLResult> visits = Visits(248, noon);
  visits.erase(visits.begin() + 5);
  visits.insert(visits.begin(), Visit("site5", noon + base::Seconds(1)));
  visits.insert(visits.begin(), Visit("new", noon + base::Seconds(2)));
  history::QueryResults answer = Page(std::move(visits), false);
  pager.AcceptRefresh(answer);
  ASSERT_EQ(pager.rows().size(), 249u);
  EXPECT_EQ(pager.rows()[0].url.host(), "new.test");
  EXPECT_EQ(pager.rows()[1].url.host(), "site5.test");
  const std::optional<history::QueryOptions> next = pager.NextPage();
  ASSERT_TRUE(next);
  EXPECT_EQ(next->end_time, noon - base::Seconds(247));
}

TEST(TangentHistoryPagerTest, ARefreshThatFindsNothingLeavesNothing) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  history::QueryResults page = Page(Visits(3, Noon()), false);
  pager.AcceptPage(page);
  history::QueryResults answer = Page({}, true);
  pager.AcceptRefresh(answer);
  EXPECT_TRUE(pager.rows().empty());
  EXPECT_FALSE(pager.NextPage());
}

TEST(TangentHistoryPagerTest, ANewSearchForgetsEverything) {
  TangentHistoryPager pager;
  pager.BeginQuery();
  history::QueryResults page = Page(Visits(250, Noon()), false);
  pager.AcceptPage(page);

  const history::QueryOptions search = pager.BeginQuery();

  EXPECT_EQ(search.max_count, TangentHistoryPager::kPageSize);
  EXPECT_TRUE(pager.rows().empty());
  EXPECT_FALSE(pager.has_more());
}

}  // namespace
}  // namespace tangent
