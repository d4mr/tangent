// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The History page's search in Chromium's history backend: what it returns,
// and how much of the history it reads for that.

#include <array>
#include <memory>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/files/scoped_temp_dir.h"
#include "base/i18n/case_conversion.h"
#include "base/memory/scoped_refptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/test/task_environment.h"
#include "base/time/time.h"
#include "components/history/core/browser/history_backend.h"
#include "components/history/core/browser/history_backend_client.h"
#include "components/history/core/browser/history_database.h"
#include "components/history/core/browser/history_database_params.h"
#include "components/history/core/browser/history_types.h"
#include "components/history/core/browser/in_memory_history_backend.h"
#include "components/query_parser/query_parser.h"
#include "components/url_formatter/url_formatter.h"
#include "components/version_info/channel.h"
#include "tangent/browser/ui/views/tangent_history_pager.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using history::HistoryBackend;
using history::QueryOptions;
using history::QueryResults;
using history::URLResult;
using query_parser::QueryParser;

class Delegate final : public HistoryBackend::Delegate {
 public:
  bool CanAddURL(const GURL& url) const override { return true; }
  void NotifyProfileError(sql::InitStatus,
                          const std::string& message) override {
    ADD_FAILURE() << message;
  }
  void SetInMemoryBackend(
      std::unique_ptr<history::InMemoryHistoryBackend>) override {}
  void NotifyFaviconsChanged(const std::set<GURL>&, const GURL&) override {}
  void NotifyURLVisited(history::VisitedURLInfo) override {}
  void NotifyURLsModified(const history::URLRows&) override {}
  void NotifyDeletions(history::DeletionInfo) override {}
  void NotifyVisitedLinksAdded(const history::HistoryAddPageArgs&) override {}
  void NotifyVisitedLinksDeleted(
      const std::vector<history::DeletedVisitedLink>&) override {}
  void NotifyKeywordSearchTermUpdated(const history::URLRow&,
                                      history::KeywordID,
                                      const std::u16string&) override {}
  void NotifyKeywordSearchTermDeleted(history::URLID) override {}
  void DBLoaded() override {}
};

class TangentHistorySearchTest : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    backend_ = base::MakeRefCounted<HistoryBackend>(
        std::make_unique<Delegate>(), nullptr,
        base::SequencedTaskRunner::GetCurrentDefault());
    backend_->Init(
        false, history::HistoryDatabaseParams(dir_.GetPath(), 0, 1,
                                              version_info::Channel::UNKNOWN));
  }

  void TearDown() override {
    backend_->Closing();
    backend_.reset();
    tasks_.RunUntilIdle();
  }

  void Add(const std::string& url,
           const std::string& title,
           base::Time visit,
           bool hidden = false) {
    history::URLRow row((GURL(url)));
    row.set_title(base::UTF8ToUTF16(title));
    row.set_last_visit(visit);
    row.set_hidden(hidden);
    rows_.push_back(std::move(row));
  }
  void Save() {
    backend_->AddPagesWithDetails(rows_, history::SOURCE_BROWSED);
    rows_.clear();
  }

  // How many rows `search` split into words.
  template <typename Search>
  size_t RowsSplit(Search search) {
    const size_t before = backend_->db()->text_rows_split_for_testing();
    search();
    return backend_->db()->text_rows_split_for_testing() - before;
  }

  static QueryOptions FirstPage() {
    return TangentHistoryPager().BeginQuery(/*keep_depth=*/false);
  }

  // What a search has to return: each visible visit, newest first, whose page
  // Chromium's own parser says matches.
  QueryResults Expected(const std::u16string& text, const QueryOptions& page) {
    query_parser::QueryNodeVector nodes;
    QueryParser::ParseQueryNodes(text, query_parser::MatchingAlgorithm::DEFAULT,
                                 &nodes);
    QueryOptions everything = page;
    everything.max_count = 0;
    std::vector<URLResult> matches;
    bool has_more = false;
    for (const URLResult& visit : backend_->QueryHistory({}, everything)) {
      query_parser::QueryWordVector words;
      const std::u16string url = base::UTF8ToUTF16(visit.url().spec());
      QueryParser::ExtractQueryWords(base::i18n::ToLower(url), &words);
      if (url.find(u"xn--") != std::u16string::npos) {
        QueryParser::ExtractQueryWords(
            url_formatter::IDNToUnicode(visit.url().GetHost()), &words);
      }
      QueryParser::ExtractQueryWords(base::i18n::ToLower(visit.title()),
                                     &words);
      if (visit.hidden() || !QueryParser::DoesQueryMatch(words, nodes)) {
        continue;
      }
      if (static_cast<int>(matches.size()) == page.max_count) {
        has_more = true;
        break;
      }
      matches.push_back(visit);
    }
    QueryResults results;
    results.SetURLResults(std::move(matches));
    results.set_has_more_results(has_more);
    return results;
  }

  base::test::TaskEnvironment tasks_;
  base::ScopedTempDir dir_;
  scoped_refptr<HistoryBackend> backend_;
  history::URLRows rows_;
  // Noon, so that a few hours either way are the same day.
  const base::Time noon_ = base::Time::Now().LocalMidnight() - base::Hours(12);
};

std::string Site(int i) {
  return "https://site" + base::NumberToString(i) + ".test/";
}

TEST_F(TangentHistorySearchTest, FindsEveryPageOfMatchesInOrder) {
  // Each title is on the pages at its own spacing, so some words fill a page
  // from the newest visits and others are only in old ones.
  const std::pair<int, std::string> titles[] = {
      {2, "GitHub pull request"},
      {7, "River and the Lantern"},
      {11, "Don't stop: under_score a.b 3.14 x-ray"},
      {13, "Погода в Москве"},
      {17, "東京の天気"},
      {19, "Café MÜNCHEN"},
      {23, "서울 날씨"},
      {29, "İstanbul \u212Aelvin"},
      {31, "g"},
      {997, "Zyzzyva"},
  };
  for (int i = 0; i < 1300; ++i) {
    std::string title = "Page";
    for (const auto& [spacing, words] : titles) {
      if (i % spacing == spacing - 1) {
        title += " " + words;
      }
    }
    const base::Time visit = noon_ - base::Minutes(7 * i);
    Add(Site(i) + (i % 5 ? "" : "Mixed/Path?q=caf%C3%A9"), title, visit,
        /*hidden=*/i % 101 == 0);
    if (i % 3 == 0) {
      // The same page twice more: on that day, and days before.
      Add(rows_.back().url().spec(), title, visit - base::Seconds(30));
      Add(rows_.back().url().spec(), title, visit - base::Hours(75));
    }
  }
  Add("https://xn--mnchen-3ya.test/", "Host", noon_ - base::Days(12));
  Save();

  for (const char* text : {"g",
                           "gi",
                           "git",
                           "GitHub",
                           "github river",
                           "pull lantern",
                           "riv",
                           "\"and the lantern\"",
                           "\"the lan\"",
                           "\"github pull",
                           "don't",
                           "score",
                           "under_score",
                           "a.b",
                           "3.14",
                           "ray",
                           "москв",
                           "Погода",
                           "天気",
                           "天",
                           "caf",
                           "café",
                           "münchen",
                           "mün",
                           "서울",
                           "서",
                           "istanbul",
                           "İstanbul",
                           "kelvin",
                           "zyzzyva",
                           "zyz",
                           "mixed",
                           "q",
                           "c3",
                           "site25",
                           "test",
                           "xn",
                           "nothing",
                           " ",
                           "\"",
                           "-",
                           "ﬁ"}) {
    for (const int page_size : {1, 100, 1000}) {
      QueryOptions page = FirstPage();
      page.max_count = page_size;
      // Three pages, each from where the last one ended.
      for (int number = 0; number < 3; ++number) {
        SCOPED_TRACE(testing::Message()
                     << text << ", " << page_size << " rows, page " << number);
        const std::u16string query = base::UTF8ToUTF16(text);
        const QueryResults expected = Expected(query, page);
        const QueryResults results = backend_->QueryHistory(query, page);
        ASSERT_EQ(results.size(), expected.size());
        EXPECT_EQ(results.has_more_results(), expected.has_more_results());
        for (size_t i = 0; i < results.size(); ++i) {
          ASSERT_EQ(results[i].url(), expected[i].url());
          ASSERT_EQ(results[i].title(), expected[i].title());
          ASSERT_EQ(results[i].visit_id(), expected[i].visit_id());
        }
        if (!results.has_more_results()) {
          break;
        }
        page.end_time = results.back().visit_time();
      }
    }
  }
}

// The same search, answered from all URLs. Every page of these tests is in
// ".test", and a search with a host doesn't take the way by the newest visits.
QueryOptions FromAllUrls(QueryOptions options) {
  options.hostname_suffix = "test";
  return options;
}

TEST_F(TangentHistorySearchTest, RandomHistoriesGiveTheRowsOfAFullSearch) {
  const std::array<std::string, 24> words = {
      "river", "River",       "RIVERS",   "riv",    "lantern",  "GitHub",
      "g",     "I",           "İstanbul", "ıstan",  "istanbul", "café",
      "CAFÉ",  "München",     "straße",   "Погода", "ПОГОДА",   "東京の天気",
      "서울",  "\u212Aelvin", "100%",     "a_b",    "%",        "*"};
  for (const uint64_t seed : {1u, 2u, 3u, 4u, 5u, 6u}) {
    // The same histories and searches on every run.
    uint64_t state = seed;
    const auto below = [&state](size_t n) {
      state = state * 6364136223846793005u + 1442695040888963407u;
      return static_cast<size_t>(state >> 33) % n;
    };
    const std::string shared = words[below(words.size())];
    const auto text = [&](size_t count) {
      std::string joined;
      for (size_t i = 0; i < count; ++i) {
        joined += below(6) ? " " : "";
        joined += below(5) ? words[below(words.size())] : shared;
      }
      return joined;
    };
    // Some histories have times to the hour, so many visits are at one time.
    const base::TimeDelta step =
        seed % 2 ? base::Hours(1) : base::Microseconds(1);
    std::vector<GURL> added;
    for (int i = 0; i < 1500; ++i) {
      const std::string url = "https://" +
                              (below(9) ? "h" + base::NumberToString(below(40))
                                        : std::string("xn--mnchen-3ya")) +
                              ".test/" + base::NumberToString(i) + "/" +
                              (below(3) ? "" : text(1));
      const std::string title = text(below(4));
      const bool hidden = !below(15);
      for (size_t visits = 1 + below(4); visits > 0; --visits) {
        const base::Time time = noon_ -
                                base::Seconds(below(20 * 24 * 60 * 60)) -
                                base::Microseconds(below(1000000));
        Add(url, title,
            base::Time::UnixEpoch() +
                (time - base::Time::UnixEpoch()).FloorToMultiple(step),
            hidden);
      }
      added.push_back(rows_.back().url());
    }
    Save();
    std::vector<GURL> removed;
    for (const GURL& url : added) {
      if (!below(10)) {
        removed.push_back(url);
      }
    }
    backend_->DeleteURLs(removed);

    for (int search = 0; search < 60; ++search) {
      std::string typed = below(2) ? shared : text(1 + below(2));
      if (!below(5)) {
        typed = "\"" + typed + "\"";
      }
      QueryOptions page;
      page.max_count = std::array{1, 5, 20, 100, 1000}[below(5)];
      page.duplicate_policy =
          std::array{QueryOptions::REMOVE_ALL_DUPLICATES,
                     QueryOptions::REMOVE_DUPLICATES_PER_DAY,
                     QueryOptions::KEEP_ALL_DUPLICATES}[below(3)];
      if (!below(4)) {
        page.begin_time = noon_ - base::Days(1 + below(20));
      }
      if (!below(4)) {
        page.end_time = noon_ - base::Days(below(20));
      }
      const std::u16string query = base::UTF8ToUTF16(typed);
      for (int number = 0; number < 3; ++number) {
        SCOPED_TRACE(testing::Message()
                     << "seed " << seed << ", " << typed << ", "
                     << page.max_count << " rows, page " << number);
        const QueryResults all =
            backend_->QueryHistory(query, FromAllUrls(page));
        const QueryResults expected = Expected(query, page);
        const QueryResults results = backend_->QueryHistory(query, page);
        ASSERT_EQ(results.size(), all.size());
        ASSERT_EQ(results.size(), expected.size());
        ASSERT_EQ(results.has_more_results(), all.has_more_results());
        ASSERT_EQ(results.has_more_results(), expected.has_more_results());
        for (size_t i = 0; i < results.size(); ++i) {
          ASSERT_EQ(results[i].visit_id(), all[i].visit_id());
          ASSERT_EQ(results[i].url(), all[i].url());
          ASSERT_EQ(results[i].title(), all[i].title());
          // The parser's list may have visits at one time in another order.
          ASSERT_EQ(results[i].visit_time(), expected[i].visit_time());
        }
        if (!results.has_more_results()) {
          break;
        }
        page.end_time = results.back().visit_time();
      }
    }
    backend_->DeleteURLs(added);
  }
}

TEST_F(TangentHistorySearchTest, ACommonWordIsReadFromTheNewestVisits) {
  // "River" is on every page, "Lantern" on one in ten.
  for (int i = 0; i < 10000; ++i) {
    Add(Site(i), i % 10 ? "River" : "River Lantern", noon_ - base::Minutes(i));
  }
  Save();

  for (const char16_t* text : {u"river", u"lantern"}) {
    QueryResults results;
    EXPECT_LE(
        RowsSplit([&] { results = backend_->QueryHistory(text, FirstPage()); }),
        400u);
    EXPECT_EQ(results.size(), 100u);
    EXPECT_TRUE(results.has_more_results());
  }
}

TEST_F(TangentHistorySearchTest, ASmallHistoryIsReadOnce) {
  // Too few for the newest visits to be worth a try: each row is split once.
  for (int i = 0; i < 500; ++i) {
    Add(Site(i), "River", noon_ - base::Minutes(i));
  }
  Save();

  EXPECT_EQ(RowsSplit([&] { backend_->QueryHistory(u"river", FirstPage()); }),
            500u);
}

TEST_F(TangentHistorySearchTest, AWordOnlyInTheNewestVisitsSoonReadsAll) {
  // Too few matches for a page, however far back the search goes.
  for (int i = 0; i < 4000; ++i) {
    Add(Site(i), i < 90 ? "River" : "Page", noon_ - base::Minutes(i));
  }
  Save();

  QueryResults results;
  EXPECT_LE(RowsSplit([&] {
              results = backend_->QueryHistory(u"river", FirstPage());
            }),
            4u * 90u);
  EXPECT_EQ(results.size(), 90u);
  EXPECT_FALSE(results.has_more_results());
}

TEST_F(TangentHistorySearchTest, VisitsAtOneTimeKeepTheOrderOfAFullSearch) {
  // Two hundred pages an hour, as after an import with coarse times.
  for (int i = 0; i < 3000; ++i) {
    Add(Site(i), "River", noon_ - base::Hours(i / 200));
  }
  Save();

  const QueryResults results = backend_->QueryHistory(u"river", FirstPage());
  const QueryResults all =
      backend_->QueryHistory(u"river", FromAllUrls(FirstPage()));
  ASSERT_EQ(results.size(), 100u);
  ASSERT_EQ(all.size(), 100u);
  for (size_t i = 0; i < results.size(); ++i) {
    EXPECT_EQ(results[i].visit_id(), all[i].visit_id());
  }
}

TEST_F(TangentHistorySearchTest, ARareWordSplitsOnlyRowsThatHaveIt) {
  for (int i = 0; i < 5000; ++i) {
    Add(Site(i),
        i == 4000 ? "Zyzzyva"
        : i % 2   ? "Page"
                  : "Страница",
        noon_ - base::Minutes(i));
  }
  Save();

  for (const char16_t* text : {u"zyzzyva", u"z", u"Москва"}) {
    EXPECT_LE(RowsSplit([&] { backend_->QueryHistory(text, FirstPage()); }),
              1u);
  }
  EXPECT_EQ(backend_->QueryHistory(u"zyzzyva", FirstPage()).size(), 1u);
}

}  // namespace
}  // namespace tangent
