// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Phase 1 of docs/agent-design.md §7, the Chromium half: the endpoint starts
// with the bridge (BI-1), the window-free gateways never touch a viewport,
// the sessions adapter holds and releases tabs, and a client on the real
// socket drives a background tab while the user's view stays put.

#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <memory>
#include <algorithm>
#include <optional>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/files/scoped_file.h"
#include "base/json/json_reader.h"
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
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/agent/tangent_agent_bridge.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/agent_test_util.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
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
    std::optional<base::DictValue> reply;
    EXPECT_TRUE(base::test::RunUntil([&] {
      Drain();
      reply = Take(id);
      return reply.has_value();
    })) << method << " got no reply";
    return reply ? std::move(*reply) : base::DictValue();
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
  EXPECT_EQ(link_directory.st_mode & 0777, 0700u);
  // It names a socket only this user can reach.
  const base::FilePath target = SocketTarget();
  EXPECT_LT(target.value().size(), sizeof(sockaddr_un::sun_path));
  struct stat info = {};
  ASSERT_EQ(lstat(target.value().c_str(), &info), 0) << target << " is missing";
  EXPECT_TRUE(S_ISSOCK(info.st_mode));
  EXPECT_EQ(info.st_mode & 0777, 0600u);
  EXPECT_EQ(info.st_uid, getuid());
  struct stat directory = {};
  ASSERT_EQ(lstat(target.DirName().value().c_str(), &directory), 0);
  EXPECT_TRUE(S_ISDIR(directory.st_mode));
  EXPECT_EQ(directory.st_mode & 0777, 0700u);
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

// The background drive, end to end over the socket: pairing, a tab created
// in the client's own space, a held session on it, the user's view never
// moving, and a close through the user-close path.
IN_PROC_BROWSER_TEST_F(TangentAgentEndpointTest, ClientDrivesABackgroundTab) {
  const std::string viewport_space = ViewportSpace();
  const std::string displayed = DisplayedTab();
  SocketClient client;
  ASSERT_TRUE(client.Connect());

  // An unpaired client's first command waits for the user; this answers the
  // prompt the way the pairing UI does.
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
                   if (const uint64_t prompt = AgentPendingPromptGpuiMac();
                       prompt && !answered) {
                     AgentAnswerPairingGpuiMac(prompt, profile_key_,
                                               /*sealed=*/false);
                     answered = true;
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

}  // namespace
}  // namespace tangent
