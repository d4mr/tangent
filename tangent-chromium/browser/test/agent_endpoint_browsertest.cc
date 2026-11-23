// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The Chromium half of the agent endpoint: the endpoint starts with the bridge,
// the window-free gateways never touch a viewport, the sessions adapter holds
// and releases tabs, and a client on the real socket drives a background tab
// while the user's view stays put.
// The indicators the overlay draws follow the client's input.

#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/base64.h"
#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/files/scoped_file.h"
#include "base/json/json_reader.h"
#include "base/no_destructor.h"
#include "base/json/json_writer.h"
#include "base/path_service.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/test/base/ui_test_utils.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/agent/tangent_agent_bridge.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/agent_test_util.h"
#include "tangent/browser/test/sheet_test_util.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "third_party/blink/public/common/input/web_mouse_event.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/geometry/point.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

using agent_test::RecordingDelegate;
using workspace::Status;
using workspace::TabTarget;

base::FilePath SocketPath() {
  base::FilePath user_data;
  base::PathService::Get(chrome::DIR_USER_DATA, &user_data);
  return user_data.Append("Tangent").Append("agent").Append("endpoint.sock");
}

// The socket the published path links to: it lives in a short private
// directory because sun_path cannot hold most user-data paths, this test
// launcher's included.
base::FilePath SocketTarget() {
  base::ScopedAllowBlockingForTesting allow_blocking;
  base::FilePath target;
  return base::ReadSymbolicLink(SocketPath(), &target) ? target : SocketPath();
}

// A client on the endpoint's socket, in this process. Reads never block the
// UI thread, which has to keep running the effects the endpoint asks for.
class SocketClient {
 public:
  bool Connect() {
    fd_.reset(socket(AF_UNIX, SOCK_STREAM, 0));
    sockaddr_un address = {};
    address.sun_family = AF_UNIX;
    const std::string path = SocketTarget().value();
    if (!fd_.is_valid() || path.size() >= sizeof(address.sun_path)) {
      return false;
    }
    path.copy(address.sun_path, path.size());
    return connect(fd_.get(), reinterpret_cast<sockaddr*>(&address),
                   sizeof(address)) == 0;
  }

  // Sends one command and waits for the reply with its id.
  base::DictValue Call(const std::string& method,
                       base::DictValue params = {},
                       const std::string& session_id = {}) {
    const int id = Send(method, std::move(params), session_id);
    std::optional<base::DictValue> reply;
    EXPECT_TRUE(base::test::RunUntil([&] {
      Drain();
      reply = Take(id);
      return reply.has_value();
    })) << method << " got no reply";
    return reply ? std::move(*reply) : base::DictValue();
  }

  // Waits for a message that answers no command: a connection-level error.
  base::DictValue Unsolicited() {
    std::optional<base::DictValue> found;
    EXPECT_TRUE(base::test::RunUntil([&] {
      Drain();
      for (auto it = messages_.begin(); it != messages_.end(); ++it) {
        if (!it->FindInt("id")) {
          found = std::move(*it);
          messages_.erase(it);
          return true;
        }
      }
      return false;
    })) << "no connection-level message";
    return found ? std::move(*found) : base::DictValue();
  }

  // The reply to command `id`, if it has come.
  std::optional<base::DictValue> Poll(int id) {
    Drain();
    return Take(id);
  }

  // Sends one command without waiting: its id.
  int Send(const std::string& method,
           base::DictValue params = {},
           const std::string& session_id = {}) {
    const int id = next_id_++;
    base::DictValue command;
    command.Set("id", id);
    command.Set("method", method);
    command.Set("params", std::move(params));
    if (!session_id.empty()) {
      command.Set("sessionId", session_id);
    }
    std::string frame = base::WriteJson(command).value_or("{}");
    frame.push_back('\0');
    EXPECT_EQ(write(fd_.get(), frame.data(), frame.size()),
              static_cast<ssize_t>(frame.size()));
    return id;
  }

 private:
  void Drain() {
    char buffer[64 * 1024];
    ssize_t read = 0;
    while ((read = recv(fd_.get(), buffer, sizeof(buffer), MSG_DONTWAIT)) >
           0) {
      pending_.append(buffer, read);
    }
    size_t end = 0;
    while ((end = pending_.find('\0')) != std::string::npos) {
      if (std::optional<base::DictValue> message = base::JSONReader::ReadDict(
              pending_.substr(0, end), base::JSON_PARSE_RFC)) {
        messages_.push_back(std::move(*message));
      }
      pending_.erase(0, end + 1);
    }
  }

  std::optional<base::DictValue> Take(int id) {
    for (auto it = messages_.begin(); it != messages_.end(); ++it) {
      if (it->FindInt("id") == id) {
        base::DictValue found = std::move(*it);
        messages_.erase(it);
        return found;
      }
    }
    return std::nullopt;
  }

  base::ScopedFD fd_;
  std::string pending_;
  std::vector<base::DictValue> messages_;
  int next_id_ = 1;
};

class TangentAgentEndpointTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
    BrowserView* browser_view = BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                         : nullptr;
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view_->has_gpui_bridge());
    service_ = TangentWorkspaceService::GetInstance();
    profile_key_ = ProfileRuntimeKey(browser()->GetProfile());
    service_->EnsureCatalogInitialized(profile_key_);
    // The bridge posts the endpoint's start.
    ASSERT_TRUE(base::test::RunUntil(
        [] { return TangentAgentSessions::GetInstance()->started(); }));
  }

  void UseRecordingDelegate() {
    auto delegate = std::make_unique<RecordingDelegate>();
    delegate_ = delegate.get();
    TangentAgentSessions::GetInstance()->SetDelegateForTesting(
        std::move(delegate));
  }

  std::string CreateSpace() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<Status> created;
    service_->CreateDetachedSpace(space_id, profile_key_, "Agent",
                                  TangentAgentSessions::kAgentSpaceIcon,
                                  created.GetCallback());
    EXPECT_EQ(created.Get(), Status::kOk);
    return space_id;
  }

  std::optional<TabTarget> OpenTab(const std::string& space_id,
                                   const GURL& url) {
    base::test::TestFuture<std::optional<TabTarget>> opened;
    service_->OpenTabInSpace(space_id, url, opened.GetCallback());
    return opened.Get();
  }

  // Pairs an unpaired client the way the pairing UI does, creates a tab at
  // `url` and attaches a flat session to it: {target id, session id}.
  std::pair<std::string, std::string> PairCreateAndAttach(SocketClient& client,
                                                          const GURL& url) {
    base::DictValue create;
    create.Set("url", url.spec());
    std::optional<base::DictValue> created;
    {
      bool answered = false;
      base::RepeatingTimer answer;
      answer.Start(FROM_HERE, base::Milliseconds(20),
                   base::BindLambdaForTesting([&] {
                     if (const uint64_t prompt = AgentPendingPromptGpuiMac();
                         prompt && !answered && sheet_test::SheetText()) {
                       AgentAnswerPairingGpuiMac(prompt, profile_key_,
                                                 /*sealed=*/false);
                       answered = true;
                     }
                   }));
      created = client.Call("Target.createTarget", std::move(create));
      EXPECT_TRUE(answered);
      // Answered elsewhere: the sheet is withdrawn.
      EXPECT_TRUE(
          base::test::RunUntil([] { return !sheet_test::SheetText(); }));
    }
    const std::string* target_id =
        created->FindStringByDottedPath("result.targetId");
    EXPECT_TRUE(target_id) << *created;
    if (!target_id) {
      return {};
    }
    base::DictValue attach;
    attach.Set("targetId", *target_id);
    attach.Set("flatten", true);
    base::DictValue attached =
        client.Call("Target.attachToTarget", std::move(attach));
    const std::string* session =
        attached.FindStringByDottedPath("result.sessionId");
    EXPECT_TRUE(session) << attached;
    return {*target_id, session ? *session : std::string()};
  }

  std::string ViewportSpace() const {
    return service_->CommittedSpaceId(view_->viewport_id());
  }
  std::string DisplayedTab() const {
    return service_->DisplayedTabId(view_->viewport_id());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  raw_ptr<RecordingDelegate> delegate_ = nullptr;
  std::string profile_key_;
};

// The wiring that starts the endpoint is live. Removing the start from the
// bridge loader fails this, not just a unit test.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, EndpointStartsWithTheBridge) {
  base::ScopedAllowBlockingForTesting allow_blocking;
  // The published path is a link in an owner-only directory, even though
  // this launcher's user-data path is too long for sun_path.
  struct stat link = {};
  ASSERT_EQ(lstat(SocketPath().value().c_str(), &link), 0)
      << SocketPath() << " is missing";
  EXPECT_TRUE(S_ISLNK(link.st_mode));
  EXPECT_GE(SocketPath().value().size(), sizeof(sockaddr_un::sun_path))
      << "this test no longer covers a user-data path sun_path cannot hold";
  struct stat link_directory = {};
  ASSERT_EQ(stat(SocketPath().DirName().value().c_str(), &link_directory), 0);
  EXPECT_EQ(link_directory.st_mode & 0777u, 0700u);
  // It names a socket only this user can reach.
  const base::FilePath target = SocketTarget();
  EXPECT_LT(target.value().size(), sizeof(sockaddr_un::sun_path));
  struct stat info = {};
  ASSERT_EQ(lstat(target.value().c_str(), &info), 0) << target << " is missing";
  EXPECT_TRUE(S_ISSOCK(info.st_mode));
  EXPECT_EQ(info.st_mode & 0777u, 0600u);
  EXPECT_EQ(info.st_uid, getuid());
  struct stat directory = {};
  ASSERT_EQ(lstat(target.DirName().value().c_str(), &directory), 0);
  EXPECT_TRUE(S_ISDIR(directory.st_mode));
  EXPECT_EQ(directory.st_mode & 0777u, 0700u);
  EXPECT_EQ(directory.st_uid, getuid());
}

IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest,
                       WindowFreeOpenAndCloseLeaveTheViewportAlone) {
  const std::string viewport_space = ViewportSpace();
  const std::string displayed = DisplayedTab();
  const std::string space_id = CreateSpace();
  EXPECT_EQ(ViewportSpace(), viewport_space) << "creating moved the view";

  const std::optional<TabTarget> tab =
      OpenTab(space_id, embedded_test_server()->GetURL("a.test", "/title1.html"));
  ASSERT_TRUE(tab);
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      service_->Resolve(*tab);
  ASSERT_TRUE(resolved);
  EXPECT_EQ(resolved.space_id->value(), space_id);
  EXPECT_FALSE(resolved.is_favorite);
  EXPECT_EQ(resolved.contents->GetVisibility(), content::Visibility::HIDDEN);
  EXPECT_EQ(ViewportSpace(), viewport_space) << "opening moved the view";
  EXPECT_EQ(DisplayedTab(), displayed);
  EXPECT_TRUE(TangentInvariants::Check().ok());

  EXPECT_TRUE(service_->CloseTab(*tab));
  EXPECT_TRUE(base::test::RunUntil([&] { return !service_->Resolve(*tab); }));
  EXPECT_FALSE(service_->CloseTab(*tab)) << "a closed tab no longer resolves";
  EXPECT_EQ(ViewportSpace(), viewport_space);
}

IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, AdapterRefusesWhatIsNotASpaceTab) {
  UseRecordingDelegate();
  TangentAgentSessions* sessions = TangentAgentSessions::GetInstance();
  sessions->Attach(1, "no-such-target");
  EXPECT_FALSE(delegate_->attached[1]);

  // A space tab showing a WebUI page.
  const std::optional<TabTarget> settings =
      OpenTab(CreateSpace(), GURL("chrome://version"));
  ASSERT_TRUE(settings);
  content::WebContents* contents = service_->Resolve(*settings).contents;
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  sessions->Attach(2,
                   content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId());
  EXPECT_FALSE(delegate_->attached[2]);
  EXPECT_FALSE(sessions->IsHeldForTesting(contents));

  // A tab that is in no space: the browser window's own model.
  content::WebContents* shell_tab =
      browser()->tab_strip_model()->GetActiveWebContents();
  if (shell_tab) {
    sessions->Attach(
        3, content::DevToolsAgentHost::GetOrCreateFor(shell_tab)->GetId());
    EXPECT_FALSE(delegate_->attached[3]);
  }
}

IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, HoldIsSharedAndReleasedWithTheLast) {
  UseRecordingDelegate();
  TangentAgentSessions* sessions = TangentAgentSessions::GetInstance();
  const std::optional<TabTarget> tab =
      OpenTab(CreateSpace(), embedded_test_server()->GetURL("/title1.html"));
  ASSERT_TRUE(tab);
  content::WebContents* contents = service_->Resolve(*tab).contents;
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  const std::string target =
      content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId();

  sessions->Attach(1, target);
  sessions->Attach(2, target);
  ASSERT_TRUE(delegate_->attached[1] && delegate_->attached[2]);
  EXPECT_TRUE(sessions->IsHeldForTesting(contents));
  EXPECT_EQ(content::EvalJs(contents, "document.visibilityState"), "visible");

  sessions->Detach(1);
  EXPECT_TRUE(sessions->IsHeldForTesting(contents)) << "client 2 still holds";
  sessions->Detach(2);
  EXPECT_FALSE(sessions->IsHeldForTesting(contents));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::EvalJs(contents, "document.visibilityState") == "hidden";
  }));
}

IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, ClosingAHeldTabReportsTheDetach) {
  UseRecordingDelegate();
  TangentAgentSessions* sessions = TangentAgentSessions::GetInstance();
  const std::optional<TabTarget> tab =
      OpenTab(CreateSpace(), embedded_test_server()->GetURL("/title1.html"));
  ASSERT_TRUE(tab);
  content::WebContents* contents = service_->Resolve(*tab).contents;
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  sessions->Attach(
      7, content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId());
  ASSERT_TRUE(delegate_->attached[7]);

  sessions->CloseTab(41, *tab);
  EXPECT_TRUE(delegate_->closed[41]);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return std::ranges::find(delegate_->detached, 7u) !=
           delegate_->detached.end();
  }));
  EXPECT_EQ(sessions->client_count_for_testing(), 0u);
}

// The pairing prompt is a native sheet on the window, in GPUI's words. Don't
// Allow declines and closes the client, and the sheet goes.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, PairingSheetDeclines) {
  SocketClient client;
  ASSERT_TRUE(client.Connect());
  client.Send("Target.getTargets");
  ASSERT_TRUE(base::test::RunUntil(
      [] { return AgentPendingPromptGpuiMac() && sheet_test::SheetText(); }));
  EXPECT_NE(sheet_test::SheetText()->find("to control Tangent?"),
            std::string::npos)
      << *sheet_test::SheetText();
  ASSERT_TRUE(sheet_test::PressSheetButton("Don\u2019t Allow"));
  base::DictValue declined = client.Unsolicited();
  const std::string* message =
      declined.FindStringByDottedPath("error.message");
  ASSERT_TRUE(message) << declined;
  EXPECT_NE(message->find("declined"), std::string::npos) << *message;
  EXPECT_TRUE(base::test::RunUntil([] {
    return !sheet_test::SheetText() && !AgentPendingPromptGpuiMac();
  }));
}

// A pairing sheet goes with its window: closing the window answers nothing,
// and the prompt is asked again in a window still open.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, PairingSheetOutlivesItsWindow) {
  Browser* first = BrowserForInterface(browser());
  Browser* second = BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second, nullptr);
  // A test-made browser gets its GPUI chrome when its viewport is set up.
  auto* second_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(second));
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  ASSERT_TRUE(second_view->has_gpui_bridge());
  SocketClient client;
  ASSERT_TRUE(client.Connect());
  const int asked = client.Send("Target.getTargets");
  auto has_sheet = [](Browser* window) {
    return sheet_test::HasSheet(window->GetWindow()->GetNativeWindow());
  };
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return has_sheet(first) || has_sheet(second); }));
  // The sheet is on the active window, else the first; close that one and
  // touch only the other from here on.
  Browser* holder = has_sheet(second) ? second : first;
  Browser* other = holder == second ? first : second;
  const uint64_t prompt = AgentPendingPromptGpuiMac();
  ASSERT_NE(prompt, 0u);

  holder->GetWindow()->Close();
  ui_test_utils::WaitForBrowserToClose(holder);
  ASSERT_TRUE(base::test::RunUntil([&] { return has_sheet(other); }))
      << "the prompt was not asked again";
  EXPECT_EQ(AgentPendingPromptGpuiMac(), prompt)
      << "closing the window answered the prompt";

  ASSERT_TRUE(sheet_test::PressSheetButton("Allow"));
  std::optional<base::DictValue> reply;
  ASSERT_TRUE(base::test::RunUntil([&] {
    reply = client.Poll(asked);
    return reply.has_value();
  }));
  EXPECT_FALSE(reply->FindDict("error")) << *reply;
  EXPECT_TRUE(reply->FindDict("result")) << *reply;
}

// The background drive, end to end over the socket: pairing, a tab created
// in the client's own space, a held session on it, the user's view never
// moving, and a close through the user-close path.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, ClientDrivesABackgroundTab) {
  const std::string viewport_space = ViewportSpace();
  const std::string displayed = DisplayedTab();
  SocketClient client;
  ASSERT_TRUE(client.Connect());

  // An unpaired client's first command waits for the user; this presses
  // Allow on the window's native sheet, which grants the profile of the
  // space the window shows.
  base::DictValue create;
  create.Set("url", embedded_test_server()->GetURL("a.test", "/title1.html")
                        .spec());
  std::optional<base::DictValue> created;
  {
    // The reply arrives only after the answer, so answer from the run loop.
    bool answered = false;
    base::RepeatingTimer answer;
    answer.Start(FROM_HERE, base::Milliseconds(20),
                 base::BindLambdaForTesting([&] {
                   if (!answered && AgentPendingPromptGpuiMac() &&
                       sheet_test::SheetText()) {
                     answered = sheet_test::PressSheetButton("Allow");
                   }
                 }));
    created = client.Call("Target.createTarget", std::move(create));
    EXPECT_TRUE(answered);
  }
  const std::string* target_id =
      created->FindStringByDottedPath("result.targetId");
  ASSERT_TRUE(target_id) << *created;

  base::DictValue targets = client.Call("Target.getTargets");
  const base::ListValue* infos =
      targets.FindListByDottedPath("result.targetInfos");
  ASSERT_TRUE(infos);
  bool listed = false;
  for (const base::Value& info : *infos) {
    if (*info.GetDict().FindString("targetId") == *target_id) {
      listed = true;
      EXPECT_TRUE(info.GetDict().FindStringByDottedPath("tangent.space_id"));
      EXPECT_NE(*info.GetDict().FindStringByDottedPath("tangent.space_id"),
                viewport_space)
          << "agent tabs open in the client's own space";
    }
  }
  EXPECT_TRUE(listed);

  base::DictValue attach;
  attach.Set("targetId", *target_id);
  attach.Set("flatten", true);
  base::DictValue attached = client.Call("Target.attachToTarget",
                                         std::move(attach));
  const std::string* session = attached.FindStringByDottedPath(
      "result.sessionId");
  ASSERT_TRUE(session) << attached;

  base::DictValue evaluate;
  evaluate.Set("expression", "document.visibilityState");
  base::DictValue visible =
      client.Call("Runtime.evaluate", std::move(evaluate), *session);
  EXPECT_EQ(*visible.FindStringByDottedPath("result.result.value"), "visible");

  base::DictValue front = client.Call("Page.bringToFront", {}, *session);
  ASSERT_TRUE(front.FindDict("error")) << front;
  EXPECT_NE(front.FindStringByDottedPath("error.message")->find("never move"),
            std::string::npos);

  base::DictValue close;
  close.Set("targetId", *target_id);
  base::DictValue closed = client.Call("Target.closeTarget", std::move(close));
  EXPECT_EQ(closed.FindBoolByDottedPath("result.success"), true) << closed;
  EXPECT_TRUE(base::test::RunUntil([&] {
    scoped_refptr<content::DevToolsAgentHost> host =
        content::DevToolsAgentHost::GetForId(*target_id);
    return !host || !host->GetWebContents();
  })) << "the tab outlived its close";

  EXPECT_EQ(ViewportSpace(), viewport_space) << "the user's view moved";
  EXPECT_EQ(DisplayedTab(), displayed);
  const TangentInvariantResult invariants = TangentInvariants::Check();
  EXPECT_TRUE(invariants.ok()) << invariants.ToValue();
}

// What the overlay would draw for `target_id`, or none while no agent
// drives it.
std::optional<base::DictValue> Indicators(const std::string& target_id) {
  const std::string json = AgentIndicatorsGpuiMac(target_id);
  if (json.empty()) {
    return std::nullopt;
  }
  return base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
}

// The indicators of a tab the test expects driven. A tab that is not
// driven fails the test here and reads as having none. Each change is
// logged once, so a failure's log shows what led to it.
base::DictValue Shown(const std::string& target_id) {
  std::optional<base::DictValue> shown = Indicators(target_id);
  if (!shown) {
    ADD_FAILURE() << target_id << " is not driven";
    return base::DictValue();
  }
  static base::NoDestructor<std::string> last;
  if (std::string now = shown->DebugString(); now != *last) {
    LOG(WARNING) << "indicators " << now;
    *last = std::move(now);
  }
  return std::move(*shown);
}

std::optional<gfx::RectF> RectAt(const base::DictValue& indicators,
                                 std::string_view key) {
  const base::DictValue* r = indicators.FindDict(key);
  if (!r) {
    return std::nullopt;
  }
  return gfx::RectF(r->FindDouble("x").value_or(-1),
                    r->FindDouble("y").value_or(-1),
                    r->FindDouble("width").value_or(-1),
                    r->FindDouble("height").value_or(-1));
}

base::DictValue Evaluate(SocketClient& client,
                         const std::string& session,
                         const std::string& expression) {
  base::DictValue params;
  params.Set("expression", expression);
  params.Set("awaitPromise", true);
  base::DictValue reply =
      client.Call("Runtime.evaluate", std::move(params), session);
  EXPECT_FALSE(reply.FindDictByDottedPath("result.exceptionDetails")) << reply;
  return reply;
}

void Click(SocketClient& client, const std::string& session, int x, int y) {
  for (const char* type : {"mousePressed", "mouseReleased"}) {
    base::DictValue params;
    params.Set("type", type);
    params.Set("x", x);
    params.Set("y", y);
    params.Set("button", "left");
    params.Set("clickCount", 1);
    base::DictValue reply =
        client.Call("Input.dispatchMouseEvent", std::move(params), session);
    EXPECT_FALSE(reply.FindDict("error")) << reply;
  }
}

// The page the indicator tests drive: a green box at a known CSS rect, a
// cross-site frame beside it, and a text field below. Zoom is 1, so CSS
// pixels are view DIPs.
constexpr char kIndicatorPage[] = R"js(new Promise(done => {
  document.body.style.cssText = 'margin:0;background:#fff';
  document.body.innerHTML =
    '<div id=box style="position:absolute;left:100px;top:50px;' +
    'width:80px;height:40px;background:rgb(0,128,0)"></div>' +
    '<input id=field value="hello world" style="position:absolute;' +
    'left:10px;top:200px;width:200px;height:30px">' +
    '<iframe id=frame style="position:absolute;left:300px;top:50px;' +
    'width:200px;height:100px;border:0"></iframe>';
  frame.onload = () => done(true);
  frame.src = '$1';
}))js";

// An agent's click puts the cursor where it clicked and outlines the element it
// hit, a click inside a cross-site frame outlines the frame, the focused
// field's selection is reported, the agent's screenshot holds none of it, and
// the mark clears when the agent lets go.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, IndicatorsFollowTheAgent) {
  SocketClient client;
  ASSERT_TRUE(client.Connect());
  const auto [target_id, session] = PairCreateAndAttach(
      client, embedded_test_server()->GetURL("a.test", "/title1.html"));
  ASSERT_FALSE(session.empty());

  // The tab is marked as driven from the attach on, with nothing to show.
  ASSERT_TRUE(base::test::RunUntil([&] {
    return Indicators(target_id).has_value();
  })) << "a driven tab has no indicators";
  EXPECT_FALSE(Shown(target_id).FindDict("cursor"));
  EXPECT_FALSE(Shown(target_id).FindDict("element"));

  std::string page = kIndicatorPage;
  page.replace(page.find("$1"), 2,
               embedded_test_server()->GetURL("b.test", "/title1.html").spec());
  Evaluate(client, session, page);

  // Input that is not the client's moves nothing.
  scoped_refptr<content::DevToolsAgentHost> host =
      content::DevToolsAgentHost::GetForId(target_id);
  ASSERT_TRUE(host && host->GetWebContents());
  content::SimulateMouseClickAt(host->GetWebContents(), 0,
                                blink::WebMouseEvent::Button::kLeft,
                                gfx::Point(140, 70));
  EXPECT_FALSE(Shown(target_id).FindDict("cursor"))
      << "the user's own click drew the agent's cursor";

  Click(client, session, 120, 60);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return RectAt(Shown(target_id), "element") ==
           gfx::RectF(100, 50, 80, 40);
  })) << Shown(target_id);
  const base::DictValue clicked = Shown(target_id);
  const base::DictValue* cursor = clicked.FindDict("cursor");
  ASSERT_TRUE(cursor);
  EXPECT_EQ(cursor->FindDouble("x"), 120);
  EXPECT_EQ(cursor->FindDouble("y"), 60);

  // The agent's own screenshot is the page alone: the box is solid green
  // under the cursor and along the outline's edge.
  base::DictValue shot = client.Call("Page.captureScreenshot", {}, session);
  const std::string* png = shot.FindStringByDottedPath("result.data");
  ASSERT_TRUE(png) << shot;
  std::string bytes;
  ASSERT_TRUE(base::Base64Decode(*png, &bytes));
  const SkBitmap bitmap = gfx::PNGCodec::Decode(base::as_byte_span(bytes));
  ASSERT_FALSE(bitmap.isNull());
  const float scale = bitmap.width() / 1.0f /
                      host->GetWebContents()->GetContainerBounds().width();
  for (const gfx::Point& css : {gfx::Point(120, 60), gfx::Point(101, 51),
                                gfx::Point(178, 88)}) {
    EXPECT_EQ(bitmap.getColor(static_cast<int>(css.x() * scale),
                              static_cast<int>(css.y() * scale)),
              SkColorSetRGB(0, 128, 0))
        << "overlay pixels at " << css.ToString();
  }

  // A click inside the cross-site frame outlines the frame element: the
  // observer is the main frame's, and the frame is remote to it.
  Click(client, session, 350, 80);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return RectAt(Shown(target_id), "element") ==
           gfx::RectF(300, 50, 200, 100);
  })) << Shown(target_id);

  // The focused field's selection, in view DIPs, inside the field.
  Evaluate(client, session, "field.focus(); field.select(); true");
  EXPECT_TRUE(base::test::RunUntil([&] {
    const std::optional<gfx::RectF> selection =
        RectAt(Shown(target_id), "selection");
    return selection && gfx::RectF(10, 200, 200, 30).Contains(*selection) &&
           !selection->IsEmpty();
  })) << Shown(target_id);

  base::DictValue detach;
  detach.Set("sessionId", session);
  client.Call("Target.detachFromTarget", std::move(detach));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return !Indicators(target_id).has_value();
  })) << "the mark outlived the last session";
}

}  // namespace
}  // namespace tangent
