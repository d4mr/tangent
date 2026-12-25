// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/tab_reporter.h"

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/raw_ref.h"
#include "base/path_service.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/current_thread.h"
#include "base/task/task_observer.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/time/time.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_change_type.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/test_tab_strip_model_delegate.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/test/base/testing_profile.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "content/public/test/test_renderer_host.h"
#include "content/public/test/web_contents_tester.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/sync/archive_reporter.h"
#include "tangent/browser/sync/sync_profile_test_process.h"
#include "tangent/browser/sync/sync_test_support.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/gfx/image/image_unittest_util.h"

namespace tangent {
namespace {
extern "C" void sync_test_space(const sync_test::Account*, const char*, bool);

class TangentSyncTabs : public testing::Test {
  // This binary runs without content::UnitTestTestSuite. Initialize accessibility
  // for WebContents before ProfileTestProcess installs Chrome's content clients.
  content::TestContentClientInitializer clients;
  sync_test::ProfileTestProcess process;

 protected:
  using Time = base::test::TaskEnvironment::TimeSource;
  explicit TangentSyncTabs(Time time = Time::DEFAULT) : tasks(time) {}

  content::WebContents* Add(std::string url) {
    auto page =
        content::WebContentsTester::CreateTestWebContents(&profile, nullptr);
    content::WebContentsTester::For(page.get())->NavigateAndCommit(GURL(url));
    auto* result = page.get();
    strip.AppendWebContents(std::move(page), true);
    return result;
  }
  TabReporter::Publish Capture() {
    return base::BindLambdaForTesting(
        [this](base::DictValue row) { reports.push_back(std::move(row)); });
  }
  content::BrowserTaskEnvironment tasks;
  content::RenderViewHostTestEnabler renderer;
  TestingProfile profile{base::PathService::CheckedGet(chrome::DIR_USER_DATA)
                             .AppendASCII(sync_test::kProfile)};
  const tabs::TabModel::PreventFeatureInitializationForTesting prevent;
  TestTabStripModelDelegate delegate;
  TabStripModel strip{&delegate, &profile};
  std::vector<base::DictValue> reports;
};

TEST_F(TangentSyncTabs, RestoreAndShutdownAreNotEmptySpaces) {
  TabReporter reporter(strip, "study", Capture());
  Add("https://one.test/");
  tasks.RunUntilIdle();
  EXPECT_TRUE(reports.empty());
  reporter.Loaded();
  Add("https://two.test/");
  Add("https://three.test/");
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 1u);
  EXPECT_EQ(*reports[0].FindString("space"), "study");
  EXPECT_EQ(reports[0].FindList("tabs")->size(), 3u);
  strip.CloseAllTabs();
  reporter.Stop();
  tasks.RunUntilIdle();
  EXPECT_EQ(reports.size(), 1u);
}

TEST_F(TangentSyncTabs, PrivateAndUnsafePagesAreNotShared) {
  TabStripModel other(&delegate, profile.GetPrimaryOTRProfile(true));
  TabReporter private_tabs(other, "private", Capture());
  private_tabs.Loaded();
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  Add("https://user:secret@example.test/");
  Add("about:blank");
  Add("https://big.test/" + std::string(8192, 'a'));
  Add("http://public.test/");
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 1u);
  const auto& pages = *reports[0].FindList("tabs");
  ASSERT_EQ(pages.size(), 1u);
  EXPECT_EQ(*pages[0].GetDict().FindString("url"), "http://public.test/");
  strip.CloseAllTabs();
  reporter.Changed();
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 2u);
  EXPECT_TRUE(reports[1].FindList("tabs")->empty());
}

TEST_F(TangentSyncTabs, OnlyAJoinedSpaceReachesTheAccount) {
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  auto file = dir.GetPath().AppendASCII("engine");
  sync_test::AccountPtr account(sync_test::sync_test_new(file.value().c_str()),
                                sync_test::sync_test_drop);
  constexpr char space[] = "20000000-0000-4000-8000-000000000001";
  Add("https://one.test/");
  TabReporter reporter(strip, space, Capture());
  reporter.Loaded();
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 1u);
  auto request = reports.front().Clone();
  ASSERT_EQ(*request.FindString("profile"), sync_test::kProfile);
  for (bool joined : {false, true}) {
    if (joined)
      sync_test_space(account.get(), space, false);
    base::test::TestFuture<base::DictValue> reply;
    ASSERT_TRUE(TabReporter::Submit(*sync_test::sync_test_port(account.get()),
                                    request.Clone(),
                                    reply.GetRepeatingCallback()));
    ASSERT_EQ(reply.Get().FindBool("waiting"), !joined) << reply.Get();
    EXPECT_EQ(sync_test::sync_test_count(account.get(), "tabs"),
              joined ? 1u : 0u);
  }
}

TEST_F(TangentSyncTabs, TheArchiveAndTheAccountAgree) {
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  sync_test::AccountPtr account(
      sync_test::sync_test_new(
          dir.GetPath().AppendASCII("engine").value().c_str()),
      sync_test::sync_test_drop);
  constexpr char space[] = "20000000-0000-4000-8000-000000000001";
  constexpr char mine[] = "50000000-0000-4000-8000-000000000001";
  constexpr char popup[] = "50000000-0000-4000-8000-000000000002";
  constexpr char theirs[] = "50000000-0000-4000-8000-000000000003";
  sync_test_space(account.get(), space, false);

  std::unique_ptr<TabArchive> archive;
  std::unique_ptr<ArchiveReporter> reporter;
  bool failed = false;
  auto open = [&] {
    reporter.reset();
    archive = std::make_unique<TabArchive>(nullptr, dir.GetPath(), nullptr);
    reporter = std::make_unique<ArchiveReporter>(
        *sync_test::sync_test_port(account.get()), sync_test::kProfile,
        *archive,
        base::BindLambdaForTesting(
            [&](const std::string& id) { return id == space; }),
        base::BindLambdaForTesting([&] { failed = true; }));
  };
  auto has = [&](const char* id) {
    return !!archive->Find(base::Uuid::ParseLowercase(id));
  };
  auto until = [&](base::FunctionRef<bool()> is) {
    return base::test::RunUntil([&] { return failed || is(); }) && !failed;
  };
  open();
  TabArchive::Entries entries;
  for (const char* id : {mine, popup}) {
    ArchivedTab tab;
    tab.space_id = space;
    tab.archived = base::Time::Now();
    tab.pages.push_back({.tab_id = base::Uuid::ParseLowercase(id),
                         .url = GURL("https://one.test/"),
                         .title = "One",
                         .visited = tab.archived});
    tab.pages[0].popup = id == popup;
    entries.push_back(tab);
  }
  archive->Add(entries, base::DoNothing());
  ASSERT_TRUE(until([&] {
    return sync_test::sync_test_count(account.get(), "archived") == 1u;
  }));
  EXPECT_TRUE(sync_test::sync_test_record(account.get(), false, "archived",
                                          mine, R"({"title":"One"})"));

  // From another Mac: a tab of a space that is gone, and one without a name
  // this archive could read again.
  sync_test::sync_test_change(
      account.get(), "archived", theirs,
      R"({"url":"https://two.test/","label":"Two","at":1765843200000})");
  sync_test::sync_test_change(account.get(), "archived", "unknown",
                              R"({"url":"https://three.test/","at":1})");
  ASSERT_TRUE(until([&] { return has(theirs); }));
  EXPECT_EQ(archive->entries().size(), 3u);
  EXPECT_TRUE(archive->Find(base::Uuid::ParseLowercase(theirs))
                  ->pages[0].renamed);

  // A damaged file removes nothing elsewhere, and what was in it comes back.
  base::test::TestFuture<void> written;
  archive->FlushForTesting(written.GetCallback());
  ASSERT_TRUE(written.Wait());
  reporter.reset();
  archive.reset();
  ASSERT_TRUE(base::WriteFile(dir.GetPath().Append("Tangent Tab Archive"),
                              "damaged"));
  open();
  ASSERT_TRUE(until([&] { return has(mine) && has(theirs); }));
  EXPECT_EQ(sync_test::sync_test_count(account.get(), "archived"), 3u);
  EXPECT_FALSE(has(popup));

  // Brought back on the other Mac, and here.
  sync_test::sync_test_change(account.get(), "archived", mine, nullptr);
  ASSERT_TRUE(until([&] { return !has(mine); }));
  archive->ForgetTab(base::Uuid::ParseLowercase(theirs));
  ASSERT_TRUE(until([&] {
    return sync_test::sync_test_count(account.get(), "archived") == 1u;
  }));
  EXPECT_TRUE(archive->entries().empty());
  EXPECT_FALSE(failed);

  // The profile closes first.
  archive->Shutdown();
  reporter.reset();
}

// RunUntilIdle also waits for unrelated work. Count only main-thread tasks
// that actually delivered a strip to Capture().
class ReportTime final : public base::TaskObserver {
 public:
  explicit ReportTime(const std::vector<base::DictValue>& reports)
      : reports_(reports) {
    base::CurrentThread::Get()->AddTaskObserver(this);
  }
  ~ReportTime() override {
    base::CurrentThread::Get()->RemoveTaskObserver(this);
  }
  void WillProcessTask(const base::PendingTask&, bool) override {
    before_ = reports_->size();
    start_ = base::TimeTicks::Now();
  }
  void DidProcessTask(const base::PendingTask&) override {
    if (reports_->size() != before_) {
      total += base::TimeTicks::Now() - start_;
      ++count;
    }
  }

  base::TimeDelta total;
  int count = 0;

 private:
  const raw_ref<const std::vector<base::DictValue>> reports_;
  size_t before_ = 0;
  base::TimeTicks start_;
};

TEST_F(TangentSyncTabs, AChangedIconChangesNoReport) {
  TabReporter reporter(strip, "study", Capture());
  for (int i = 0; i < 100; ++i) {
    auto* page = Add("https://read.test/");
    auto& icon = page->GetController().GetLastCommittedEntry()->GetFavicon();
    icon.valid = true;
    icon.image = gfx::test::CreateImage(32, 32);
  }
  reporter.Loaded();
  tasks.RunUntilIdle();
  constexpr int kReports = 30;
  reports.reserve(kReports + 2);
  {
    ReportTime busy(reports);
    for (int i = 0; i < kReports; ++i) {
      reporter.Changed();
      tasks.RunUntilIdle();
    }
    ASSERT_EQ(busy.count, kReports);
    RecordProperty("microseconds_per_report",
                   busy.total.InMicroseconds() / kReports);
  }
  ASSERT_EQ(reports.size(), kReports + 1u);
  const auto* pages = reports.back().FindList("tabs");
  ASSERT_EQ(pages->size(), 100u);
  for (const auto& row : *pages)
    EXPECT_FALSE(row.GetDict().contains("favicon"));

  auto& first = strip.GetWebContentsAt(0)->GetController()
                    .GetLastCommittedEntry()->GetFavicon();
  first.image = gfx::test::CreateImage(8, 8);
  reporter.Changed();
  tasks.RunUntilIdle();
  const auto& updated = *reports.back().FindList("tabs");
  const auto& previous = *reports[kReports].FindList("tabs");
  EXPECT_EQ(updated, previous);
}

TEST_F(TangentSyncTabs, SwitchingTabsChangesNoReport) {
  Add("https://one.test/");
  Add("https://two.test/");
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  tasks.RunUntilIdle();
  const int before = strip.active_index();
  strip.ActivateTabAt(1 - before);
  ASSERT_NE(strip.active_index(), before);
  reporter.Changed();
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 2u);
  EXPECT_EQ(reports[1], reports[0]);
}

class TangentTabPace : public TangentSyncTabs {
 protected:
  TangentTabPace() : TangentSyncTabs(Time::MOCK_TIME) {}

  void Title(int number) {
    content::WebContentsTester::For(strip.GetWebContentsAt(0))
        ->SetTitle(u"Title " + base::NumberToString16(number));
    strip.NotifyTabChanged(strip.GetTabAtIndex(0), TabChangeType::kAll);
  }
  std::string LastTitle() {
    return *reports.back().FindList("tabs")->front().GetDict().FindString(
        "title");
  }
};

TEST_F(TangentTabPace, ATickingTitleIsReportedEvery30Seconds) {
  Add("https://clock.test/");
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 1u);

  tasks.FastForwardBy(base::Minutes(1));
  for (int i = 1; i <= 100; ++i) {
    Title(i);
    tasks.FastForwardBy(base::Milliseconds(600));
    if (i == 2) {
      // After a quiet time a change takes a second.
      ASSERT_EQ(reports.size(), 2u);
      EXPECT_EQ(LastTitle(), "Title 2");
    }
  }
  EXPECT_EQ(reports.size(), 3u);
  tasks.FastForwardBy(base::Seconds(30));
  EXPECT_EQ(reports.size(), 4u);
  EXPECT_EQ(LastTitle(), "Title 100");

  // Nothing changes, so nothing is reported.
  tasks.FastForwardBy(base::Hours(1));
  EXPECT_EQ(reports.size(), 4u);

  // The account asks again when a space has joined, and doesn't wait.
  Title(101);
  reporter.Changed();
  tasks.RunUntilIdle();
  EXPECT_EQ(reports.size(), 5u);
  tasks.FastForwardBy(base::Minutes(1));
  EXPECT_EQ(reports.size(), 5u);
}

TEST_F(TangentTabPace, WhatIsNotReportedDelaysNoAddress) {
  Add("https://one.test/");
  Add("https://two.test/");
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  tasks.FastForwardBy(base::Minutes(1));
  ASSERT_EQ(reports.size(), 1u);
  strip.ActivateTabAt(1 - strip.active_index());
  strip.NotifyTabChanged(strip.GetTabAtIndex(0), TabChangeType::kLoadingOnly);
  tasks.FastForwardBy(base::Seconds(5));
  EXPECT_EQ(reports.size(), 1u);
  Add("https://three.test/");
  tasks.FastForwardBy(base::Seconds(1));
  ASSERT_EQ(reports.size(), 2u);
  EXPECT_EQ(reports[1].FindList("tabs")->size(), 3u);
}

TEST_F(TangentTabPace, QuittingSendsTheWholeListThatWaits) {
  base::ScopedClosureRunner reset(
      base::BindOnce(&browser_shutdown::ResetShutdownGlobalsForTesting));
  Add("https://one.test/");
  Add("https://two.test/");
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  tasks.RunUntilIdle();
  Title(1);
  browser_shutdown::SetTryingToQuit(true);
  tasks.FastForwardBy(base::Minutes(1));
  EXPECT_EQ(reports.size(), 1u);

  // A page asked to stay, so the list that waited goes out as usual.
  browser_shutdown::ResetShutdownGlobalsForTesting();
  tasks.FastForwardBy(base::Seconds(30));
  ASSERT_EQ(reports.size(), 2u);
  EXPECT_EQ(LastTitle(), "Title 1");

  Title(2);
  browser_shutdown::SetTryingToQuit(true);
  strip.CloseAllTabs();
  ASSERT_EQ(reports.size(), 3u);
  EXPECT_EQ(LastTitle(), "Title 2");
  EXPECT_EQ(reports[2].FindList("tabs")->size(), 2u);
  tasks.FastForwardBy(base::Minutes(1));
  EXPECT_EQ(reports.size(), 3u);
}

TEST_F(TangentTabPace, SplitAndLabelAreOneReport) {
  auto* page = Add("https://left.test/");
  Add("https://right.test/");
  TabReporter reporter(strip, "study", Capture());
  reporter.Loaded();
  tasks.RunUntilIdle();
  ASSERT_EQ(reports.size(), 1u);
  TangentTabId::GetOrCreate(page);
  ASSERT_TRUE(TangentTabId::SetCustomTitle(page, "Read later"));
  strip.AddToNewSplit({0},
                      split_tabs::SplitTabVisualData(
                          split_tabs::SplitTabLayout::kStacked, 0.375),
                      split_tabs::SplitTabCreatedSource::kToolbarButton);
  tasks.FastForwardBy(base::Seconds(30));
  ASSERT_EQ(reports.size(), 2u);
  const auto& groups = *reports[1].FindList("tabs");
  ASSERT_EQ(groups.size(), 1u);
  const auto& split = groups[0].GetDict();
  ASSERT_TRUE(split.FindString("split"));
  EXPECT_EQ(*split.FindString("split"), "stacked");
  EXPECT_EQ(split.FindInt("share"), 3750);
  const auto& members = *split.FindList("tabs");
  ASSERT_EQ(members.size(), 2u);
  const auto& left = members[0].GetDict();
  ASSERT_TRUE(left.FindString("label"));
  EXPECT_EQ(*left.FindString("label"), "Read later");
  EXPECT_EQ(*members[1].GetDict().FindString("url"), "https://right.test/");
}
}  // namespace
}  // namespace tangent
