// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Does a hidden Tangent tab, held by the agent endpoint, behave like a visible
// one? The gates assert; the measurements are logged and recorded as test
// properties.
//
// Every tab here lives in a hidden space host that no viewport displays, in
// a process whose activation policy keeps it in the background
// (TangentBrowserTestBase), so "occluded and backgrounded" is the default.

#include <memory>
#include <optional>
#include <string>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/process/process.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/task/sequenced_task_runner.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/test/agent_test_util.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

using agent_test::RawClient;
using agent_test::RecordingDelegate;
using workspace::Status;

// The page under test: a button that repaints on click, a text input, and a
// cross-site iframe with its own button.
constexpr char kPage[] = R"(<!doctype html>
<style>body{margin:0} #b{width:200px;height:100px;background:#c00}
iframe{position:absolute;left:0;top:200px;width:200px;height:100px;border:0}</style>
<button id=b onclick="this.style.background='#0c0';this.dataset.clicked='yes'">b</button>
<input id=i>
<iframe src="%FRAME%"></iframe>)";

constexpr char kFrame[] = R"(<!doctype html>
<style>body{margin:0} button{width:200px;height:100px}</style>
<button onclick="document.body.dataset.clicked='yes'">f</button>)";

// One second of rAF, then the worst of twenty 10 ms timers. The rAF window is
// timed by a timer, so a page with no frames still answers (late, when
// throttled), and the negative control measures instead of hanging.
// $1 is the number of 10 ms timer samples the drift is the worst of.
constexpr char kMeasure[] = R"((async () => {
  const t0 = performance.now();
  let frames = 0;
  let open = true;
  const tick = () => { if (open) { frames++; requestAnimationFrame(tick); } };
  requestAnimationFrame(tick);
  await new Promise(r => setTimeout(r, 1000));
  open = false;
  const fps = frames * 1000 / (performance.now() - t0);
  let drift = 0;
  for (let n = 0; n < $1; n++) {
    const t = performance.now();
    await new Promise(r => setTimeout(r, 10));
    drift = Math.max(drift, performance.now() - t - 10);
  }
  return JSON.stringify({fps, drift, visibility: document.visibilityState,
                         focus: document.hasFocus()});
})())";

struct Measurement {
  double fps = 0;
  double drift = 0;
  std::string visibility;
  bool focus = false;
  base::Process::Priority priority = base::Process::Priority::kBestEffort;
};

std::string PriorityName(base::Process::Priority priority) {
  switch (priority) {
    case base::Process::Priority::kBestEffort:
      return "best-effort";
    case base::Process::Priority::kUserVisible:
      return "user-visible";
    case base::Process::Priority::kUserBlocking:
      return "user-blocking";
  }
  return "unknown";
}

std::unique_ptr<net::test_server::HttpResponse> Serve(
    const net::test_server::EmbeddedTestServer* server,
    const net::test_server::HttpRequest& request) {
  auto response = std::make_unique<net::test_server::BasicHttpResponse>();
  response->set_content_type("text/html");
  if (request.relative_url == "/page.html") {
    std::string page = kPage;
    const std::string frame = server->GetURL("b.test", "/frame.html").spec();
    page.replace(page.find("%FRAME%"), 7, frame);
    response->set_content(page);
  } else if (request.relative_url == "/frame.html") {
    response->set_content(kFrame);
  } else {
    return nullptr;
  }
  return response;
}

class TangentAgentFoundationTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&Serve, embedded_test_server()));
    ASSERT_TRUE(embedded_test_server()->Start());

    BrowserView* browser_view = BrowserView::GetBrowserViewForBrowser(browser());
    TangentBrowserView* view =
        browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                     : nullptr;
    ASSERT_NE(view, nullptr);
    view->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view->has_gpui_bridge());
    service_ = TangentWorkspaceService::GetInstance();
    service_->EnsureCatalogInitialized(
        browser()->GetProfile()->GetBaseName().AsUTF8Unsafe());

    auto delegate = std::make_unique<RecordingDelegate>();
    delegate_ = delegate.get();
    TangentAgentSessions::GetInstance()->SetDelegateForTesting(
        std::move(delegate));
  }

  void TearDownOnMainThread() override {
    for (const auto& [attach, ok] : delegate_->attached) {
      TangentAgentSessions::GetInstance()->Detach(attach);
    }
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  // A fresh space of the test profile with a bound hidden host.
  Browser* AddBoundSpace(const std::string& space_id) {
    Profile* profile = browser()->GetProfile();
    const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(space_id, profile_key, "Agent", "", {}, 0.0,
                                 0, 0.0, added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(space_id,
                                                                   profile);
    EXPECT_TRUE(registered);
    if (!registered) {
      return nullptr;
    }
    base::test::TestFuture<Status> bound;
    service_->BindHost(space_id, profile_key, registered->handle,
                       bound.GetCallback());
    EXPECT_EQ(bound.Get(), Status::kOk);
    return registered->browser.get();
  }

  // A tab in a fresh hidden space host that no viewport displays.
  content::WebContents* OpenHiddenTab() {
    Browser* host =
        AddBoundSpace(base::Uuid::GenerateRandomV4().AsLowercaseString());
    if (!host) {
      return nullptr;
    }
    content::WebContents* contents = chrome::AddAndReturnTabAt(
        host, embedded_test_server()->GetURL("a.test", "/page.html"), -1,
        /*foreground=*/true);
    EXPECT_TRUE(content::WaitForLoadStop(contents));
    return contents;
  }

  // Attaches one agent session through the production adapter, which takes
  // the hold. Returns its attach id.
  uint64_t AttachAgent(content::WebContents* contents) {
    const uint64_t attach = next_attach_++;
    TangentAgentSessions::GetInstance()->Attach(
        attach, content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId());
    EXPECT_TRUE(delegate_->attached[attach]);
    return attach;
  }

  // Sends one command on an agent session and waits for the reply.
  base::DictValue Call(uint64_t attach,
                       const std::string& method,
                       base::DictValue params = {}) {
    const int id = next_command_++;
    base::DictValue command;
    command.Set("id", id);
    command.Set("method", method);
    command.Set("params", std::move(params));
    TangentAgentSessions::GetInstance()->Dispatch(
        attach, base::WriteJson(command).value_or("{}"));
    std::optional<base::DictValue> reply;
    EXPECT_TRUE(base::test::RunUntil([&] {
      reply = delegate_->Reply(attach, id);
      return reply.has_value();
    })) << method;
    return reply ? std::move(*reply) : base::DictValue();
  }

  // A throttled tab runs each timer sample after up to a second, so a
  // measurement of one takes few samples.
  Measurement Measure(content::WebContents* contents, int drift_samples = 20) {
    Measurement m;
    const std::string json =
        content::EvalJs(contents, base::ReplaceStringPlaceholders(
                                      kMeasure,
                                      {base::NumberToString(drift_samples)},
                                      nullptr))
            .ExtractString();
    std::optional<base::DictValue> dict =
        base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
    EXPECT_TRUE(dict) << json;
    if (dict) {
      m.fps = dict->FindDouble("fps").value_or(0);
      m.drift = dict->FindDouble("drift").value_or(1e9);
      m.visibility = *dict->FindString("visibility");
      m.focus = dict->FindBool("focus").value_or(false);
    }
    m.priority = contents->GetPrimaryMainFrame()->GetProcess()->GetPriority();
    return m;
  }

  void Record(const std::string& name, const Measurement& m) {
    LOG(WARNING) << "agent-foundation " << name << ": fps=" << m.fps
                 << " drift_ms=" << m.drift << " visibility=" << m.visibility
                 << " focus=" << m.focus
                 << " priority=" << PriorityName(m.priority);
    RecordProperty(name + "_fps", base::NumberToString(m.fps));
    RecordProperty(name + "_drift_ms", base::NumberToString(m.drift));
    RecordProperty(name + "_priority", PriorityName(m.priority));
  }

  void ExpectForeground(const Measurement& m) {
    EXPECT_GE(m.fps, 55.0);
    // Chromium lets every timer run up to 8 ms late (base::kDefaultLeeway),
    // a visible tab's too. A throttled one runs about a second late.
    EXPECT_LT(m.drift, 20.0);
    EXPECT_EQ(m.visibility, "visible");
    // The hold votes "agent actuating a background tab", which Chromium
    // ranks kUserVisible; with kUserVisibleProcessPriority off (the default)
    // the launcher applies kUserVisible as kUserBlocking. What must not
    // happen is best-effort, where the OS starves the renderer's timers.
    EXPECT_NE(m.priority, base::Process::Priority::kBestEffort)
        << PriorityName(m.priority);
  }

  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  raw_ptr<RecordingDelegate> delegate_ = nullptr;
  uint64_t next_attach_ = 1;
  int next_command_ = 1;
};

// Gate 1. Negative control first: the same hidden tab, unheld, throttles.
IN_PROC_BROWSER_TEST_F(TangentAgentFoundationTest, HeldHiddenTabRendersAsForeground) {
  content::WebContents* contents = OpenHiddenTab();
  ASSERT_TRUE(contents);
  ASSERT_EQ(contents->GetVisibility(), content::Visibility::HIDDEN);

  const Measurement unheld = Measure(contents, /*drift_samples=*/2);
  Record("unheld", unheld);
  EXPECT_EQ(unheld.visibility, "hidden");
  EXPECT_LT(unheld.fps, 5.0) << "a hidden tab is expected to produce no frames";

  AttachAgent(contents);
  ASSERT_TRUE(TangentAgentSessions::GetInstance()->IsHeldForTesting(contents));
  const Measurement held = Measure(contents);
  Record("held", held);
  ExpectForeground(held);
  EXPECT_TRUE(held.focus) << "the hold's internal session emulates focus";

  // The visibility FACT is unchanged: unclaimed contents in an internal host
  // stays HIDDEN (docs/tab-model.md), and the system invariants hold.
  EXPECT_EQ(contents->GetVisibility(), content::Visibility::HIDDEN);
  const TangentInvariantResult invariants = TangentInvariants::Check();
  EXPECT_TRUE(invariants.ok()) << invariants.ToValue();
}

// Gate 1, past the 5-minute intensive-throttling threshold. Run by hand:
//   --gtest_filter=*MANUAL_HeldTabPastIntensiveThrottling
//   --test-launcher-timeout=600000 --ui-test-action-max-timeout=600000
IN_PROC_BROWSER_TEST_F(TangentAgentFoundationTest,
                       MANUAL_HeldTabPastIntensiveThrottling) {
  content::WebContents* contents = OpenHiddenTab();
  ASSERT_TRUE(contents);
  AttachAgent(contents);
  base::RunLoop run_loop;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, run_loop.QuitClosure(), base::Minutes(5) + base::Seconds(20));
  run_loop.Run();
  const Measurement late = Measure(contents);
  Record("held_after_5m", late);
  ExpectForeground(late);
}

// Gate 2. A session Tangent does not mediate turns focus emulation on and
// off, overrides and clears the size, and detaches. The hold survives it.
IN_PROC_BROWSER_TEST_F(TangentAgentFoundationTest, HoldSurvivesOtherSessions) {
  content::WebContents* contents = OpenHiddenTab();
  ASSERT_TRUE(contents);
  AttachAgent(contents);

  RawClient other(content::DevToolsAgentHost::GetOrCreateFor(contents));
  ASSERT_TRUE(other.Attach());
  base::DictValue on;
  on.Set("enabled", true);
  other.Call("Emulation.setFocusEmulationEnabled", std::move(on));
  base::DictValue off;
  off.Set("enabled", false);
  other.Call("Emulation.setFocusEmulationEnabled", std::move(off));
  base::DictValue metrics;
  metrics.Set("width", 400);
  metrics.Set("height", 300);
  metrics.Set("deviceScaleFactor", 1);
  metrics.Set("mobile", false);
  other.Call("Emulation.setDeviceMetricsOverride", std::move(metrics));
  other.Call("Emulation.clearDeviceMetricsOverride");
  other.Detach();

  const Measurement after = Measure(contents);
  Record("after_other_session", after);
  ExpectForeground(after);
}

// Gate 3. Input lands in a held hidden tab, including in a cross-process
// iframe, and a screenshot shows the change.
IN_PROC_BROWSER_TEST_F(TangentAgentFoundationTest, InputLandsInHeldHiddenTab) {
  content::WebContents* contents = OpenHiddenTab();
  ASSERT_TRUE(contents);
  const uint64_t attach = AttachAgent(contents);

  content::RenderFrameHost* main = contents->GetPrimaryMainFrame();
  content::RenderFrameHost* child = content::ChildFrameAt(main, 0);
  ASSERT_TRUE(child);
  EXPECT_NE(child->GetProcess(), main->GetProcess())
      << "the iframe must be out of process for this gate to mean anything";

  base::DictValue shot_params;
  shot_params.Set("format", "png");
  const base::DictValue first =
      Call(attach, "Page.captureScreenshot", shot_params.Clone());
  const std::string* before = first.FindStringByDottedPath("result.data");
  ASSERT_TRUE(before) << first.DebugString();

  const auto click = [&](int x, int y) {
    for (const char* type : {"mousePressed", "mouseReleased"}) {
      base::DictValue params;
      params.Set("type", type);
      params.Set("x", x);
      params.Set("y", y);
      params.Set("button", "left");
      params.Set("clickCount", 1);
      Call(attach, "Input.dispatchMouseEvent", std::move(params));
    }
  };
  click(100, 50);
  EXPECT_EQ(content::EvalJs(contents, "b.dataset.clicked"), "yes");

  click(100, 250);
  EXPECT_EQ(content::EvalJs(child, "document.body.dataset.clicked ?? ''"),
            "yes");

  ASSERT_TRUE(content::ExecJs(contents, "i.focus()"));
  for (const char* type : {"keyDown", "keyUp"}) {
    base::DictValue key;
    key.Set("type", type);
    key.Set("key", "x");
    key.Set("code", "KeyX");
    key.Set("windowsVirtualKeyCode", 88);
    if (std::string(type) == "keyDown") {
      key.Set("text", "x");
    }
    Call(attach, "Input.dispatchKeyEvent", std::move(key));
  }
  EXPECT_EQ(content::EvalJs(contents, "i.value"), "x");

  const base::DictValue second =
      Call(attach, "Page.captureScreenshot", std::move(shot_params));
  const std::string* after = second.FindStringByDottedPath("result.data");
  ASSERT_TRUE(after) << second.DebugString();
  EXPECT_FALSE(before->empty());
  EXPECT_NE(*before, *after) << "the click repainted the button";
}

// Finding 4: where stock Target.createTarget and activateTarget land today,
// through a browser-level session Tangent does not mediate. Recorded, not
// asserted: this is the defect the endpoint removes.
IN_PROC_BROWSER_TEST_F(TangentAgentFoundationTest, Finding4StockTargetLanding) {
  // The window shows a space of the profile, as every window does once its
  // startup space commits; a target the agent creates lands in that space.
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_NE(view, nullptr);
  base::test::TestFuture<workspace::SelectionOutcome> selected;
  service_->SelectSpace(view->viewport_id(), space_id, selected.GetCallback());
  ASSERT_EQ(selected.Get(), workspace::SelectionOutcome::kCommitted);

  RawClient browser_session(content::DevToolsAgentHost::CreateForBrowser(
      nullptr, content::DevToolsAgentHost::CreateServerSocketCallback()));
  ASSERT_TRUE(browser_session.Attach());

  base::DictValue create;
  create.Set("url", "about:blank");
  base::DictValue created =
      browser_session.Call("Target.createTarget", std::move(create));
  const std::string* target_id =
      created.FindStringByDottedPath("result.targetId");
  ASSERT_TRUE(target_id) << created;
  scoped_refptr<content::DevToolsAgentHost> host =
      content::DevToolsAgentHost::GetForId(*target_id);
  content::WebContents* contents = host ? host->GetWebContents() : nullptr;
  ASSERT_TRUE(contents);
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  Browser* owner =
      tab ? BrowserForInterface(tab->GetBrowserWindowInterface()) : nullptr;
  const std::string role =
      owner ? base::NumberToString(static_cast<int>(GetInternalBrowserRole(
                  owner->GetSessionID().id())))
            : "none";
  const bool in_user_window = owner == browser();
  LOG(WARNING) << "agent-foundation finding 4: stock createTarget landed in "
               << (in_user_window ? "the user's window" : "another Browser")
               << ", internal role " << role;
  RecordProperty("finding4_create_owner",
                 in_user_window ? "user-window" : "other-browser");
  RecordProperty("finding4_create_role", role);

  const int active_before =
      browser()->tab_strip_model()->active_index();
  base::DictValue activate;
  activate.Set("targetId", *target_id);
  base::DictValue activated =
      browser_session.Call("Target.activateTarget", std::move(activate));
  const bool moved_user_view =
      browser()->tab_strip_model()->active_index() != active_before;
  LOG(WARNING) << "agent-foundation finding 4: stock activateTarget replied "
               << activated << "; the user's window active tab "
               << (moved_user_view ? "moved" : "did not move");
  RecordProperty("finding4_activate_moved_user_view",
                 moved_user_view ? "yes" : "no");
}

}  // namespace
}  // namespace tangent
