// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/history_recorder.h"
#include "tangent/browser/sync/sync_test_support.h"

#include <sys/resource.h>

#include <algorithm>
#include <set>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/logging.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/test/bind.h"
#include "base/test/metrics/histogram_tester.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "components/history/core/browser/expire_history_backend.h"
#include "components/history/core/browser/history_backend.h"
#include "components/history/core/browser/history_backend_client.h"
#include "components/history/core/browser/history_constants.h"
#include "components/history/core/browser/history_database_params.h"
#include "components/history/core/browser/in_memory_history_backend.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "sql/database.h"
#include "sql/statement.h"

namespace history {

// Stop at the same boundaries that HistoryBackend commits. Closing the
// backend commits just that work without running the next deletion batch.
class HistoryRecorderTestPeer {
 public:
  static void Record(HistoryRecorder& recorder, DeletionTimeRange range) {
    recorder.Record({}, range);
  }
  static bool Apply(HistoryRecorder& recorder,
                    const char* url,
                    base::Time begin,
                    base::Time end) {
    return recorder.Apply({{GURL(url)}, begin, end});
  }
};

}  // namespace history

namespace tangent::sync_test {
namespace {

using history::HistoryBackend;
using history::HistoryRecorder;
using syncer::HISTORY;
using syncer::PREFERENCES;
extern "C" size_t sync_test_device(const Account*, char*, size_t);

constexpr char kPage[] = "https://page.example/";
constexpr char kOther[] = "https://other.example/";
constexpr char kReferrer[] = "https://referrer.example/";

class Delegate final : public HistoryBackend::Delegate {
 public:
  explicit Delegate(std::vector<history::DeletionInfo>& deletions)
      : deletions_(deletions) {}
  bool CanAddURL(const GURL& url) const override {
    return url.SchemeIsHTTPOrHTTPS();
  }
  void NotifyProfileError(sql::InitStatus,
                          const std::string& message) override {
    ADD_FAILURE() << message;
  }
  void SetInMemoryBackend(
      std::unique_ptr<history::InMemoryHistoryBackend>) override {}
  void NotifyFaviconsChanged(const std::set<GURL>&, const GURL&) override {}
  void NotifyURLVisited(history::VisitedURLInfo) override {}
  void NotifyURLsModified(const history::URLRows&) override {}
  void NotifyDeletions(history::DeletionInfo deletion) override {
    deletions_->push_back(std::move(deletion));
  }
  void NotifyVisitedLinksAdded(const history::HistoryAddPageArgs&) override {}
  void NotifyVisitedLinksDeleted(
      const std::vector<history::DeletedVisitedLink>&) override {}
  void NotifyKeywordSearchTermUpdated(const history::URLRow&,
                                      history::KeywordID,
                                      const std::u16string&) override {}
  void NotifyKeywordSearchTermDeleted(history::URLID) override {}
  void DBLoaded() override {}

 private:
  const raw_ref<std::vector<history::DeletionInfo>> deletions_;
};

class HistoryConnection : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    account.reset(
        sync_test_new(dir.GetPath().AppendASCII("sync").value().c_str()));
    Open();
  }
  void TearDown() override { Close(); }

  void Open() {
    std::string id(128, '\0');
    size_t size = sync_test_device(account.get(), id.data(), id.size());
    ASSERT_LE(size, id.size());
    device = id.substr(0, size);
    const auto path = dir.GetPath().AppendASCII(device);
    ASSERT_TRUE(base::CreateDirectory(path));
    backend = base::MakeRefCounted<HistoryBackend>(
        std::make_unique<Delegate>(deletions), nullptr,
        base::SequencedTaskRunner::GetCurrentDefault());
    backend->Init(false, history::HistoryDatabaseParams(
                             path, 0, 1, version_info::Channel::UNKNOWN));
    recorder = HistoryRecorder::From(*backend);
    ASSERT_TRUE(recorder);
    ASSERT_TRUE(recorder->Prepare("one"));
    ASSERT_FALSE(recorder->change_processor()->GetError());
  }

  void Stop() {
    observed = nullptr;
    connection.reset();
    tasks.RunUntilIdle();
    delivered = false;
  }
  void Close() {
    Stop();
    recorder = nullptr;
    if (backend) {
      backend->Closing();
      backend.reset();
    }
    tasks.RunUntilIdle();
  }
  void Restart() {
    Close();
    sync_test_restart(account.get(), false);
    Open();
  }
  void SwitchMac() {
    Close();
    sync_test_flush(account.get());
    if (!peer) {
      peer.reset(sync_test_peer(
          account.get(), dir.GetPath().AppendASCII("peer").value().c_str()));
    } else {
      sync_test_restart(peer.get(), false);
    }
    peer.swap(account);
    Open();
  }
  void Start(syncer::DataType type = HISTORY, bool active = true) {
    Stop();
    if (type == HISTORY && active) {
      backend->SetSyncTransportState(
          syncer::SyncService::TransportState::ACTIVE);
    }
    auto delegate = base::BindLambdaForTesting([this, type]() {
      return type == HISTORY
                 ? backend->GetHistorySyncControllerDelegate()
                 : recorder->change_processor()->GetControllerDelegate();
    });
    auto controller = std::make_unique<syncer::DataTypeController>(
        type,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(), delegate),
        nullptr);
    auto trace = std::make_unique<Observed>(SyncChannel::Create(
        *sync_test_port(account.get()), kProfile, type,
        type == HISTORY ? 0 : HistoryRecorder::kDeletionStore));
    observed = trace.get();
    connection = std::make_unique<SyncConnection>(
        std::move(controller), std::move(trace), device,
        base::BindLambdaForTesting(
            [this](SyncConnection::Result result, std::string error) {
              EXPECT_EQ(result, SyncConnection::Result::kDelivered) << error;
              delivered = true;
              if (waiting) {
                std::move(waiting).Run();
              }
            }),
        base::BindLambdaForTesting(
            [this](int64_t before, SyncConnection::Page reply) {
              const auto start = base::TimeTicks::Now();
              recorder->List(before, std::move(reply));
              if (!pages) {
                first_duration = base::TimeTicks::Now() - start;
              }
              if (first_page) {
                std::move(first_page).Run();
              }
              ++pages;
              longest = std::max(longest, base::TimeTicks::Now() - start);
            }));
    connection->Start();
  }

  void Wait() {
    if (!delivered) {
      base::RunLoop loop;
      waiting = loop.QuitClosure();
      loop.Run();
    }
    tasks.RunUntilIdle();
    delivered = false;
  }
  void Sync(syncer::DataType type = HISTORY) {
    Start(type);
    Wait();
  }

  void Visit(base::Time time, const char* url = kPage, bool redirect = false) {
    history::HistoryAddPageArgs args;
    args.time = time;
    args.context_id = 1;
    args.nav_entry_id = ++nav;
    args.url = GURL(url);
    args.transition = ui::PAGE_TRANSITION_TYPED;
    args.title = u"Résumé";
    args.referrer = GURL(kReferrer);
    if (redirect) {
      args.redirects = {GURL(kOther), args.url};
    }
    backend->AddPage(args);
    backend->UpdateWithPageEndTime(1, nav, args.url,
                                   time + base::Milliseconds(42));
  }

  history::QueryURLAndVisitsResult Read(const char* url = kPage) {
    return backend->QueryURLAndVisits(
        GURL(url), history::VisitQuery404sPolicy::kInclude404s);
  }
  std::set<base::Time> Times(const char* url = kPage) {
    std::set<base::Time> result;
    for (const auto& row : Read(url).visits) {
      result.insert(row.visit_time);
    }
    return result;
  }
  int Pending() {
    sql::Statement count(backend->GetDBForTesting().GetUniqueStatement(
        "SELECT count(*) FROM tangent_history_deletions"));
    EXPECT_TRUE(count.Step());
    return count.ColumnInt(0);
  }
  void Clear() {
    backend->ExpireHistoryBetween({}, std::nullopt, {}, {}, true);
  }

  base::test::TaskEnvironment tasks;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(30)};
  base::ScopedTempDir dir;
  AccountPtr account{nullptr, sync_test_drop};
  AccountPtr peer{nullptr, sync_test_drop};
  std::string device;
  std::vector<history::DeletionInfo> deletions;
  scoped_refptr<HistoryBackend> backend;
  raw_ptr<HistoryRecorder> recorder = nullptr;
  std::unique_ptr<SyncConnection> connection;
  raw_ptr<Observed> observed = nullptr;
  bool delivered = false;
  base::OnceClosure waiting;
  int nav = 0;
  base::OnceClosure first_page;
  size_t pages = 0;
  base::TimeDelta first_duration;
  base::TimeDelta longest;
  const base::Time at = base::Time::Now() - base::Hours(6);
};

TEST_F(HistoryConnection, OnlyActiveTransportRecordsNewVisits) {
  backend->SetSyncTransportState(syncer::SyncService::TransportState::DISABLED);
  Start(HISTORY, false);
  Wait();
  Visit(at);
  tasks.RunUntilIdle();
  EXPECT_TRUE(observed->commits.empty());
  backend->SetSyncTransportState(syncer::SyncService::TransportState::ACTIVE);
  Visit(at + base::Minutes(1));
  Wait();
  ASSERT_EQ(observed->commits.size(), 1u);
  const auto& data = observed->commits.front().specifics().history();
  EXPECT_EQ(data.originator_cache_guid(), device);
  EXPECT_EQ(
      data.visit_time_windows_epoch_micros(),
      (at + base::Minutes(1)).ToDeltaSinceWindowsEpoch().InMicroseconds());
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 1u);
}

TEST_F(HistoryConnection, EarlierVisitsAndRedirectsRoundTrip) {
  Visit(at - base::Days(91));
  Visit(at, kPage, true);
  Sync();
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 1u);
  EXPECT_GT(pages, 0u);
  const auto origin = device;
  SwitchMac();
  Sync();
  EXPECT_TRUE(observed->commits.empty());
  const auto page = Read();
  ASSERT_EQ(page.visits.size(), 1u);
  EXPECT_EQ(page.row.title(), u"Résumé");
  const auto& last = page.visits.front();
  EXPECT_EQ(last.originator_cache_guid, origin);
  EXPECT_EQ(last.visit_time, at);
  EXPECT_EQ(last.visit_duration, base::Milliseconds(42));
  EXPECT_TRUE(
      ui::PageTransitionCoreTypeIs(last.transition, ui::PAGE_TRANSITION_TYPED));
  EXPECT_TRUE(last.transition & ui::PAGE_TRANSITION_SERVER_REDIRECT);
  const auto redirect = Read(kOther);
  ASSERT_EQ(redirect.visits.size(), 1u);
  EXPECT_EQ(last.referring_visit, redirect.visits.front().visit_id);
  EXPECT_EQ(redirect.visits.front().external_referrer_url, GURL(kReferrer));
  Restart();
  pages = 0;
  Sync();
  EXPECT_EQ(pages, 0u);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(Read().visits.size(), 1u);
}

TEST_F(HistoryConnection, EmptySyncDatabaseWaitsForAccountDeletions) {
  Visit(at);
  Sync();
  SwitchMac();
  Visit(at + base::Minutes(1), kOther);
  Visit(at + base::Minutes(2), kReferrer);
  Sync();
  SwitchMac();
  Sync();
  ASSERT_EQ(Read().visits.size(), 1u);
  ASSERT_EQ(Read(kOther).visits.size(), 1u);
  ASSERT_EQ(Read(kReferrer).visits.size(), 1u);

  SwitchMac();
  Sync(PREFERENCES);
  Stop();
  backend->DeleteURL(GURL(kOther));
  Sync(PREFERENCES);
  SwitchMac();
  // The browser still has the stale page. Losing the account database
  // invalidates the saved marker and requires a complete read before listing.
  sync_test_restart(account.get(), true);
  ASSERT_EQ(Read(kOther).visits.size(), 1u);
  pages = 0;
  Sync();
  EXPECT_GT(pages, 0u);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 2u);
  Sync(PREFERENCES);
  EXPECT_TRUE(Read(kOther).visits.empty());
  EXPECT_EQ(Read().visits.size(), 1u);
  EXPECT_EQ(Read(kReferrer).visits.size(), 1u);
  EXPECT_EQ(Pending(), 0);
  sync_test_flush(account.get());
  SwitchMac();
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 2u);
  EXPECT_TRUE(Read(kOther).visits.empty());
}

// Fails until History is asked whether the visit is still there before it
// is put back. That check is not built: the case needs a client redirect
// into an excluded page during a rejoin and shows one visit twice.
TEST_F(HistoryConnection,
       DISABLED_RecoverySkipsAnUnlistedRedirectStillInHistory) {
  const auto missing = at - base::Seconds(1);
  Visit(missing, kOther);
  Visit(at);
  Sync();
  Stop();
  sync_test_flush(account.get());
  ASSERT_EQ(sync_test_count(account.get(), "visit"), 2u);

  // A client redirect takes the chain end off the original page. History
  // keeps it, but omits the whole chain from sync because it ends in a blob.
  history::HistoryAddPageArgs redirect;
  redirect.time = at + base::Seconds(1);
  redirect.context_id = 1;
  redirect.nav_entry_id = nav;
  redirect.referrer = GURL(kPage);
  redirect.url = GURL("blob:https://page.example/temporary");
  redirect.redirects = {redirect.referrer, redirect.url};
  redirect.transition = ui::PageTransitionFromInt(
      ui::PAGE_TRANSITION_LINK | ui::PAGE_TRANSITION_CLIENT_REDIRECT);
  redirect.did_replace_entry = true;
  backend->AddPage(redirect);
  const auto original = Read();
  ASSERT_EQ(original.visits.size(), 1u);
  ASSERT_FALSE(original.visits[0].transition & ui::PAGE_TRANSITION_CHAIN_END);

  // Expiration leaves the other visit genuinely missing on this device.
  backend->ExpireHistoryBetween({GURL(kOther)}, std::nullopt, missing, at,
                                false);
  ASSERT_TRUE(Read(kOther).visits.empty());
  sync_test_restart(account.get(), true);
  Sync();
  EXPECT_EQ(Times(kOther), std::set<base::Time>{missing});
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 2u);
  const auto kept = Read();
  ASSERT_EQ(kept.visits.size(), 1u);
  EXPECT_EQ(kept.visits[0].visit_id, original.visits[0].visit_id);
  EXPECT_TRUE(ui::PageTransitionTypeIncludingQualifiersIs(
      kept.visits[0].transition, original.visits[0].transition));
}

TEST_F(HistoryConnection, ChangedCacheGuidKeepsForeignVisits) {
  Visit(at);
  Sync();
  SwitchMac();
  Sync();
  ASSERT_EQ(Read().visits.size(), 1u);
  Stop();
  device = "replacement-device";
  Start();
  // Inspect the effect of clearing metadata before a fresh join can hide it.
  base::RunLoop loop;
  observed->pause_request = SyncChannel::Request::kStart;
  observed->reached = loop.QuitClosure();
  loop.Run();
  tasks.RunUntilIdle();
  EXPECT_EQ(Read().visits.size(), 1u);
  EXPECT_TRUE(observed->commits.empty());
}

TEST_F(HistoryConnection, SimultaneousVisitsHaveSeparateOrigins) {
  Visit(at);
  Sync();
  SwitchMac();
  Visit(at);
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 2u);
  EXPECT_EQ(Read().visits.size(), 2u);
  SwitchMac();
  Sync();
  EXPECT_EQ(Read().visits.size(), 2u);
}

TEST_F(HistoryConnection, JoiningNeverExportsEarlierDeletions) {
  Visit(at);
  Sync();
  SwitchMac();
  Visit(at - base::Minutes(1));
  backend->DeleteURL(GURL(kPage));
  Clear();
  Restart();
  EXPECT_EQ(Pending(), 0);
  Sync(PREFERENCES);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 0u);
  Sync();
  EXPECT_EQ(Times(), std::set<base::Time>{at});
}

TEST_F(HistoryConnection, EmptyLocalRangeStillCoversAnotherDevice) {
  const auto end = base::Time::FromMillisecondsSinceUnixEpoch(
                       at.InMillisecondsSinceUnixEpoch()) +
                   base::Minutes(1);
  Sync(PREFERENCES);
  Stop();
  backend->ExpireHistoryBetween({}, std::nullopt, at - base::Minutes(1), end,
                                true);
  Restart();
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 1u);
  SwitchMac();
  Visit(at);
  Visit(end, kOther);
  Sync(PREFERENCES);
  EXPECT_TRUE(Read().visits.empty());
  EXPECT_EQ(Read(kOther).visits.size(), 1u);
  EXPECT_EQ(Pending(), 0);
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 1u);
}

TEST_F(HistoryConnection, MissingAndPresentPagesAreRecordedOnceEach) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  backend->DeleteURLs({GURL(kPage), GURL(kOther)});
  EXPECT_EQ(Pending(), 2);
  backend->DeleteURL(GURL(kReferrer));
  EXPECT_EQ(Pending(), 3);
  Restart();
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 3u);
  EXPECT_EQ(Pending(), 0);
}

TEST_F(HistoryConnection, MissingPagesCannotReconstructDeletionScope) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  ASSERT_TRUE(recorder->Prepare("two"));
  backend->DeleteURL(GURL(kPage));
  Restart();
  EXPECT_TRUE(Read().visits.empty());
  EXPECT_EQ(Pending(), 0);
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  backend->DeleteURL(GURL(kPage));
  Restart();
  EXPECT_TRUE(Read().visits.empty());
  EXPECT_EQ(Pending(), 1);
}

TEST_F(HistoryConnection, PermanentSignOutRetiresOnlyThatMembership) {
  Sync(PREFERENCES);
  Stop();
  backend->DeleteURL(GURL(kPage));
  ASSERT_EQ(Pending(), 1);
  Restart();
  ASSERT_EQ(Pending(), 1);
  ASSERT_TRUE(recorder->Prepare("two"));
  EXPECT_EQ(Pending(), 0);
  backend->DeleteURL(GURL(kOther));
  Sync(PREFERENCES);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 0u);
  backend->DeleteURL(GURL(kOther));
  Wait();
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 1u);
}

TEST_F(HistoryConnection, DisconnectedRecorderRetiresOnlyAfterConfirmation) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  Visit(at + base::Minutes(1), kOther);
  backend->DeleteURLs({GURL(kPage), GURL(kOther)});
  ASSERT_EQ(Pending(), 2);
  Restart();
  Start(PREFERENCES);
  base::RunLoop loop;
  observed->pause_reply = SyncChannel::Reply::kCommitted;
  observed->reached = loop.QuitClosure();
  loop.Run();
  EXPECT_EQ(Pending(), 2);
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 2u);
  std::move(observed->paused).Run();
  Wait();
  EXPECT_EQ(Pending(), 0);
  Restart();
  Sync(PREFERENCES);
  EXPECT_TRUE(observed->commits.empty());
}

TEST_F(HistoryConnection, AfterProcessorErrorAndLostAccountFile) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  Visit(at + base::Seconds(1), kOther);
  backend->DeleteURL(GURL(kPage));
  recorder->change_processor()->ReportError(
      {FROM_HERE, syncer::ModelError::Type::kHistoryDatabaseError});
  backend->DeleteURL(GURL(kOther));
  ASSERT_EQ(Pending(), 2);
  Close();
  sync_test_restart(account.get(), true);
  Open();
  ASSERT_EQ(Pending(), 2);
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 2u);
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 2u);
  EXPECT_EQ(Pending(), 0);
}

TEST_F(HistoryConnection, RestartBeforeClearHistory) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  Visit(at, kOther);
  history::HistoryRecorderTestPeer::Record(
      *recorder, history::DeletionTimeRange::AllTime());
  ASSERT_EQ(Pending(), 1);
  ASSERT_EQ(Read().visits.size(), 1u);
  Restart();
  EXPECT_TRUE(Read().visits.empty());
  EXPECT_TRUE(Read(kOther).visits.empty());
  ASSERT_EQ(Pending(), 1);

  // Reopening again before confirmation must keep a later visit, even
  // when the wire format rounds the end of the clear to milliseconds.
  base::Time later;
  {
    sql::Statement row(backend->GetDBForTesting().GetUniqueStatement(
        "SELECT cutoff FROM tangent_history_deletions"));
    ASSERT_TRUE(row.Step());
    later = row.ColumnTime(0) + base::Microseconds(1);
  }
  Visit(later);
  Restart();
  EXPECT_EQ(Times(), std::set<base::Time>{later});
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 1u);
  EXPECT_EQ(Pending(), 0);
  EXPECT_EQ(Times(), std::set<base::Time>{later});
}

TEST_F(HistoryConnection, RestartBetweenHistoryBatches) {
  Sync(PREFERENCES);
  Stop();
  const auto begin = base::Time::FromMillisecondsSinceUnixEpoch(
      at.InMillisecondsSinceUnixEpoch());
  const auto end = begin + base::Minutes(1);
  Visit(begin - base::Milliseconds(1));
  for (size_t i = 0; i <= history::internal::kMaxVisitsToExpirePerBatch; ++i) {
    Visit(begin + base::Milliseconds(i));
  }
  Visit(end);
  history::HistoryRecorderTestPeer::Record(
      *recorder, history::DeletionTimeRange(begin, end));
  ASSERT_TRUE(backend->expire_backend()->ExpireSomeHistoryBetween(
      {}, std::nullopt, begin, end, true));
  ASSERT_EQ(Read().visits.size(), 3u);
  Restart();
  EXPECT_EQ(Times(), (std::set<base::Time>{begin - base::Milliseconds(1), end}));
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 1u);
  EXPECT_EQ(Pending(), 0);
  SwitchMac();
  Visit(begin);
  Visit(end);
  Sync(PREFERENCES);
  EXPECT_EQ(Times(), std::set<base::Time>{end});
}

TEST_F(HistoryConnection, OneRequestSpanningMultipleExpirationBatches) {
  const auto end = base::Time::FromMillisecondsSinceUnixEpoch(
                       at.InMillisecondsSinceUnixEpoch()) +
                   base::Seconds(2);
  Sync(PREFERENCES);
  Stop();
  for (int i = 0; i < 1001; ++i) {
    Visit(at + base::Milliseconds(i));
  }
  backend->ExpireHistoryBetween({GURL(kPage), GURL(kOther)}, std::nullopt, at,
                                end, true);
  ASSERT_TRUE(Read().visits.empty());
  ASSERT_EQ(Pending(), 2);
  Restart();
  Sync(PREFERENCES);
  EXPECT_EQ(observed->commits.size(), 2u);
  SwitchMac();
  for (int i = 0; i < 1001; ++i) {
    Visit(at + base::Milliseconds(i));
  }
  Visit(end);
  Visit(at, kOther);
  Sync(PREFERENCES);
  EXPECT_EQ(Times(), std::set<base::Time>{end});
  EXPECT_TRUE(Read(kOther).visits.empty());
  EXPECT_EQ(Pending(), 0);
}

TEST_F(HistoryConnection, ExpirationAndForeignCleanupAreNotDirectives) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  Visit(at + base::Hours(1));
  backend->ExpireHistoryBetween({}, std::nullopt, at, at + base::Minutes(1),
                                false);
  auto rest = Read();
  ASSERT_EQ(rest.visits.size(), 1u);
  ASSERT_TRUE(backend->RemoveVisits(
      rest.visits, history::DeletionInfo::Reason::kDeleteAllForeignVisits));
  Restart();
  EXPECT_EQ(Pending(), 0);
  Sync(PREFERENCES);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 0u);
}

TEST_F(HistoryConnection, PageCutoffAndNoVisitTombstones) {
  Visit(at);
  Sync();
  SwitchMac();
  Sync();
  ASSERT_EQ(Read().visits.size(), 1u);
  Sync(PREFERENCES);
  Stop();
  backend->DeleteURL(GURL(kPage));
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  EXPECT_EQ(Pending(), 0);
  ASSERT_EQ(observed->commits.size(), 1u);
  const auto& wire = observed->commits.front();
  EXPECT_TRUE(
      wire.specifics().preference().name().starts_with("visits-deleted\n"));
  const auto later =
      base::Time::FromMillisecondsSinceUnixEpoch(wire.mtime() + 1);
  SwitchMac();
  Visit(later);
  Sync(PREFERENCES);
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(Times(), std::set<base::Time>{later});
  EXPECT_EQ(Pending(), 0);
  Start();
  observed->incoming = base::BindLambdaForTesting([] {
    ADD_FAILURE() << "A removed visit must never reach the history processor";
  });
  Wait();
  EXPECT_EQ(Times(), std::set<base::Time>{later});
  for (const auto& commit : observed->commits) {
    EXPECT_FALSE(commit.deleted());
  }
}

TEST_F(HistoryConnection, UrlAndRangeIntersectEvenForLateArrivals) {
  const auto before = at - base::Minutes(2);
  const auto after = at + base::Minutes(2);
  const auto other = at + base::Seconds(1);
  Visit(before);
  Visit(at);
  Visit(after);
  Visit(other, kOther);
  Sync();
  SwitchMac();
  Sync();
  ASSERT_EQ(Read().visits.size(), 3u);
  Sync(PREFERENCES);
  Stop();
  backend->ExpireHistoryBetween({GURL(kPage)}, std::nullopt,
                                at - base::Minutes(1), at + base::Minutes(1),
                                true);
  Restart();
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  ASSERT_EQ(Pending(), 0);
  SwitchMac();
  Sync(PREFERENCES);
  EXPECT_EQ(Times(), (std::set<base::Time>{before, after}));
  EXPECT_EQ(Times(kOther), std::set<base::Time>{other});
  EXPECT_EQ(Pending(), 0);
  const auto late = at + base::Seconds(2);
  const auto json = std::string("{\"url\":\"https://page.example/\",\"at\":") +
                    base::NumberToString(late.InMillisecondsSinceUnixEpoch()) +
                    ",\"via\":\"typed\",\"device\":\"late\"}";
  sync_test_change(account.get(), "visit",
                   "00000000-0000-4000-8000-000000000044", json.c_str());
  sync_test_flush(account.get());
  // Three surviving records plus the other device's late arrival.
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 4u);
  Sync();
  EXPECT_EQ(Times(), (std::set<base::Time>{before, after}));
  EXPECT_EQ(Times(kOther), std::set<base::Time>{other});
}

// The recorder finds the visits of one address by address. Chromium finds the
// same ones by time. Everything else has to be equal.
class RemovedAddress : public HistoryConnection,
                       public testing::WithParamInterface<bool> {
 protected:
  void SetUp() override {
    HistoryConnection::SetUp();
    Sync(PREFERENCES);
    Stop();
  }
  void Remove(const char* url, base::Time begin, base::Time end) {
    deletions.clear();
    if (GetParam()) {
      ASSERT_TRUE(
          history::HistoryRecorderTestPeer::Apply(*recorder, url, begin, end));
    } else {
      backend->expire_backend()->ExpireHistoryBetween({GURL(url)}, std::nullopt,
                                                      begin, end, false);
    }
    EXPECT_EQ(Pending(), 0);
    for (const auto& deletion : deletions) {
      // Not a removal by the user, which would also clear tabs and sessions.
      EXPECT_TRUE(deletion.is_from_expiration());
      EXPECT_EQ(deletion.deletion_reason(),
                history::DeletionInfo::Reason::kOther);
      EXPECT_EQ(deletion.restrict_urls(), std::set<GURL>{GURL(url)});
    }
  }
};

TEST_P(RemovedAddress, KeepsVisitsOutsideTheRange) {
  const auto before = at - base::Microseconds(1);
  const auto end = at + base::Minutes(10);
  const auto other = at + base::Minutes(2);
  Visit(before);
  Visit(at);
  Visit(at + base::Minutes(1), kPage, true);
  Visit(other, kOther);
  Visit(end);
  Remove(kPage, at, end);
  EXPECT_EQ(Times(), (std::set<base::Time>{before, end}));
  EXPECT_EQ(Times(kOther), std::set<base::Time>{other});
  EXPECT_EQ(Read().row.visit_count(), 2);
  EXPECT_EQ(Read().row.last_visit(), end);
  ASSERT_EQ(deletions.size(), 1u);
  EXPECT_EQ(deletions[0].time_range().begin(), at);
  EXPECT_EQ(deletions[0].time_range().end(), end);
  // Two visits, and the redirect that led to one of them.
  EXPECT_EQ(deletions[0].deleted_visit_ids().size(), 3u);
  EXPECT_TRUE(deletions[0].deleted_rows().empty());
}

TEST_P(RemovedAddress, RemovesThePageWithItsLastVisit) {
  Visit(at);
  Visit(at, kOther);
  Remove(kPage, {}, at + base::Microseconds(1));
  EXPECT_FALSE(Read().success);
  EXPECT_EQ(Times(kOther), std::set<base::Time>{at});
  ASSERT_EQ(deletions.size(), 1u);
  EXPECT_FALSE(deletions[0].IsAllHistory());
  ASSERT_EQ(deletions[0].deleted_rows().size(), 1u);
  EXPECT_EQ(deletions[0].deleted_rows()[0].url(), GURL(kPage));
}

TEST_P(RemovedAddress, NothingToRemove) {
  backend->AddPageNoVisitForBookmark(GURL(kOther), u"Bookmark");
  Visit(at);
  Remove(kReferrer, {}, base::Time::Now());
  EXPECT_TRUE(deletions.empty());
  Remove(kOther, {}, base::Time::Now());
  EXPECT_TRUE(deletions.empty());
  EXPECT_TRUE(Read(kOther).success);
  Remove(kPage, {}, at);
  EXPECT_TRUE(deletions.empty());
  EXPECT_EQ(Times(), std::set<base::Time>{at});
}

TEST_P(RemovedAddress, FiveThousandVisits) {
  const auto end = at + base::Milliseconds(5000);
  for (int i = 0; i <= 5000; ++i) {
    Visit(at + base::Milliseconds(i));
  }
  Remove(kPage, {}, end);
  EXPECT_EQ(Times(), std::set<base::Time>{end});
  EXPECT_EQ(Read().row.visit_count(), 1);
  size_t removed = 0;
  for (const auto& deletion : deletions) {
    removed += deletion.deleted_visit_ids().size();
  }
  EXPECT_EQ(removed, 5000u);
}

INSTANTIATE_TEST_SUITE_P(Route, RemovedAddress, testing::Bool());

TEST_F(HistoryConnection, RemovingAnAddressDoesNotReadOtherVisits) {
  constexpr int kOthers = 2000;
  for (int i = 0; i < kOthers; ++i) {
    Visit(at + base::Milliseconds(i), kOther);
  }
  Visit(at);
  // SQLite's own count of the steps its statements took.
  base::HistogramTester steps;
  ASSERT_TRUE(history::HistoryRecorderTestPeer::Apply(*recorder, kPage, {},
                                                      base::Time::Now()));
  EXPECT_TRUE(Read().visits.empty());
  const auto count = steps.GetTotalSum("Sql.Statement.History.VMSteps");
  EXPECT_GT(count, 0);
  EXPECT_LT(count, kOthers);
}

TEST_F(HistoryConnection, ClearWhileAnIncomingBatchIsHeld) {
  Visit(at);
  Sync();
  SwitchMac();
  Sync(PREFERENCES);
  Stop();
  Start();
  base::RunLoop loop;
  observed->pause_reply = SyncChannel::Reply::kUpdates;
  observed->reached = loop.QuitClosure();
  loop.Run();
  ASSERT_TRUE(observed->paused);
  Clear();
  ASSERT_EQ(Pending(), 1);
  std::move(observed->paused).Run();
  Wait();
  EXPECT_TRUE(Read().visits.empty());
  Restart();
  ASSERT_EQ(Pending(), 1);
  Sync(PREFERENCES);
  EXPECT_EQ(Pending(), 0);
  SwitchMac();
  Sync(PREFERENCES);
  EXPECT_TRUE(Read().visits.empty());
}

class HeldHistory : public HistoryConnection,
                    public testing::WithParamInterface<std::pair<bool, bool>> {};

TEST_P(HeldHistory, RemovalBeatsAnIncomingBatch) {
  const auto [url, range] = GetParam();
  const auto outside = at - base::Hours(2);
  const auto other = at + base::Seconds(1);
  Visit(outside);
  Visit(at);
  Visit(other, kOther);
  Sync();
  SwitchMac();
  Sync(PREFERENCES);
  Start();
  base::RunLoop loop;
  observed->pause_reply = SyncChannel::Reply::kUpdates;
  observed->reached = loop.QuitClosure();
  loop.Run();
  ASSERT_TRUE(observed->paused);
  if (range) {
    std::set<GURL> urls;
    if (url)
      urls.insert(GURL(kPage));
    backend->ExpireHistoryBetween(urls, std::nullopt, at - base::Minutes(1),
                                  at + base::Minutes(1), true);
  } else {
    backend->DeleteURL(GURL(kPage));
  }
  EXPECT_EQ(Pending(), 1);
  std::move(observed->paused).Run();
  Wait();
  std::set<base::Time> expected, unrelated;
  if (range)
    expected.insert(outside);
  if (url)
    unrelated.insert(other);
  EXPECT_EQ(Times(), expected);
  EXPECT_EQ(Times(kOther), unrelated);
}

INSTANTIATE_TEST_SUITE_P(
    Scope,
    HeldHistory,
    testing::Values(std::pair(true, false), std::pair(false, true),
                    std::pair(true, true)));

TEST_F(HistoryConnection, IgnoreInvalidUrlsInAnOtherwiseValidRemoval) {
  Sync(PREFERENCES);
  Stop();
  backend->DeleteURLs({GURL(), GURL(kPage)});
  EXPECT_FALSE(recorder->change_processor()->GetError());
  EXPECT_EQ(Pending(), 1);
  backend->DeleteURL(GURL(kOther));
  EXPECT_EQ(Pending(), 2);
}

class HistoryStop : public HistoryConnection,
                    public testing::WithParamInterface<Cut> {
 protected:
  void Interrupt() {
    if (GetParam() == Cut::kAfterGive) {
      Wait();
    } else {
      base::RunLoop loop;
      PauseAt(*observed, GetParam());
      observed->reached = loop.QuitClosure();
      loop.Run();
      ASSERT_TRUE(observed->paused);
    }
    Restart();
  }
};

TEST_P(HistoryStop, DeleteOnce) {
  Sync(PREFERENCES);
  Stop();
  Visit(at);
  backend->DeleteURL(GURL(kPage));
  Start(PREFERENCES);
  Interrupt();
  const bool replay = GetParam() == Cut::kBeforeCommit ||
                      GetParam() == Cut::kBeforeConfirmation;
  EXPECT_EQ(Pending(), replay ? 1 : 0);
  Sync(PREFERENCES);
  EXPECT_EQ(Pending(), 0);
  EXPECT_EQ(observed->commits.size(), replay ? 1u : 0u);
  EXPECT_EQ(sync_test_count(account.get(), "visits-deleted"), 1u);
}

TEST_P(HistoryStop, VisitOnce) {
  Sync();
  Visit(at);
  Interrupt();
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 1u);
  EXPECT_EQ(Read().visits.size(), 1u);
}

INSTANTIATE_TEST_SUITE_P(Recovery,
                         HistoryStop,
                         testing::Values(Cut::kBeforeCommit,
                                         Cut::kBeforeConfirmation,
                                         Cut::kAfterConfirmation,
                                         Cut::kBeforeGive,
                                         Cut::kAfterGive));

TEST_F(HistoryConnection, OnlyTheFirstPageCommitsEarlierVisits) {
  // History holds an exclusive lock. Open the files a restart would see,
  // copied on the backend sequence while no other task can write them.
  auto check_stored = [&](int expected) {
    const auto path =
        dir.GetPath().AppendASCII(device).Append(history::kHistoryFilename);
    base::ScopedTempDir copy;
    ASSERT_TRUE(copy.CreateUniqueTempDir());
    const auto saved = copy.GetPath().Append(history::kHistoryFilename);
    ASSERT_TRUE(base::CopyFile(path, saved));
    for (auto sidecar :
         {sql::Database::JournalPath, sql::Database::WriteAheadLogPath}) {
      if (base::PathExists(sidecar(path))) {
        ASSERT_TRUE(base::CopyFile(sidecar(path), sidecar(saved)));
      }
    }
    sql::Database db("History");
    ASSERT_TRUE(db.Open(saved));
    sql::Statement count(db.GetUniqueStatement("SELECT count(*) FROM visits"));
    ASSERT_TRUE(count.Step());
    EXPECT_EQ(count.ColumnInt(0), expected);
  };
  Visit(at);
  check_stored(0);
  first_page = base::BindLambdaForTesting([&] {
    check_stored(1);
    Visit(at + base::Seconds(1), kOther);
  });
  Sync();
  ASSERT_GE(pages, 2u);
  EXPECT_EQ(Times(kOther), std::set<base::Time>{at + base::Seconds(1)});
  check_stored(1);
}

TEST_F(HistoryConnection, InterruptedListingStartsOver) {
  for (int i = 0; i < 130; ++i) {
    Visit(at + base::Seconds(i));
  }
  Start();
  base::RunLoop loop;
  first_page = base::BindLambdaForTesting([&] {
    observed->pause_reply = SyncChannel::Reply::kList;
    observed->reached = loop.QuitClosure();
  });
  loop.Run();
  ASSERT_EQ(sync_test_count(account.get(), "visit"), 64u);
  Restart();
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 130u);
}

TEST_F(HistoryConnection, FiftyThousandEarlierVisits) {
  base::test::ScopedRunLoopTimeout join_timeout(FROM_HERE, base::Minutes(5));
  for (int i = 0; i < 50000; ++i) {
    Visit(at - base::Seconds(i));
  }
  struct rusage prior{}, after{};
  ASSERT_EQ(getrusage(RUSAGE_SELF, &prior), 0);
  const auto start = base::TimeTicks::Now();
  Sync();
  const auto elapsed = base::TimeTicks::Now() - start;
  ASSERT_EQ(getrusage(RUSAGE_SELF, &after), 0);
  LOG(INFO) << "History join: " << elapsed.InMilliseconds() << " ms, " << pages
            << " pages, first " << first_duration.InMicroseconds()
            << " us, longest " << longest.InMicroseconds()
            << " us, peak RSS " << prior.ru_maxrss << " -> " << after.ru_maxrss
            << " bytes";
  EXPECT_GE(pages, 782u);
  EXPECT_EQ(sync_test_count(account.get(), "visit"), 50000u);
}

}  // namespace
}  // namespace tangent::sync_test
