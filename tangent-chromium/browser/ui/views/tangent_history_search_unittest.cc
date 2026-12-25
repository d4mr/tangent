// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The History page's search in Chromium's history backend: what it returns,
// and how much of the history it reads for that.

#include <memory>
#include <set>
#include <string>
#include <string_view>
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

TEST_F(TangentHistorySearchTest, ACommonWordIsReadFromTheNewestVisits) {
  // "River" is on every page, "Lantern" on one in twenty.
  for (int i = 0; i < 10000; ++i) {
    Add(Site(i), i % 20 ? "River" : "River Lantern", noon_ - base::Minutes(i));
  }
  Save();

  for (const char16_t* text : {u"river", u"lantern"}) {
    QueryResults results;
    EXPECT_LE(
        RowsSplit([&] { results = backend_->QueryHistory(text, FirstPage()); }),
        text == std::u16string_view(u"river") ? 1000u : 250u);
    EXPECT_EQ(results.size(), 100u);
    EXPECT_TRUE(results.has_more_results());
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
