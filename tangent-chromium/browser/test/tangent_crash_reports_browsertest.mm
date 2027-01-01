// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// A crash that never happened, asked about, answered with the real buttons,
// and what the real crash handler then sends to a receiver on this Mac.

#include "tangent/browser/crash/tangent_crash_reports.h"

#include <sys/stat.h>

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_util.h"
#include "base/path_service.h"
#include "base/strings/string_split.h"
#include "base/synchronization/lock.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/common/chrome_paths.h"
#include "components/crash/core/app/crashpad.h"
#include "tangent/browser/crash/made_up_crash.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "tangent/crash/upload_url.h"
#include "third_party/crashpad/crashpad/client/crash_report_database.h"
#include "third_party/crashpad/crashpad/client/settings.h"
#include "third_party/zlib/google/compression_utils.h"

namespace tangent::presentation_test {
namespace {

using control_test::ChromeControl;
using control_test::Feedback;
using control_test::Find;
using control_test::Frames;
using crash::MadeUpCrash;
using crashpad::CrashReportDatabase;

NSString* const kSend = @"Send Report";
NSString* const kAlways = @"Always Send";
NSString* const kNotNow = @"Not Now";
NSString* const kSwitch = @"Send Crash Reports";
NSString* const kFailed = @"Tangent couldn’t do that. Try again.";

constexpr char kPath[] = "/v1/crashes";

// macOS has a line of text as an element's value, not as its name.
bool Says(id node, NSString* words) {
  if (![node respondsToSelector:@selector(accessibilityChildren)]) {
    return false;
  }
  if ([node respondsToSelector:@selector(accessibilityValue)] &&
      [[node accessibilityValue] isEqual:words]) {
    return true;
  }
  for (id child in [node accessibilityChildren]) {
    if (Says(child, words)) {
      return true;
    }
  }
  return false;
}

// The browser with a Crashpad database of its own and a receiver on 127.0.0.1.
// The handler reads the database as the browser starts, so what a person
// answered in one start arrives in the next (PRE_ tests).
class TangentCrashReportsTestBase : public TangentWorkspacePresentationTest {
 protected:
  void SetUp() override {
    receiver_.RegisterRequestHandler(base::BindRepeating(
        &TangentCrashReportsTestBase::Receive, base::Unretained(this)));
    ASSERT_TRUE(receiver_.InitializeAndListen());
    TangentWorkspacePresentationTest::SetUp();
  }

  void SetUpCommandLine(base::CommandLine* command) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(command);
    if (HasReceiver()) {
      command->AppendSwitchASCII(crash::kUploadUrlSwitch,
                                 receiver_.GetURL(kPath).spec());
    }
  }

  bool SetUpUserDataDirectory() override {
    // Chromium keeps crashes in the default profile folder even when a test has
    // a temporary one. These tests delete and send what they find, so they stay
    // away from the crashes of this Mac.
    if (!base::PathService::Override(
            chrome::DIR_CRASH_DUMPS,
            base::PathService::CheckedGet(chrome::DIR_USER_DATA)
                .Append("Crashpad"))) {
      return false;
    }
    database_ = base::PathService::CheckedGet(chrome::DIR_CRASH_DUMPS);
    Seed();
    return TangentWorkspacePresentationTest::SetUpUserDataDirectory();
  }

  void SetUpOnMainThread() override {
    ASSERT_EQ(crash_reporter::GetCrashpadDatabasePath(), database_);
    receiver_.StartAcceptingConnections();
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    ASSERT_NO_FATAL_FAILURE(ShowPage(view_, space_));
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    // Take the first click while the test application is inactive.
    level_ = window_.level;
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Find(window_, @"Address") != nil; }));
    if (HasReceiver()) {
      ASSERT_TRUE(base::test::RunUntil(
          [] { return crash::CurrentNotice().available; }));
    }
    Frames(400);
  }

  void TearDownOnMainThread() override {
    GiveThePageTheKeyboard();
    window_.level = level_;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // Before the browser starts, and so before its handler looks.
  virtual void Seed() {}
  virtual bool HasReceiver() const { return true; }

  void Add(std::string_view name, MadeUpCrash kind) {
    const crashpad::UUID uuid = crash::AddMadeUpCrash(database_, kind);
    ASSERT_NE(uuid, crashpad::UUID());
    ASSERT_TRUE(base::WriteFile(NamePath(name), uuid.ToString()));
  }

  crashpad::UUID Named(std::string_view name) {
    base::ScopedAllowBlockingForTesting allow;
    std::string text;
    crashpad::UUID uuid;
    EXPECT_TRUE(base::ReadFileToString(NamePath(name), &text));
    EXPECT_TRUE(uuid.InitializeFromString(text));
    return uuid;
  }

  std::optional<CrashReportDatabase::Report> Report(std::string_view name) {
    base::ScopedAllowBlockingForTesting allow;
    CrashReportDatabase::Report report;
    const auto status = Database()->LookUpCrashReport(Named(name), &report);
    if (status != CrashReportDatabase::kNoError) {
      return std::nullopt;
    }
    return report;
  }

  bool Uploads() {
    base::ScopedAllowBlockingForTesting allow;
    bool on = false;
    EXPECT_TRUE(Database()->GetSettings()->GetUploadsEnabled(&on));
    return on;
  }

  // Until the handler has decided about every report it found.
  void WaitForTheHandler() {
    ASSERT_TRUE(base::test::RunUntil([&] {
      base::ScopedAllowBlockingForTesting allow;
      std::vector<CrashReportDatabase::Report> pending;
      return Database()->GetPendingReports(&pending) ==
                 CrashReportDatabase::kNoError &&
             pending.empty();
    }));
  }

  size_t Received() {
    base::AutoLock hold(lock_);
    return bodies_.size();
  }

  // How many uploads carried this report.
  int Arrived(std::string_view name) {
    const std::string file = Named(name).ToString() + ".dmp";
    base::AutoLock hold(lock_);
    int count = 0;
    for (const std::string& body : bodies_) {
      count += body.find(file) != std::string::npos;
    }
    return count;
  }

  void WaitForArrival(std::string_view name) {
    ASSERT_TRUE(base::test::RunUntil([&] { return Arrived(name) == 1; }));
  }

  ChromeControl Controls() {
    return ChromeControl(
        view_, NSProcessInfo.processInfo.environment[@"TANGENT_CRASH_CAPTURE"]);
  }

  bool CardShown(NSWindow* window) { return Find(window, kNotNow) != nil; }

  // A card's button answers as it is pressed, so the card may be gone, or
  // have moved, before the release.
  void ClickAnswer(NSString* label, NSString* shot) {
    Controls().Click({.label = label, .shot = shot, .navigates = true});
  }

  NSWindow* OpenSecondWindow() {
    TangentBrowserView* other = AddViewport();
    std::string space;
    ShowPage(other, space);
    NSWindow* second =
        other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    EXPECT_TRUE(
        base::test::RunUntil([&] { return Find(second, @"Address") != nil; }));
    [window_ makeKeyWindow];
    Frames(400);
    EXPECT_TRUE(window_.isKeyWindow);
    return second;
  }

  // A space of its own with one page, in this window.
  void ShowPage(TangentBrowserView* view, std::string& space) {
    space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser* host = AddBoundSpace(space);
    ASSERT_TRUE(host);
    const auto tab =
        AddTab(host, true, GURL("data:text/html,<title>Page</title>"));
    base::test::TestFuture<workspace::SelectionOutcome> entered;
    service_->SelectSpace(view->viewport_id(), space, entered.GetCallback());
    ASSERT_EQ(entered.Get(), workspace::SelectionOutcome::kCommitted);
    base::test::TestFuture<workspace::TabSelectionOutcome> selected;
    service_->SelectTab(view->viewport_id(), TabTarget(tab),
                        selected.GetCallback());
    ASSERT_EQ(selected.Get(), workspace::TabSelectionOutcome::kSelected);
  }

  void GiveThePageTheKeyboard() {
    if (view_->GetFocusManager()->GetFocusedView() == view_->chrome_pane()) {
      EXPECT_TRUE(
          chrome::ExecuteCommand(view_->browser(), IDC_FOCUS_NEXT_PANE));
    }
  }

  void UseLightTheme() {
    base::test::TestFuture<workspace::Status> changed;
    service_->SetSpaceTheme(space_, {"#b2bef5"}, 0, 1, 0,
                            changed.GetCallback());
    EXPECT_EQ(changed.Get(), workspace::Status::kOk);
    Frames(800);
  }

  net::EmbeddedTestServer receiver_;
  base::FilePath database_;
  NSWindow* window_ = nil;

 private:
  base::FilePath NamePath(std::string_view name) const {
    return database_.DirName().AppendASCII(base::StrCat({"crash-", name}));
  }

  std::unique_ptr<CrashReportDatabase> Database() {
    return CrashReportDatabase::Initialize(database_);
  }

  // On the receiver's own thread.
  std::unique_ptr<net::test_server::HttpResponse> Receive(
      const net::test_server::HttpRequest& request) {
    // The address says nothing about who sends.
    EXPECT_EQ(request.relative_url, kPath);
    EXPECT_EQ(request.method, net::test_server::METHOD_POST);
    std::string body;
    EXPECT_TRUE(compression::GzipUncompress(request.content, &body));
    {
      base::AutoLock hold(lock_);
      bodies_.push_back(std::move(body));
    }
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    response->set_code(net::HTTP_OK);
    response->set_content("receipt");
    return response;
  }

  std::string space_;
  NSWindowLevel level_ = NSNormalWindowLevel;
  base::Lock lock_;
  std::vector<std::string> bodies_ GUARDED_BY(lock_);
};

enum class Choice { kSend, kAlways, kNotNow, kNone };

struct Journey {
  std::string name;
  Choice choice;
  bool keyboard;
};

// First start: a crash of Tangent and one of a page are on this Mac, and the
// card is answered. Second start: what was sent. Third start: nothing again.
class TangentCrashCardTest : public TangentCrashReportsTestBase,
                             public testing::WithParamInterface<Journey> {
 protected:
  void Seed() override {
    if (GetTestPreCount() == 2) {
      Add("tangent", MadeUpCrash::kBrowser);
      Add("page", MadeUpCrash::kPage);
    } else if (GetTestPreCount() == 1 && GetParam().choice == Choice::kAlways) {
      Add("next", MadeUpCrash::kBrowser);
    }
  }

  void Answer(NSString* label) {
    if (GetParam().keyboard) {
      ASSERT_TRUE(Controls().TabTo(label, @"focus"));
      Controls().Key(ui::VKEY_RETURN);
      Frames(400);
    } else {
      ClickAnswer(label, @"card");
    }
  }
};

IN_PROC_BROWSER_TEST_P(TangentCrashCardTest, PRE_PRE_Answer) {
  ASSERT_TRUE(base::test::RunUntil([&] { return CardShown(window_); }));
  EXPECT_TRUE(Find(window_, @"Tangent quit unexpectedly"));
  NSWindow* second = OpenSecondWindow();
  ASSERT_TRUE(base::test::RunUntil([&] { return CardShown(second); }));

  // The handler has looked by now, and nobody has said yes.
  ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
  EXPECT_EQ(Received(), 0u);

  switch (GetParam().choice) {
    case Choice::kSend:
      ASSERT_NO_FATAL_FAILURE(Answer(kSend));
      break;
    case Choice::kAlways:
      ASSERT_NO_FATAL_FAILURE(Answer(kAlways));
      break;
    case Choice::kNotNow:
      if (GetParam().keyboard) {
        // Escape is Not Now.
        ASSERT_TRUE(Controls().TabTo(kSend, @"escape"));
        Controls().Key(ui::VKEY_ESCAPE);
        Frames(400);
      } else {
        ASSERT_NO_FATAL_FAILURE(Answer(kNotNow));
      }
      break;
    case Choice::kNone:
      EXPECT_TRUE(Report("tangent"));
      EXPECT_FALSE(Uploads());
      return;
  }
  // One answer is enough for every window.
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return !CardShown(window_) && !CardShown(second); }));

  EXPECT_EQ(Uploads(), GetParam().choice == Choice::kAlways);
  const auto report = Report("tangent");
  if (GetParam().choice == Choice::kNotNow) {
    EXPECT_FALSE(report);
  } else {
    ASSERT_TRUE(report);
    EXPECT_TRUE(report->upload_explicitly_requested);
  }
  // Always Send is a yes to this crash and later ones, not to an older one
  // that nobody was shown.
  EXPECT_EQ(Report("page").has_value(), GetParam().choice != Choice::kAlways);
}

IN_PROC_BROWSER_TEST_P(TangentCrashCardTest, PRE_Answer) {
  switch (GetParam().choice) {
    case Choice::kSend:
      ASSERT_NO_FATAL_FAILURE(WaitForArrival("tangent"));
      EXPECT_FALSE(CardShown(window_));
      break;
    case Choice::kAlways: {
      ASSERT_NO_FATAL_FAILURE(WaitForArrival("tangent"));
      EXPECT_FALSE(CardShown(window_));
      // The next crash is on its way without a question. Crashpad may leave
      // it for its next look, when two come within the hour.
      const auto next = Report("next");
      ASSERT_TRUE(next);
      EXPECT_TRUE(next->uploaded || next->upload_explicitly_requested);
      break;
    }
    case Choice::kNotNow:
      ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
      EXPECT_EQ(Received(), 0u);
      EXPECT_FALSE(CardShown(window_));
      break;
    case Choice::kNone:
      // Nobody answered, so it asks again and sends nothing.
      ASSERT_TRUE(base::test::RunUntil([&] { return CardShown(window_); }));
      ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
      EXPECT_EQ(Received(), 0u);
      return;
  }
  if (GetParam().choice != Choice::kAlways) {
    EXPECT_EQ(Arrived("page"), 0);
    EXPECT_FALSE(Uploads());
  }
}

IN_PROC_BROWSER_TEST_P(TangentCrashCardTest, Answer) {
  ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
  EXPECT_EQ(Arrived("tangent"), 0) << "Sent a second time";
  if (GetParam().choice == Choice::kAlways) {
    const auto next = Report("next");
    ASSERT_TRUE(next);
    EXPECT_TRUE(next->uploaded);
  } else {
    EXPECT_EQ(Received(), 0u);
  }
  EXPECT_EQ(CardShown(window_), GetParam().choice == Choice::kNone);
}

INSTANTIATE_TEST_SUITE_P(
    Tangent,
    TangentCrashCardTest,
    testing::Values(Journey{"Send", Choice::kSend, false},
                    Journey{"SendByKeyboard", Choice::kSend, true},
                    Journey{"Always", Choice::kAlways, false},
                    Journey{"AlwaysByKeyboard", Choice::kAlways, true},
                    Journey{"NotNow", Choice::kNotNow, false},
                    Journey{"NotNowByEscape", Choice::kNotNow, true},
                    Journey{"Unanswered", Choice::kNone, false}),
    [](const testing::TestParamInfo<Journey>& info) {
      return info.param.name;
    });

// An answer that can't be carried out says so and can be given again.
class TangentCrashCardFailureTest : public TangentCrashReportsTestBase {
 protected:
  void Seed() override { Add("tangent", MadeUpCrash::kBrowser); }

  void Protect(bool on) {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_EQ(
        chmod(database_.Append("completed").value().c_str(), on ? 0500 : 0700),
        0);
  }
};

IN_PROC_BROWSER_TEST_F(TangentCrashCardFailureTest, SaysSoAndTriesAgain) {
  ASSERT_TRUE(base::test::RunUntil([&] { return CardShown(window_); }));
  ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
  ASSERT_NO_FATAL_FAILURE(Protect(true));
  base::ScopedClosureRunner restore(
      base::BindLambdaForTesting([&] { Protect(false); }));
  EXPECT_FALSE(Says(window_, kFailed));
  ASSERT_NO_FATAL_FAILURE(ClickAnswer(kNotNow, @"failure"));
  ASSERT_TRUE(base::test::RunUntil([&] { return Says(window_, kFailed); }));
  EXPECT_TRUE(CardShown(window_));
  EXPECT_TRUE(Report("tangent"));

  restore.RunAndReset();
  UseLightTheme();
  ASSERT_NO_FATAL_FAILURE(ClickAnswer(kNotNow, @"again"));
  EXPECT_TRUE(base::test::RunUntil([&] { return !CardShown(window_); }));
  EXPECT_FALSE(Report("tangent"));
}

class TangentCrashSettingsTest : public TangentCrashReportsTestBase {
 protected:
  void Seed() override { Add("page", MadeUpCrash::kPage); }

  void OpenPrivacy() {
    ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
    Frames(700);
    ASSERT_NO_FATAL_FAILURE(
        Controls().Click({.label = @"Privacy", .shot = @"section"}));
    Frames(400);
  }

  // Scrolls down the page until `label` is well in view: macOS is only told
  // about rows that are. Says whether the switch came by on the way.
  void ScrollDownTo(NSString* label, bool& switch_seen) {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    const NSRect frame = window_.frame;
    // Over the page, not over the list of sections.
    const NSPoint at = [window_
        convertPointFromScreen:NSMakePoint(NSMaxX(frame) - NSWidth(frame) / 4,
                                           NSMidY(frame))];
    const CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    for (int i = 0; i < 150; ++i) {
      switch_seen |= Find(window_, kSwitch) != nil;
      id row = Find(window_, label);
      if (row && NSMinY([row accessibilityFrame]) > NSMinY(frame) + 60) {
        Frames(400);
        return;
      }
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1, -30);
      CGEventSetLocation(wheel, CGPointMake(at.x, top - at.y));
      [host scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      Frames(60);
    }
    FAIL() << "The row never came into view";
  }

  // The tab list and every section come before the row, so it takes several
  // rounds, and the page moves with the focus.
  void TabToSwitch() {
    bool seen = false;
    for (int i = 0; i < 6; ++i) {
      ASSERT_NO_FATAL_FAILURE(ScrollDownTo(kSwitch, seen));
      if (Controls().TabTo(kSwitch, @"switch")) {
        return;
      }
    }
    FAIL() << "Tab never reached the switch";
  }
};

IN_PROC_BROWSER_TEST_F(TangentCrashSettingsTest, TheSwitchIsTheSetting) {
  // A page's crash has its own screen and never this card.
  EXPECT_FALSE(CardShown(window_));
  ASSERT_NO_FATAL_FAILURE(WaitForTheHandler());
  ASSERT_NO_FATAL_FAILURE(OpenPrivacy());

  // Once by keyboard and once by pointer, in light.
  EXPECT_FALSE(Uploads());
  ASSERT_NO_FATAL_FAILURE(TabToSwitch());
  Controls().Key(ui::VKEY_SPACE);
  EXPECT_TRUE(
      base::test::RunUntil([] { return crash::CurrentNotice().always_send; }));
  EXPECT_TRUE(Uploads());
  EXPECT_FALSE(Report("page"));
  Frames(400);

  // Off: what hasn't left is deleted.
  {
    base::ScopedAllowBlockingForTesting allow;
    Add("waiting", MadeUpCrash::kPage);
  }
  // The focus ring lies outside the switch and dims with it under the pointer,
  // which the click's check would take for a spill. Settings keeps the keyboard
  // where it was, so Tab takes it on to the next control.
  Controls().Key(ui::VKEY_TAB);
  UseLightTheme();
  // Tab scrolls the next control into view, and the click compares pictures.
  int moved = 255;
  for (int i = 0; i < 20 && moved >= 4; ++i) {
    auto* before = Controls().Save(nil);
    Frames(300);
    moved = control_test::Difference(before, Controls().Save(nil));
  }
  EXPECT_LT(moved, 4) << "the page never came to rest";
  ASSERT_TRUE(Find(window_, kSwitch));
  ASSERT_FALSE([Find(window_, kSwitch) isAccessibilityFocused]);
  ASSERT_NO_FATAL_FAILURE(Controls().Click({.label = kSwitch, .shot = @"off"}));
  EXPECT_TRUE(
      base::test::RunUntil([] { return !crash::CurrentNotice().always_send; }));
  EXPECT_FALSE(Uploads());
  EXPECT_FALSE(Report("waiting"));
  EXPECT_FALSE(crash::CurrentNotice().setting_failed);
  EXPECT_EQ(Received(), 0u);
}

// A build without a receiver's address, as every release is until the receiver
// is approved: nobody is asked, there is no switch, and nothing is sent, not
// even with a yes left from a build that had one.
class TangentCrashWithoutReceiverTest : public TangentCrashSettingsTest {
 protected:
  void Seed() override {
    Add("tangent", MadeUpCrash::kBrowser);
    bool on = false;
    const auto database = CrashReportDatabase::Initialize(database_);
    ASSERT_TRUE(database);
    ASSERT_TRUE(database->GetSettings()->SetUploadsEnabled(true));
    ASSERT_TRUE(database->GetSettings()->GetUploadsEnabled(&on) && on);
  }
  bool HasReceiver() const override { return false; }
};

IN_PROC_BROWSER_TEST_F(TangentCrashWithoutReceiverTest, TheFeatureIsOff) {
  EXPECT_TRUE(crash::UploadUrl().empty());
  EXPECT_FALSE(crash::CurrentNotice().available);
  EXPECT_FALSE(CardShown(window_));
  EXPECT_FALSE(CardShown(OpenSecondWindow()));

  ASSERT_NO_FATAL_FAILURE(OpenPrivacy());
  // Past where the switch would be.
  bool seen = false;
  ASSERT_NO_FATAL_FAILURE(ScrollDownTo(@"Clear Browsing Data", seen));
  EXPECT_FALSE(seen);
  EXPECT_TRUE(Controls().Save(@"without"));

  // What a card or a switch would send does nothing either.
  crash::Answer(crash::CrashAnswer::kSend);
  crash::SetAlwaysSend(true);
  Frames(2000);

  // With an address the handler decides about every report as it starts.
  // Without one it has no upload thread, so the report lies there untouched.
  const auto report = Report("tangent");
  ASSERT_TRUE(report);
  EXPECT_EQ(report->file_path.DirName().BaseName().value(), "pending");
  EXPECT_FALSE(report->uploaded);
  EXPECT_FALSE(report->upload_explicitly_requested);
  EXPECT_EQ(report->upload_attempts, 0);
  EXPECT_EQ(Received(), 0u);
}

}  // namespace
}  // namespace tangent::presentation_test
