// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/crash/crash_report_store.h"

#include <memory>
#include <optional>
#include <utility>
#include <vector>

#include "base/files/scoped_temp_dir.h"
#include "base/time/time.h"
#include "tangent/browser/crash/made_up_crash.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/crashpad/crashpad/client/crash_report_database.h"
#include "third_party/crashpad/crashpad/client/settings.h"

namespace tangent::crash {
namespace {

using crashpad::CrashReportDatabase;
using crashpad::UUID;
using testing::ElementsAre;
using testing::IsEmpty;
using testing::SizeIs;

// The store and a second pair of hands on the same database: what the crash
// handler does, and what it finds there.
class CrashReportStoreTest : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    handler_ = CrashReportDatabase::Initialize(database());
    ASSERT_TRUE(handler_);
  }

  base::FilePath database() const { return dir_.GetPath().Append("Crashpad"); }

  UUID Crash(MadeUpCrash kind = MadeUpCrash::kBrowser) {
    const UUID uuid = AddMadeUpCrash(database(), kind);
    EXPECT_NE(uuid, UUID());
    return uuid;
  }

  CrashReportStore::State Start(base::TimeDelta later = base::TimeDelta()) {
    return CrashReportStore(database()).Start(base::Time::Now() + later);
  }

  std::optional<CrashReportDatabase::Report> Find(const UUID& uuid) {
    CrashReportDatabase::Report report;
    if (handler_->LookUpCrashReport(uuid, &report) !=
        CrashReportDatabase::kNoError) {
      return std::nullopt;
    }
    return report;
  }

  // Whether the handler would send it although uploads are off.
  bool Requested(const UUID& uuid) {
    const auto report = Find(uuid);
    return report && report->upload_explicitly_requested;
  }

  bool Always() {
    bool on = false;
    EXPECT_TRUE(handler_->GetSettings()->GetUploadsEnabled(&on));
    return on;
  }

  // The handler's scan with uploads off and no request.
  void HandlerSkips(const UUID& uuid) {
    ASSERT_EQ(
        handler_->SkipReportUpload(
            uuid, crashpad::Metrics::CrashSkippedReason::kUploadsDisabled),
        CrashReportDatabase::kNoError);
  }

  void HandlerSends(const UUID& uuid, bool arrives) {
    std::unique_ptr<const CrashReportDatabase::UploadReport> upload;
    ASSERT_EQ(handler_->GetReportForUploading(uuid, &upload),
              CrashReportDatabase::kNoError);
    if (arrives) {
      ASSERT_EQ(handler_->RecordUploadComplete(std::move(upload), "receipt"),
                CrashReportDatabase::kNoError);
      return;
    }
    upload.reset();
    ASSERT_EQ(handler_->SkipReportUpload(
                  uuid, crashpad::Metrics::CrashSkippedReason::kUploadFailed),
              CrashReportDatabase::kNoError);
  }

  base::ScopedTempDir dir_;
  std::unique_ptr<CrashReportDatabase> handler_;
};

TEST_F(CrashReportStoreTest, StartsOffAndQuiet) {
  const auto state = Start();
  EXPECT_TRUE(state.open);
  EXPECT_FALSE(state.always_send);
  EXPECT_THAT(state.unanswered, IsEmpty());
}

TEST_F(CrashReportStoreTest, AsksOnlyWhenTangentItselfQuit) {
  const UUID page = Crash(MadeUpCrash::kPage);
  const UUID alive = Crash(MadeUpCrash::kBrowserWithoutCrash);
  EXPECT_THAT(Start().unanswered, IsEmpty());
  const UUID browser = Crash();
  EXPECT_THAT(Start().unanswered, ElementsAre(browser));
  EXPECT_FALSE(Requested(page));
  EXPECT_FALSE(Requested(alive));
  EXPECT_FALSE(Requested(browser));
}

TEST_F(CrashReportStoreTest, StillAsksAfterTheHandlerPutTheReportAside) {
  const UUID crash = Crash();
  HandlerSkips(crash);
  EXPECT_THAT(Start().unanswered, ElementsAre(crash));
}

TEST_F(CrashReportStoreTest, SendSendsThisReportAndNoOther) {
  const UUID crash = Crash();
  HandlerSkips(crash);
  const UUID page = Crash(MadeUpCrash::kPage);
  CrashReportStore store(database());
  const auto state = store.Start(base::Time::Now());
  EXPECT_TRUE(store.Send(state.unanswered));
  EXPECT_TRUE(Requested(crash));
  EXPECT_FALSE(Requested(page));
  EXPECT_FALSE(Always());
  EXPECT_THAT(store.Read(state.unanswered).unanswered, IsEmpty());
  EXPECT_THAT(Start().unanswered, IsEmpty());
}

TEST_F(CrashReportStoreTest, NotNowDeletesThisReportAndNoOther) {
  const UUID crash = Crash();
  const UUID page = Crash(MadeUpCrash::kPage);
  CrashReportStore store(database());
  EXPECT_TRUE(store.Forget(store.Start(base::Time::Now()).unanswered));
  EXPECT_FALSE(Find(crash));
  EXPECT_TRUE(Find(page));
  EXPECT_FALSE(Always());
  EXPECT_THAT(Start().unanswered, IsEmpty());
}

TEST_F(CrashReportStoreTest, AlwaysSendsTheShownCrashAndNothingUnseen) {
  const UUID page = Crash(MadeUpCrash::kPage);
  const UUID crash = Crash();
  CrashReportStore store(database());
  const auto state = store.Start(base::Time::Now());
  EXPECT_TRUE(store.SetAlwaysSend(true, state.unanswered));
  EXPECT_TRUE(Always());
  EXPECT_TRUE(Requested(crash));
  EXPECT_FALSE(Find(page));

  // From here on a crash is sent without a question.
  const UUID next = Crash();
  const auto later = Start();
  EXPECT_TRUE(later.always_send);
  EXPECT_THAT(later.unanswered, IsEmpty());
  EXPECT_TRUE(Requested(next));
}

TEST_F(CrashReportStoreTest, OffDeletesWhatHasNotLeft) {
  CrashReportStore store(database());
  EXPECT_TRUE(store.SetAlwaysSend(true, {}));
  const UUID sent = Crash();
  HandlerSends(sent, /*arrives=*/true);
  const UUID failed = Crash();
  HandlerSends(failed, /*arrives=*/false);
  const UUID waiting = Crash();
  EXPECT_TRUE(store.SetAlwaysSend(false, {}));
  EXPECT_FALSE(Always());
  EXPECT_TRUE(Find(sent));
  EXPECT_FALSE(Find(failed));
  EXPECT_FALSE(Find(waiting));
}

TEST_F(CrashReportStoreTest, AStaleCardChangesNothing) {
  const UUID crash = Crash();
  CrashReportStore store(database());
  const auto state = store.Start(base::Time::Now());

  // Clear browsing data, or another window's Not Now, was faster.
  ASSERT_EQ(handler_->DeleteReport(crash), CrashReportDatabase::kNoError);
  EXPECT_TRUE(store.Send(state.unanswered));
  EXPECT_THAT(store.Read(state.unanswered).unanswered, IsEmpty());

  // And a report that was sent stays, whatever a late Not Now says.
  const UUID sent = Crash();
  HandlerSends(sent, /*arrives=*/true);
  EXPECT_TRUE(store.Forget({sent}));
  EXPECT_TRUE(Find(sent));
}

TEST_F(CrashReportStoreTest, AFailedUploadIsTriedAgainAtTheNextStarts) {
  const UUID crash = Crash();
  CrashReportStore store(database());
  EXPECT_TRUE(store.Send({crash}));
  for (int attempt = 1; attempt <= kMostUploadAttempts; ++attempt) {
    SCOPED_TRACE(attempt);
    EXPECT_TRUE(Requested(crash));
    HandlerSends(crash, /*arrives=*/false);
    EXPECT_FALSE(Requested(crash));
    // The person answered already, so it never comes back as a question.
    EXPECT_THAT(Start().unanswered, IsEmpty());
  }
  EXPECT_FALSE(Requested(crash));
}

TEST_F(CrashReportStoreTest, OldReportsAreDeletedUnasked) {
  const UUID crash = Crash();
  const UUID page = Crash(MadeUpCrash::kPage);
  EXPECT_THAT(Start(kKeepReportsFor - base::Hours(1)).unanswered,
              ElementsAre(crash));
  EXPECT_THAT(Start(kKeepReportsFor + base::Hours(1)).unanswered, IsEmpty());
  EXPECT_FALSE(Find(crash));
  EXPECT_FALSE(Find(page));
}

TEST_F(CrashReportStoreTest, ACrashLoopAsksAboutItsNewestCrashes) {
  std::vector<UUID> crashes;
  for (size_t i = 0; i < kMostCrashesToAskAbout + 2; ++i) {
    crashes.push_back(Crash());
  }
  const auto state = Start();
  EXPECT_THAT(state.unanswered, SizeIs(kMostCrashesToAskAbout));
  std::vector<UUID> kept;
  for (const UUID& crash : crashes) {
    if (Find(crash)) {
      kept.push_back(crash);
    }
  }
  EXPECT_THAT(kept, testing::UnorderedElementsAreArray(state.unanswered));
}

TEST_F(CrashReportStoreTest, WithoutADatabaseNothingIsOffered) {
  // A file where the folder should be.
  CrashReportStore store(base::FilePath("/dev/null"));
  const auto state = store.Start(base::Time::Now());
  EXPECT_FALSE(state.open);
  EXPECT_FALSE(store.Send({}));
  EXPECT_FALSE(store.SetAlwaysSend(true, {}));
}

}  // namespace
}  // namespace tangent::crash
