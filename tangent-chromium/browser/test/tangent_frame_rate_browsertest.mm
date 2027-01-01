// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Measures how evenly the chrome draws while a person uses it. This only
// drives the window and marks each action in the log. The numbers come from
// the renderer's own trace, and scripts/frame-table.py reads both.
//
// Not part of a normal run, because a measurement needs a quiet machine:
//   TANGENT_TRACE_PRESENT=1 TANGENT_FRAME_AIM=<file> scripts/test-snapshot.sh \
//     <snapshot> tangent_browser_tests --run-manual \
//     --gtest_filter='TangentFrameRateTest.*'
//
// Reading the accessibility tree turns it on for the whole process, and that
// costs time in every frame. So the first run finds each control by its label
// and writes where it was into TANGENT_FRAME_AIM; later runs only read it.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <stdlib.h>

#include <cmath>
#include <map>

#include "base/command_line.h"
#include "base/environment.h"
#include "base/feature_list.h"
#include "base/json/json_reader.h"
#include "base/strings/string_split.h"
#include "base/task/current_thread.h"
#include "base/task/task_observer.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "components/variations/variations_switches.h"
#include "content/public/common/content_switches.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "ui/base/ime/input_method.h"
#include "ui/base/ime/text_input_client.h"
#include "ui/display/display_features.h"

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;

constexpr int kLive = 28;
constexpr int kFavorites = 4;

// Core Animation's clock and the trace's: seconds of mach_absolute_time.
double Now() {
  return CACurrentMediaTime();
}

// Every task that kept the UI thread for long, and when the page layer was
// hidden and shown. Tells Chromium's work and waits from the chrome's.
//
// The short tasks and the run loop's sleep are kept in memory and written
// after each action, so that writing them holds up none of its frames. They
// say what the thread did while a frame of the clock was late: many short
// tasks, AppKit or Core Animation outside any task, or nothing at all.
class LongTasks : public base::TaskObserver {
 public:
  explicit LongTasks(NSWindow* window) : window_(window) {
    busy_.reserve(1 << 16);
    base::CurrentThread::Get()->AddTaskObserver(this);
    sleep_ = CFRunLoopObserverCreateWithHandler(
        nullptr, kCFRunLoopBeforeWaiting | kCFRunLoopAfterWaiting, true, 0,
        ^(CFRunLoopObserverRef, CFRunLoopActivity activity) {
          if (activity == kCFRunLoopBeforeWaiting) {
            asleep_since_ = Now();
          } else if (asleep_since_) {
            busy_.push_back({asleep_since_, Now() - asleep_since_, nullptr, 0});
            asleep_since_ = 0;
          }
        });
    CFRunLoopAddObserver(CFRunLoopGetMain(), sleep_, kCFRunLoopCommonModes);
  }
  ~LongTasks() override {
    CFRunLoopRemoveObserver(CFRunLoopGetMain(), sleep_, kCFRunLoopCommonModes);
    CFRelease(sleep_);
    base::CurrentThread::Get()->RemoveTaskObserver(this);
  }

  // Forgets what was before the action, or writes what was in it.
  void Forget() { busy_.clear(); }
  void Write() {
    std::string lines;
    for (const Busy& at : busy_) {
      base::StringAppendF(&lines, "FrameBusy t=%.6f us=%d what=%s:%d\n",
                          at.start, int(at.spent * 1e6),
                          at.file ? at.file : "sleep", at.line);
    }
    busy_.clear();
    fputs(lines.c_str(), stderr);
  }

  void WillProcessTask(const base::PendingTask&, bool) override {
    if (!open_.empty())
      open_.back().nests = true;
    open_.push_back({.start = Now()});
  }
  void DidProcessTask(const base::PendingTask& task) override {
    if (open_.empty())
      return;
    const Task done = open_.back();
    open_.pop_back();
    const double end = Now();
    if (!done.nests && end - done.start > 0.00005) {
      busy_.push_back({done.start, end - done.start,
                       task.posted_from.file_name(),
                       task.posted_from.line_number()});
    }
    // A task that ran a nested loop held the thread for none of that time.
    if (!done.nests && end - done.start > 0.002) {
      LOG(INFO) << base::StringPrintf(
          "FrameTask t=%.6f us=%d from=%s:%d", done.start,
          int((end - done.start) * 1e6),
          task.posted_from.file_name() ? task.posted_from.file_name() : "?",
          task.posted_from.line_number());
    }
    const bool hidden = PageHidden();
    if (hidden != hidden_) {
      hidden_ = hidden;
      LOG(INFO) << base::StringPrintf("FramePage t=%.6f hidden=%d", end,
                                      hidden);
    }
  }

 private:
  struct Task {
    double start = 0;
    bool nests = false;
  };

  bool PageHidden() const {
    for (NSView* view in window_.contentView.subviews) {
      if ([NSStringFromClass(view.class)
              isEqualToString:@"ViewsCompositorSuperview"]) {
        return view.layer.sublayers.firstObject.hidden;
      }
    }
    return false;
  }

  // A task, or the run loop asleep (no file).
  struct Busy {
    double start;
    double spent;
    const char* file;
    int line;
  };

  NSWindow* window_;
  std::vector<Task> open_;
  std::vector<Busy> busy_;
  CFRunLoopObserverRef sleep_ = nullptr;
  double asleep_since_ = 0;
  bool hidden_ = false;
};

// Runs `step` as often as a mouse reports, with the share of `ms` gone. The
// share follows the clock, so a stall never leaves a queue of old input.
void Motion(int ms, base::FunctionRef<void(double)> step) {
  base::RunLoop loop;
  base::RepeatingTimer timer;
  const double start = Now();
  timer.Start(FROM_HERE, base::Milliseconds(8),
              base::BindLambdaForTesting([&] {
                const double t = (Now() - start) * 1000 / ms;
                step(std::min(t, 1.0));
                if (t >= 1.0)
                  loop.Quit();
              }));
  loop.Run();
}

// There and back.
double Swing(double t) {
  return t < 0.5 ? t * 2 : 2 - t * 2;
}

class TangentFrameRateTest : public TangentWorkspacePresentationTest {
 protected:
  // The app is built without Chromium's testing config, a test build is not.
  // One of its experiments drives the frame clock with a CADisplayLink. Beside
  // a 60 Hz main display that one ticked at 60 on a 120 Hz display too.
  void SetUpCommandLine(base::CommandLine* command_line) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(command_line);
    command_line->AppendSwitch(
        variations::switches::kDisableFieldTrialTestingConfig);
    // Only the runs that measure need a process for every page. macOS starts
    // them one by one, which beside other tests took over a minute and a half.
    if (!std::string_view(testing::UnitTest::GetInstance()
                              ->current_test_info()
                              ->name())
             .starts_with("MANUAL_")) {
      command_line->AppendSwitchASCII(::switches::kRendererProcessLimit, "4");
    }
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    ASSERT_FALSE(
        base::FeatureList::IsEnabled(display::features::kCADisplayLinkInGpu));
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentFrameRateTest::Serve));
    ASSERT_TRUE(embedded_test_server()->Start());
    LoadAims();
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
    Seed();
    // macOS opens a window on whichever screen was used last. With the test
    // display connected that can be the test display on a desktop run too, and
    // the two screens' numbers don't compare.
    NSScreen* screen = getenv("SECANT_OFFSCREEN_DISPLAY")
                           ? window_.screen
                           : NSScreen.screens.firstObject;
    [window_ setFrame:NSInsetRect(screen.visibleFrame, 12, 12) display:YES];
    [window_ orderFront:nil];
    [window_ makeKeyWindow];
    Frames(1500);
    LOG(INFO) << base::StringPrintf(
        "FrameScreen hz=%ld scale=%.0f window=%.0fx%.0f key=%d name=%s",
        long(window_.screen.maximumFramesPerSecond),
        window_.backingScaleFactor, NSWidth(window_.frame),
        NSHeight(window_.frame), window_.isKeyWindow,
        base::SysNSStringToUTF8(window_.screen.localizedName).c_str());
    ASSERT_NSEQ(window_.screen, screen);
    CheckAims();
    tasks_ = std::make_unique<LongTasks>(window_);
  }

  void TearDownOnMainThread() override {
    tasks_.reset();
    SaveAims();
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  static std::unique_ptr<net::test_server::HttpResponse> Serve(
      const net::test_server::HttpRequest& request) {
    const std::string& url = request.relative_url;
    if (url.starts_with("/hung"))
      return std::make_unique<net::test_server::HungResponse>();
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    if (url.starts_with("/icon/")) {
      int n = 0;
      base::StringToInt(url.substr(6), &n);
      response->set_content_type("image/svg+xml");
      response->set_content(base::StringPrintf(
          "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'>"
          "<rect width='32' height='32' rx='7' fill='hsl(%d,70%%,50%%)'/>"
          "<circle cx='16' cy='16' r='%d' fill='#fff'/></svg>",
          n * 47 % 360, 5 + n % 7));
      return response;
    }
    if (!url.starts_with("/page/") && !url.starts_with("/slow/"))
      return nullptr;
    const std::string n = url.substr(6);
    std::string body = base::StringPrintf(
        "<!doctype html><title>Field notes %s</title>"
        "<link rel=icon href='/icon/%s'><meta charset=utf-8>"
        "<style>body{font:16px/1.5 system-ui;margin:40px auto;max-width:760px}"
        ".c{border:1px solid #ccd;border-radius:10px;padding:16px;margin:14px 0}"
        "</style><a id=out>Elsewhere</a>",
        n.c_str(), n.c_str());
    for (int i = 0; i < 160; ++i) {
      body += base::StringPrintf(
          "<div class=c><b>Entry %d</b><p>The path follows the river for a "
          "while, then climbs past the old mill and the orchard wall.</div>",
          i);
    }
    if (url.starts_with("/slow/"))
      body += "<img src='/hung'>";
    response->set_content_type("text/html");
    response->set_content(body);
    return response;
  }

  // Two sites that need no name server.
  static constexpr char kNotes[] = "127.0.0.1", kElsewhere[] = "localhost";
  GURL Page(int n, std::string_view host = kNotes) {
    return embedded_test_server()->GetURL(host,
                                          "/page/" + base::NumberToString(n));
  }

  Browser* AddSpace(const std::string& id, const std::string& name,
                    std::vector<std::string> colors) {
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(id, profile_key_, name, "", colors, 0.2, 0,
                                 0.0, added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);
    auto host = TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
        id, browser()->GetProfile());
    CHECK(host);
    base::test::TestFuture<Status> bound;
    service_->BindHost(id, profile_key_, host->handle, bound.GetCallback());
    EXPECT_EQ(bound.Get(), Status::kOk);
    return host->browser.get();
  }

  // About sixty rows: four favorites, three folders of eight saved tabs and
  // the live tabs, each with its own icon. Two more spaces to switch to.
  void Seed() {
    home_ = AddSpace(space_, "Field work", {"#b2bef5", "#f5c9b2"});
    for (int i = 0; i < kLive; ++i)
      tabs_.push_back(AddTab(home_, i == 0, Page(i)));
    for (int s = 0; s < 2; ++s) {
      Browser* host = AddSpace(others_[s], s ? "Reading" : "Studio",
                               {s ? "#8fd3b0" : "#e58f8f"});
      for (int i = 0; i < 10; ++i)
        AddTab(host, i == 0, Page(40 + s * 10 + i));
    }
    SelectSpace(space_);
    SelectTab(tabs_[0]);
    // Dozens of pages start at once. Beside other tests that takes half a
    // minute, and can take more.
    base::test::ScopedRunLoopTimeout timeout(FROM_HERE, base::Seconds(90));
    for (const auto& id : tabs_) {
      content::WebContents* page = service_->Resolve(TabTarget(id)).contents;
      ASSERT_TRUE(page);
      EXPECT_TRUE(content::WaitForLoadStop(page));
    }
    auto* bridge =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    ASSERT_TRUE(bridge);
    const auto space = base::Uuid::ParseLowercase(space_);
    for (int f = 0; f < 3; ++f) {
      std::vector<TangentSavedTabBridge::FolderTab> items;
      for (int i = 0; i < 8; ++i) {
        items.push_back(TangentSavedTabBridge::NewFolderTab{
            Page((f * 8 + i) % kLive),
            base::UTF8ToUTF16(base::StringPrintf("Saved %d-%d", f, i)),
            base::Uuid::GenerateRandomV4()});
      }
      auto folder = bridge->GroupTabsInNewFolder(space, "Field work", items);
      ASSERT_TRUE(folder);
      EXPECT_TRUE(bridge->RenameNode(
          space, *folder,
          base::UTF8ToUTF16(base::StringPrintf("Folder %d", f)), true));
    }
    for (int i = 0; i < kFavorites; ++i) {
      const std::string& tab = tabs_[kLive - 1 - i];
      auto saved = bridge->AddRow(
          space, "Field work", Page(kLive - 1 - i),
          base::UTF8ToUTF16(base::StringPrintf("Favorite %d", i)),
          std::nullopt, base::Uuid::ParseLowercase(tab));
      ASSERT_TRUE(saved);
      base::test::TestFuture<workspace::FavoriteMutationOutcome> done;
      service_->SetFavorite(SavedTarget(space_, saved->AsLowercaseString()),
                            tab, true, done.GetCallback());
      EXPECT_EQ(done.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    }
  }

  // ---- Aiming, in window points from the top left ----

  void LoadAims() {
    base::ScopedAllowBlockingForTesting allow;
    aim_path_ = base::FilePath(base::Environment::Create()
                                   ->GetVar("TANGENT_FRAME_AIM")
                                   .value_or(""));
    std::string json;
    if (aim_path_.empty() || !base::ReadFileToString(aim_path_, &json))
      return;
    auto read = base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
    CHECK(read);
    aims_ = std::move(*read);
    aimed_ = true;
  }

  // The places hold for one window size only. In another they miss, and the
  // action measured is one that did nothing.
  void CheckAims() {
    const std::string size = base::StringPrintf(
        "%.0fx%.0f", NSWidth(window_.frame), NSHeight(window_.frame));
    if (aimed_) {
      const std::string* found = aims_.FindString("window");
      ASSERT_TRUE(found && *found == size)
          << "Aims in " << aim_path_ << " are for another window than " << size;
    } else {
      aims_.Set("window", size);
    }
  }

  void SaveAims() {
    if (aimed_ || aim_path_.empty())
      return;
    base::ScopedAllowBlockingForTesting allow;
    EXPECT_TRUE(
        base::WriteFile(aim_path_, base::WriteJson(aims_).value_or("{}")));
  }

  void Labels(id node, int depth, std::vector<std::string>& out) {
    if (depth > 64 ||
        ![node respondsToSelector:@selector(accessibilityChildren)])
      return;
    if (NSString* label = [node accessibilityLabel]; label.length)
      out.push_back(base::SysNSStringToUTF8(label));
    for (id child in [node accessibilityChildren])
      Labels(child, depth + 1, out);
  }

  // Where `label` is, under a `name` that is its own per place in the test.
  std::optional<NSPoint> Aim(const std::string& name, NSString* label) {
    if (aimed_) {
      const base::ListValue* at = aims_.FindList(name);
      if (!at)
        return std::nullopt;
      return NSMakePoint((*at)[0].GetDouble(), (*at)[1].GetDouble());
    }
    id control = Find(window_, label);
    NSRect rect = control ? [control accessibilityFrame] : NSZeroRect;
    if (NSIsEmptyRect(rect)) {
      std::vector<std::string> seen;
      Labels(window_, 0, seen);
      for (NSView* view in window_.contentView.subviews)
        Labels(view, 0, seen);
      ADD_FAILURE() << "No " << base::SysNSStringToUTF8(label) << " among "
                    << base::JoinString(seen, " | ");
      return std::nullopt;
    }
    NSPoint in_window = [window_
        convertPointFromScreen:NSMakePoint(NSMidX(rect), NSMidY(rect))];
    NSPoint at = NSMakePoint(
        in_window.x, NSHeight(window_.contentView.bounds) - in_window.y);
    aims_.Set(name, base::ListValue().Append(at.x).Append(at.y));
    return at;
  }

  // ---- Input, through the views AppKit gives it to ----

  NSEvent* Mouse(NSEventType type, NSPoint at) {
    return [NSEvent
        mouseEventWithType:type
                  location:NSMakePoint(
                               at.x,
                               NSHeight(window_.contentView.bounds) - at.y)
             modifierFlags:0
                 timestamp:NSProcessInfo.processInfo.systemUptime
              windowNumber:window_.windowNumber
                   context:nil
               eventNumber:1
                clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                  pressure:1];
  }
  void Move(NSPoint at) {
    [gpui_bridge_internal::HostViewFor(view_->gpui_handle())
        mouseMoved:Mouse(NSEventTypeMouseMoved, at)];
  }
  void Send(NSEventType type, NSPoint at) { [NSApp sendEvent:Mouse(type, at)]; }
  void Click(NSPoint at) {
    Move(at);
    Send(NSEventTypeLeftMouseDown, at);
    Frames(60);
    Send(NSEventTypeLeftMouseUp, at);
  }
  // The same, straight to the chrome view: over a card that floats above the
  // page, whose place the window server would have to know.
  void DragCard(NSPoint from, int ms, base::FunctionRef<NSPoint(double)> path) {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    Move(from);
    [host mouseDown:Mouse(NSEventTypeLeftMouseDown, from)];
    Motion(ms, [&](double t) {
      [host mouseDragged:Mouse(NSEventTypeLeftMouseDragged, path(t))];
    });
    [host mouseUp:Mouse(NSEventTypeLeftMouseUp, path(1))];
  }
  // Presses at `from`, follows `path` for `ms` and lets go where it ends.
  void Drag(NSPoint from, int ms, base::FunctionRef<NSPoint(double)> path) {
    Move(from);
    Send(NSEventTypeLeftMouseDown, from);
    Motion(ms, [&](double t) { Send(NSEventTypeLeftMouseDragged, path(t)); });
    Send(NSEventTypeLeftMouseUp, path(1));
  }
  void Scroll(uint32_t kind, NSPoint at, double dx, double dy) {
    ForwardScrollEventGpuiMac(view_->gpui_handle(), kind, at.x, at.y, dx, dy,
                              0);
  }
  // One trackpad gesture whose fingers travel `dx`, `dy` points in `ms`.
  void Swipe(NSPoint at, int ms, double dx, double dy) {
    Scroll(kGpuiScrollKindBegan, at, 0, 0);
    double gone = 0;
    Motion(ms, [&](double t) {
      Scroll(kGpuiScrollKindUpdate, at, dx * (t - gone), dy * (t - gone));
      gone = t;
    });
    Scroll(kGpuiScrollKindEnded, at, 0, 0);
  }
  void Key(ui::KeyboardCode code) {
    for (auto type :
         {ui::EventType::kKeyPressed, ui::EventType::kKeyReleased}) {
      ui::KeyEvent event(type, code, ui::EF_NONE, base::TimeTicks::Now());
      ForwardKeyEventGpuiMac(view_->gpui_handle(), event);
    }
  }
  void Type(std::u16string_view text, int each_ms) {
    for (char16_t c : text) {
      ui::TextInputClient* client =
          view_->GetWidget()->GetInputMethod()->GetTextInputClient();
      if (client) {
        client->InsertText(
            std::u16string(1, c),
            ui::TextInputClient::InsertTextCursorBehavior::
                kMoveCursorAfterText);
      }
      Frames(each_ms);
    }
  }
  void Command(int id) { chrome::ExecuteCommand(browser(), id); }

  // ---- What is measured ----

  // `work` and the `after` ms in which what it started comes to rest.
  void Span(const std::string& name, int after, base::FunctionRef<void()> work) {
    SCOPED_TRACE(name);
    tasks_->Forget();
    LOG(INFO) << base::StringPrintf("FrameSpan begin=%s page=%s t=%.6f",
                                    name.c_str(), page_, Now());
    work();
    Frames(after);
    double load = 0;
    getloadavg(&load, 1);
    LOG(INFO) << base::StringPrintf("FrameSpan end=%s t=%.6f load=%.1f",
                                    name.c_str(), Now(), load);
    tasks_->Write();
  }
  // Nothing moves in the chrome, so nothing should be drawn.
  void Rest(const std::string& name) {
    Frames(700);
    Span("rest." + name, 700, [] {});
  }

  content::WebContents* Shown() { return view_->EffectiveActiveWebContents(); }

  // The page's own frames, by its animation clock.
  void WatchPage() {
    std::ignore = content::ExecJs(Shown(), R"(
      window.gaps = []; window.last = 0; window.watch = true;
      (function step(now) {
        if (window.last) gaps.push(now - last);
        window.last = now;
        if (window.watch) requestAnimationFrame(step);
      })(0);)", content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES);
  }
  void ReportPage(const char* name) {
    LOG(INFO) << "FramePageGaps name=" << name << " page=" << page_ << " "
              << content::EvalJs(Shown(), R"((() => {
        window.watch = false;
        const g = window.gaps.slice(2).sort((a, b) => a - b);
        const at = p => g.length ? g[Math.min(g.length - 1,
                                       Math.floor(g.length * p))] : 0;
        const missed = g.reduce((n, x) => n + Math.max(0,
                                       Math.round(x / 8.3333) - 1), 0);
        return `frames=${g.length} missed=${missed} p50=${at(.5).toFixed(2)}` +
               ` p95=${at(.95).toFixed(2)} max=${at(1).toFixed(2)}`;
      })())").ExtractString();
  }

  void Animate(content::WebContents* page) {
    EXPECT_TRUE(content::ExecJs(page, R"(
      if (!window.moving) {
        window.moving = true;
        const box = document.createElement('div');
        box.style.cssText = 'position:fixed;inset:auto 40px 40px auto;' +
            'width:240px;height:240px;border-radius:40px';
        document.body.append(box);
        let n = 0;
        (function step() {
          box.style.background = `hsl(${++n % 360},70%,60%)`;
          box.style.transform = `translateX(${Math.sin(n / 20) * 120}px)`;
          requestAnimationFrame(step);
        })();
      })", content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES));
  }

  void Sidebar();
  void Spaces();
  void CommandBar();
  void Tabs();
  void Surfaces();
  void Pages();
  void Window();
  void All();

  NSWindow* window_;
  std::unique_ptr<LongTasks> tasks_;
  base::FilePath aim_path_;
  base::DictValue aims_;
  bool aimed_ = false;
  const char* page_ = "still";
  raw_ptr<Browser> home_ = nullptr;
  std::vector<std::string> tabs_;
  const std::string space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string others_[2] = {
      base::Uuid::GenerateRandomV4().AsLowercaseString(),
      base::Uuid::GenerateRandomV4().AsLowercaseString()};
};

void TangentFrameRateTest::Sidebar() {
  Rest("window");
  const NSPoint list = NSMakePoint(110, 520);
  Span("sidebar.scroll", 500, [&] {
    Swipe(list, 900, 0, -900);
    Swipe(list, 900, 0, 1100);
  });
  Span("sidebar.hover", 350, [&] {
    Motion(1600, [&](double t) {
      Move(NSMakePoint(110, 240 + 640 * Swing(t)));
    });
  });
  for (int i = 0; i < 2; ++i) {
    Span("sidebar.collapse", 600,
         [&] { Command(TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR); });
    Span("sidebar.reveal", 600,
         [&] { Command(TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR); });
  }
  if (auto edge = Aim("edge", @"Sidebar")) {
    // The column's middle is known; its handle is on the right edge.
    const NSPoint from = NSMakePoint(edge->x * 2, 560);
    Span("sidebar.width", 400, [&] {
      Drag(from, 1600, [&](double t) {
        return NSMakePoint(from.x + 120 * Swing(t), 560);
      });
    });
  }
  if (auto folder = Aim("folder", @"Folder 1")) {
    for (int i = 0; i < 2; ++i) {
      Span("sidebar.folder", 500, [&] { Click(*folder); });
    }
  }
  if (auto row = Aim("row", @"Field notes 3")) {
    Span("sidebar.reorder", 600, [&] {
      Drag(*row, 1600, [&](double t) {
        return NSMakePoint(row->x + 4, row->y + 170 * Swing(t) + 34 * t);
      });
    });
  }
  for (int i = 0; i < 2; ++i) {
    Span("sidebar.newtab", 600, [&] { AddTab(home_, true, Page(70 + i)); });
    Frames(400);
    Span("sidebar.closetab", 600, [&] { Command(IDC_CLOSE_TAB); });
  }
  SelectTab(tabs_[0]);
  Frames(400);
}

void TangentFrameRateTest::Spaces() {
  auto to = Aim("space.studio", @"Studio");
  auto back = Aim("space.home", @"Field work");
  if (to && back) {
    for (int i = 0; i < 2; ++i) {
      Span("space.click", 700, [&] { Click(*to); });
      Span("space.click", 700, [&] { Click(*back); });
    }
  }
  const NSPoint list = NSMakePoint(110, 520);
  for (int i = 0; i < 2; ++i) {
    Span("space.swipe", 700, [&] { Swipe(list, 300, -190, 0); });
    Span("space.swipe", 700, [&] { Swipe(list, 300, 190, 0); });
  }
  SelectSpace(space_);
  SelectTab(tabs_[0]);
  Frames(500);
}

void TangentFrameRateTest::CommandBar() {
  Span("bar.open", 500, [&] { Command(IDC_NEW_TAB); });
  Rest("bar");
  Span("bar.type", 500, [&] { Type(u"field notes 1", 90); });
  Span("bar.select", 300, [&] {
    for (int i = 0; i < 5; ++i) {
      Key(ui::VKEY_DOWN);
      Frames(90);
    }
  });
  Rest("bar.results");
  Span("bar.close", 500, [&] { Key(ui::VKEY_ESCAPE); });
}

void TangentFrameRateTest::Tabs() {
  for (int i = 1; i < 5; ++i) {
    auto row = Aim("tab." + base::NumberToString(i),
                   base::SysUTF8ToNSString(
                       base::StringPrintf("Field notes %d", i + 4)));
    if (row)
      Span("tab.switch", 500, [&] { Click(*row); });
  }
  SelectTab(tabs_[0]);
  Frames(400);

  // One background tab's title changes, and nothing else.
  content::WebContents* background =
      service_->Resolve(TabTarget(tabs_[6])).contents;
  ASSERT_TRUE(background);
  Rest("tab.title");
  Span("tab.title", 500, [&] {
    for (int i = 0; i < 20; ++i) {
      EXPECT_TRUE(content::ExecJs(
          background, content::JsReplace("document.title = $1",
                                         base::StringPrintf("Notes, part %d", i)),
          content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES));
      Frames(100);
    }
    EXPECT_EQ(background->GetTitle(), u"Notes, part 19");
  });
  EXPECT_TRUE(content::ExecJs(background, "document.title = 'Field notes 6'"));
  Frames(400);

  // A link from a favorite to another site opens a Peek.
  if (auto favorite = Aim("favorite", @"Favorite 0")) {
    Click(*favorite);
    Frames(800);
    content::WebContents* anchor = Shown();
    const std::string go = content::JsReplace(
        "const a = document.querySelector('#out'); a.href = $1; a.click();",
        Page(90, kElsewhere));
    Span("peek.open", 900, [&] { std::ignore = content::ExecJs(anchor, go); });
    EXPECT_TRUE(view_->transplant_controller()->peek_presenter()->is_attached());
    Rest("peek");
    Span("peek.close", 700, [&] { Key(ui::VKEY_ESCAPE); });
    if (view_->transplant_controller()->peek_presenter()->is_attached()) {
      if (auto close = Aim("peek.close", @"Close Peek"))
        Span("peek.close", 700, [&] { Click(*close); });
    }
    std::ignore = content::ExecJs(anchor, go);
    Frames(1200);
    if (auto split = Aim("peek.split", @"Open Peek in Split"))
      Span("peek.split", 900, [&] { Click(*split); });
  }
  if (auto divider = Aim("divider", @"Resize split")) {
    if (page_[0] == 'm')
      Animate(Shown());
    Span("split.divider", 500, [&] {
      Drag(*divider, 1600, [&](double t) {
        return NSMakePoint(
            divider->x + 220 * std::sin(t * 2 * M_PI), divider->y);
      });
    });
  }
  SelectTab(tabs_[0]);
  Frames(700);
}

void TangentFrameRateTest::Surfaces() {
  Span("sheet.settings.open", 700, [&] { Command(IDC_OPTIONS); });
  Rest("sheet");
  Span("sheet.settings.scroll", 300,
       [&] { Swipe(NSMakePoint(NSWidth(window_.frame) / 2, 560), 700, 0, -500); });
  // Settings is a tab of its own.
  Span("sheet.settings.close", 600, [&] { Command(IDC_CLOSE_TAB); });
  SelectTab(tabs_[0]);
  Frames(400);
  Span("sheet.about.open", 700, [&] { Command(IDC_ABOUT); });
  Span("sheet.about.close", 600, [&] { Key(ui::VKEY_ESCAPE); });
  Span("library.open", 700, [&] { Command(IDC_SHOW_HISTORY); });
  Rest("library");
  Span("library.scroll", 300,
       [&] { Swipe(NSMakePoint(NSWidth(window_.frame) / 2, 560), 700, 0, -600); });
  // History is a tab too.
  Span("library.close", 600, [&] { Command(IDC_CLOSE_TAB); });
  SelectTab(tabs_[0]);
  Frames(400);

  if (auto site = Aim("site", @"Site settings")) {
    Span("menu.site.open", 500, [&] { Click(*site); });
    Rest("menu");
    Span("menu.site.hover", 200, [&] {
      Motion(700, [&](double t) {
        Move(NSMakePoint(site->x, site->y + 40 + 200 * Swing(t)));
      });
    });
    Span("menu.site.close", 500, [&] { Click(*site); });
  }
  if (auto reload = Aim("reload", @"Reload")) {
    Span("tooltip", 900, [&] { Move(*reload); });
    Rest("tooltip");
    Span("tooltip.leave", 400, [&] { Move(NSMakePoint(110, 600)); });
  }

  Span("theme.open", 500,
       [&] { OpenThemePickerGpuiMac(view_->gpui_handle(), space_); });
  Rest("theme");
  if (auto colour = Aim("colour", @"Colour 1")) {
    auto dial = Aim("dial", @"Colour");
    Span("theme.drag", 400, [&] {
      DragCard(*colour, 1600, [&](double t) {
        const double turn = t * 2 * M_PI;
        return NSMakePoint(dial->x + 80 * std::cos(turn),
                           dial->y + 80 * std::sin(turn));
      });
    });
  }
  Span("theme.close", 500, [&] { Key(ui::VKEY_ESCAPE); });

  // A song in a tab that is not shown.
  const std::array<uint8_t, 16> bytes =
      TangentTabId::ToBytes(base::Uuid::ParseLowercase(tabs_[6]));
  Span("media.arrive", 700, [&] {
    WindowSetMediaGpuiMac(view_->gpui_handle(), &bytes, profile_key_,
                          "A long song about the river", true, true, true, {},
                          true, false);
    WindowSetMediaPositionGpuiMac(view_->gpui_handle(), 240000, 30000, 1.0);
  });
  Rest("media");
  if (auto chip = Aim("media", @"Pause")) {
    Span("media.expand", 600, [&] { Move(*chip); });
    Span("media.playing", 1000, [] {});
    Span("media.shrink", 500, [&] { Move(NSMakePoint(110, 300)); });
  }
  Span("media.leave", 600, [&] {
    WindowSetMediaGpuiMac(view_->gpui_handle(), nullptr, "", "", false, false,
                          false, {}, false, false);
  });
}

void TangentFrameRateTest::Pages() {
  auto scroll = [&](const char* name) {
    content::WebContents* page = Shown();
    content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
    const gfx::Rect box = page->GetContainerBounds();
    const gfx::Point at(box.width() / 2, box.height() / 2);
    WatchPage();
    Span(name, 300, [&] {
      double gone = 0;
      auto phase = blink::WebMouseWheelEvent::kPhaseBegan;
      Motion(1600, [&](double t) {
        const double to = 2400 * Swing(t);
        const int step = std::lround(to - gone);
        gone += step;
        content::SimulateMouseWheelEvent(page, at, gfx::Vector2d(0, -step),
                                         phase);
        phase = blink::WebMouseWheelEvent::kPhaseChanged;
      });
      content::SimulateMouseWheelEvent(page, at, gfx::Vector2d(),
                                       blink::WebMouseWheelEvent::kPhaseEnded);
    });
    ReportPage(name);
  };
  scroll("page.scroll");
  content::WebContents* other = service_->Resolve(TabTarget(tabs_[2])).contents;
  std::ignore = content::ExecJs(
      other, content::JsReplace("location = $1",
                                embedded_test_server()->GetURL(kNotes,
                                                               "/slow/2")),
      content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES);
  Frames(700);
  EXPECT_TRUE(other->IsLoading());
  scroll("page.scroll.loading");
  other->Stop();
  Frames(400);
}

void TangentFrameRateTest::Window() {
  const NSRect full = window_.frame;
  // Chromium's own "press Esc" notice.
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting hint(
      "SubtleNotificationView");
  Span("window.resize", 500, [&] {
    Motion(1600, [&](double t) {
      NSRect to = full;
      to.size.width -= 420 * Swing(t);
      to.size.height -= 260 * Swing(t);
      to.origin.y = NSMaxY(full) - NSHeight(to);
      [window_ setFrame:to display:YES];
    });
  });
  for (bool on : {true, false}) {
    Span(on ? "window.fullscreen" : "window.windowed", 1800,
         [&] { [window_ toggleFullScreen:nil]; });
    LOG(INFO) << "FrameFullscreen wanted=" << on << " is="
              << bool(window_.styleMask & NSWindowStyleMaskFullScreen)
              << " size=" << NSWidth(window_.frame) << "x"
              << NSHeight(window_.frame);
  }
  [window_ setFrame:full display:YES];
  Frames(500);
}

void TangentFrameRateTest::All() {
  Sidebar();
  Spaces();
  CommandBar();
  Tabs();
  Surfaces();
  Pages();
  Window();
}

// Every tab of the seed is on one host with an icon of its own, as a document
// and a sheet of one site are. Each icon is found once: tabs that shared one
// place for it took it from each other, and the whole list was pushed again
// 60 times a second for as long as both were open.
IN_PROC_BROWSER_TEST_F(TangentFrameRateTest, TabsOfOneSiteKeepTheirOwnIcons) {
  TangentFaviconController* icons = view_->favicon_controller();
  // Beside other tests the last icons can take seconds to arrive. The count
  // has to come to rest, and the list pushed over and over never does.
  int pushes = -1;
  for (int i = 0; i < 30 && pushes != icons->pushes_for_testing(); ++i) {
    pushes = icons->pushes_for_testing();
    Frames(1000);
  }
  EXPECT_EQ(icons->pushes_for_testing(), pushes);
  EXPECT_LE(pushes, 2 * kLive);
  auto icon = [&](int i) {
    content::WebContents* page = service_->Resolve(TabTarget(tabs_[i])).contents;
    return browser_view_internal::LiveFaviconPng(icons, page, false);
  };
  for (int i = 0; i < 4; ++i) {
    EXPECT_FALSE(icon(i).empty());
    EXPECT_NE(icon(i), icon(i + 1)) << i;
  }
}

// The next space's list is built while two fingers rest on the pad. What a
// swipe brings is still that space as it is now, its rows take a press, and a
// swipe that stops short or never starts leaves the window where it was.
IN_PROC_BROWSER_TEST_F(TangentFrameRateTest, ASwipeBringsTheSpaceBesideIt) {
  const NSPoint list = NSMakePoint(110, 520);
  auto space = [&] {
    return service_->CommittedSpaceId(view_->viewport_id());
  };
  auto label = [](int n) {
    return base::SysUTF8ToNSString(base::StringPrintf("Field notes %d", n));
  };
  // Presses the row of page `n` and expects that page in the window.
  auto press = [&](int n) {
    SCOPED_TRACE(n);
    auto row = Aim("row." + base::NumberToString(n), label(n));
    ASSERT_TRUE(row);
    Click(*row);
    Frames(500);
    EXPECT_EQ(Shown()->GetLastCommittedURL(), Page(n));
  };

  // The space is there, with its own rows only, and has come to rest.
  auto arrives = [&](const std::string& wanted, int gone, int here) {
    const bool there = base::test::RunUntil([&] {
      return space() == wanted && !Find(window_, label(gone)) &&
             Find(window_, label(here));
    });
    Frames(700);
    return there;
  };

  // Fingers that rest and lift.
  Scroll(kGpuiScrollKindBegan, list, 0, 0);
  Frames(200);
  Scroll(kGpuiScrollKindEnded, list, 0, 0);
  Frames(300);
  EXPECT_EQ(space(), space_);
  press(7);

  // A swipe over a tenth of the list.
  Swipe(list, 600, -24, 0);
  Frames(700);
  EXPECT_EQ(space(), space_);
  press(8);

  // A tab opens in the next space after its list was built.
  Scroll(kGpuiScrollKindBegan, list, 0, 0);
  Frames(200);
  Browser* studio = service_->SpaceHostBrowser(others_[0]);
  ASSERT_TRUE(studio);
  AddTab(studio, false, Page(90));
  EXPECT_TRUE(content::WaitForLoadStop(
      studio->tab_strip_model()->GetWebContentsAt(
          studio->tab_strip_model()->count() - 1)));
  Frames(200);
  Swipe(list, 300, -190, 0);
  ASSERT_TRUE(arrives(others_[0], 7, 90));
  press(90);

  Swipe(list, 300, 190, 0);
  ASSERT_TRUE(arrives(space_, 90, 7));
  press(7);
}

IN_PROC_BROWSER_TEST_F(TangentFrameRateTest, MANUAL_StillPage) {
  All();
}

IN_PROC_BROWSER_TEST_F(TangentFrameRateTest, MANUAL_MovingPage) {
  page_ = "moving";
  for (int i : {0, 5, 6, 7, 8})
    Animate(service_->Resolve(TabTarget(tabs_[i])).contents);
  All();
}

}  // namespace
}  // namespace tangent::presentation_test
