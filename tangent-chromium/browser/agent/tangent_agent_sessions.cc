// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/agent/tangent_agent_sessions.h"

#include <string>
#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/callback_list.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/scoped_refptr.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/single_thread_task_runner.h"
#include "base/uuid.h"
#include "base/values.h"
#include "base/version_info/version_info.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_change_type.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/common/chrome_paths.h"
#include "components/embedder_support/user_agent_utils.h"
#include "components/performance_manager/public/decorators/page_live_state_decorator.h"
#include "components/tabs/public/tab_interface.h"
#include "components/version_info/version_info_with_user_agent.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/content_browser_client.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/devtools_agent_host_client.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/content_client.h"
#include "tangent/browser/agent/tangent_agent_bridge.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size.h"
#include "url/url_constants.h"
#include "v8/include/v8-version-string.h"

namespace tangent {

namespace {

using workspace::ProfileKey;
using workspace::TabId;
using workspace::TabTarget;

// The UI thread, captured at Start. The endpoint calls the C callbacks below
// on its own threads; each copies its arguments and posts here.
scoped_refptr<base::SingleThreadTaskRunner>& UiRunner() {
  static base::NoDestructor<scoped_refptr<base::SingleThreadTaskRunner>> runner;
  return *runner;
}

std::string Copy(const char* value) {
  return value ? std::string(value) : std::string();
}

void PostToSessions(base::OnceCallback<void(TangentAgentSessions*)> work) {
  UiRunner()->PostTask(
      FROM_HERE, base::BindOnce(std::move(work),
                                base::Unretained(
                                    TangentAgentSessions::GetInstance())));
}

void OnAttach(uint64_t attach, const char* target_id) {
  PostToSessions(base::BindOnce(
      [](uint64_t attach, std::string target_id, TangentAgentSessions* s) {
        s->Attach(attach, target_id);
      },
      attach, Copy(target_id)));
}

void OnDispatch(uint64_t attach, const uint8_t* message, size_t len) {
  std::string copy = message ? std::string(reinterpret_cast<const char*>(
                                               message),
                                           len)
                             : std::string();
  PostToSessions(base::BindOnce(
      [](uint64_t attach, std::string message, TangentAgentSessions* s) {
        s->Dispatch(attach, std::move(message));
      },
      attach, std::move(copy)));
}

void OnDetach(uint64_t attach) {
  PostToSessions(base::BindOnce(
      [](uint64_t attach, TangentAgentSessions* s) { s->Detach(attach); },
      attach));
}

void OnOpenTab(uint64_t request,
               const char* profile_key,
               const char* space_id,
               const char* space_name,
               const char* url) {
  std::optional<std::string> space =
      space_id ? std::optional<std::string>(space_id) : std::nullopt;
  PostToSessions(base::BindOnce(
      [](uint64_t request, std::string profile_key,
         std::optional<std::string> space_id, std::string space_name,
         std::string url, TangentAgentSessions* s) {
        s->OpenTab(request, profile_key, std::move(space_id), space_name,
                   GURL(url));
      },
      request, Copy(profile_key), std::move(space), Copy(space_name),
      Copy(url)));
}

void OnCloseTab(uint64_t request, const char* profile_key, const char* tab_id) {
  PostToSessions(base::BindOnce(
      [](uint64_t request, std::string profile_key, std::string tab_id,
         TangentAgentSessions* s) {
        s->CloseTab(request, TabTarget{ProfileKey(std::move(profile_key)),
                                       TabId(std::move(tab_id))});
      },
      request, Copy(profile_key), Copy(tab_id)));
}

// Sends Chromium's answers to the endpoint.
class EndpointDelegate : public TangentAgentSessions::Delegate {
 public:
  void Tabs(std::string json) override { SetAgentTabsGpuiMac(json); }
  void Attached(uint64_t attach, bool ok) override {
    AgentAttachedGpuiMac(attach, ok);
  }
  void Message(uint64_t attach, base::span<const uint8_t> json) override {
    AgentMessageGpuiMac(attach, json);
  }
  void Detached(uint64_t attach) override { AgentDetachedGpuiMac(attach); }
  void Opened(uint64_t request,
              std::optional<TabTarget> tab,
              std::string target_id,
              std::string space_id) override {
    if (!tab) {
      AgentOpenedGpuiMac(request, {}, {}, {}, "the workspace refused it");
      return;
    }
    AgentOpenedGpuiMac(request, tab->tab_id.value(), target_id, space_id,
                       std::nullopt);
  }
  void Closed(uint64_t request, bool ok) override {
    AgentClosedGpuiMac(request, ok);
  }
};

// Agent clients reach only web content. WebUI, file and extension pages can
// read or change things no page can, so a client is detached from them.
bool AgentMayAttachTo(const GURL& url, bool is_webui) {
  if (is_webui) {
    return false;
  }
  return url.is_empty() || url.SchemeIsHTTPOrHTTPS() ||
         url.SchemeIs(url::kAboutScheme) || url.SchemeIs(url::kDataScheme) ||
         url.SchemeIsBlob();
}

// The tab behind `contents`, when it is an ordinary tab of a space host: not
// a favorite, Peek, popup, app window or another Tangent surface.
std::optional<TabTarget> SpaceTabOf(content::WebContents* contents) {
  const base::Uuid* id = contents ? TangentTabId::Get(contents) : nullptr;
  if (!id) {
    return std::nullopt;
  }
  TabTarget target{
      ProfileKey(ProfileRuntimeKey(
          Profile::FromBrowserContext(contents->GetBrowserContext()))),
      TabId(id->AsLowercaseString())};
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || resolved.is_favorite || !resolved.space_id ||
      resolved.contents != contents) {
    return std::nullopt;
  }
  return target;
}

}  // namespace

// One agent client's session on one tab.
class TangentAgentSessions::Client : public content::DevToolsAgentHostClient {
 public:
  Client(TangentAgentSessions* owner,
         uint64_t attach,
         scoped_refptr<content::DevToolsAgentHost> host,
         std::string target_id)
      : owner_(owner),
        attach_(attach),
        host_(std::move(host)),
        target_id_(std::move(target_id)) {}

  ~Client() override {
    if (attached_) {
      host_->DetachClient(this);
    }
  }

  bool AttachToHost() {
    attached_ = host_->AttachClient(this);
    return attached_;
  }

  void Dispatch(std::string_view message) {
    if (attached_) {
      host_->DispatchProtocolMessage(this, base::as_byte_span(message));
    }
  }

  const std::string& target_id() const { return target_id_; }

  // content::DevToolsAgentHostClient:
  void DispatchProtocolMessage(content::DevToolsAgentHost* host,
                               base::span<const uint8_t> message) override {
    owner_->delegate_->Message(attach_, message);
  }
  void AgentHostClosed(content::DevToolsAgentHost* host) override {
    attached_ = false;
    owner_->OnClientClosed(attach_);
  }
  bool MayAttachToURL(const GURL& url, bool is_webui) override {
    return AgentMayAttachTo(url, is_webui);
  }
  bool IsTrusted() override { return false; }
  // Uploads are checked by the endpoint against the client's directory;
  // nothing an agent sends may write the user's files.
  bool MayWriteLocalFiles() override { return false; }
  std::string GetTypeForMetrics() override { return "TangentAgent"; }

 private:
  const raw_ptr<TangentAgentSessions> owner_;
  const uint64_t attach_;
  const scoped_refptr<content::DevToolsAgentHost> host_;
  const std::string target_id_;
  bool attached_ = false;
};

// What every session on one tab shares, released with the last of them: the
// capturer handle that renders the hidden tab as foreground, the performance
// manager's actuation vote that keeps its renderer at foreground priority, and
// an internal session that keeps focus emulated.
// Focus emulation is one bool per widget, so no client may own it; the
// endpoint answers clients' focus calls itself and never forwards them.
class TangentAgentSessions::Hold : public content::DevToolsAgentHostClient {
 public:
  Hold(scoped_refptr<content::DevToolsAgentHost> host,
       content::WebContents* contents)
      : host_(std::move(host)), contents_(contents->GetWeakPtr()) {
    // The size floor: the tab's last displayed size, else the default.
    gfx::Size floor = contents->GetContainerBounds().size();
    if (floor.IsEmpty()) {
      floor = gfx::Size(kDefaultFloorWidth, kDefaultFloorHeight);
      // A contents that has never been displayed has never been in a window,
      // so its view is 0x0. Its own compositor then has an empty surface that
      // the display never draws, and every copy of it (Page.captureScreenshot)
      // waits forever. Give the view the floor. Nothing else sizes a detached
      // view; the viewport's presentation sizes it when it claims the tab.
      contents->Resize(gfx::Rect(floor));
    }
    // stay_hidden=false makes the page visible and painting while
    // GetVisibility() stays HIDDEN; stay_awake=false takes no display wake
    // lock; is_activity marks it as user-relevant work.
    capturer_ = contents->IncrementCapturerCount(floor, /*stay_hidden=*/false,
                                                 /*stay_awake=*/false,
                                                 /*is_activity=*/true);
    // The capturer makes the page visible, but process priority is the
    // performance manager's vote, and its visibility voter reads
    // GetVisibility(), which stays HIDDEN. Without this the renderer runs at
    // best-effort priority and its timers starve under load. Chromium's
    // vote for an AI agent driving a background tab is exactly this one.
    performance_manager::PageLiveStateDecorator::SetGlicActuationState(
        contents,
        performance_manager::GlicActuationState::kActuatingOnBackgroundTab);
    attached_ = host_->AttachClient(this);
    if (attached_) {
      static constexpr std::string_view kFocus =
          R"({"id":1,"method":"Emulation.setFocusEmulationEnabled",)"
          R"("params":{"enabled":true}})";
      host_->DispatchProtocolMessage(this, base::as_byte_span(kFocus));
    }
    // The selection indicator's fact: Chromium reports every change of the
    // focused widget's selection bounds. A contents without a text input
    // manager yet reports nothing, which the overlay shows as no selection.
    selection_ = contents->RegisterFocusSelectionBoundsChanged(
        base::BindRepeating(&Hold::SelectionChanged, base::Unretained(this)));
  }

  ~Hold() override {
    if (attached_) {
      host_->DetachClient(this);
    }
    // Safe while the contents is being destroyed: the setter ignores a page
    // whose node is already gone.
    if (contents_) {
      performance_manager::PageLiveStateDecorator::SetGlicActuationState(
          contents_.get(), performance_manager::GlicActuationState::kNone);
    }
  }

  int clients = 0;

  // content::DevToolsAgentHostClient:
  void DispatchProtocolMessage(content::DevToolsAgentHost* host,
                               base::span<const uint8_t> message) override {}
  void AgentHostClosed(content::DevToolsAgentHost* host) override {
    attached_ = false;
  }
  bool IsTrusted() override { return false; }
  bool MayWriteLocalFiles() override { return false; }
  std::string GetTypeForMetrics() override { return "TangentAgentHold"; }

 private:
  // The focused frame's text selection, else its caret, in the DIPs of the
  // tab's view. Both getters answer in screen DIPs offset by the outermost
  // view's origin.
  void SelectionChanged(content::RenderWidgetHostView*) {
    if (!contents_) {
      return;
    }
    content::RenderFrameHost* frame = contents_->GetFocusedFrame();
    if (!frame) {
      frame = contents_->GetPrimaryMainFrame();
    }
    content::RenderWidgetHostView* root =
        frame->GetOutermostMainFrame()->GetView();
    if (!frame->GetView() || !root) {
      AgentSelectionGpuiMac(host_->GetId(), std::nullopt);
      return;
    }
    std::optional<gfx::Rect> bounds = contents_->GetTextSelectionBounds(frame);
    if (!bounds) {
      bounds = contents_->GetFocusSelectionBounds(frame);
    }
    if (!bounds) {
      AgentSelectionGpuiMac(host_->GetId(), std::nullopt);
      return;
    }
    gfx::RectF view_relative(*bounds);
    view_relative.Offset(-root->GetViewBounds().OffsetFromOrigin());
    AgentSelectionGpuiMac(host_->GetId(), view_relative);
  }

  const scoped_refptr<content::DevToolsAgentHost> host_;
  const base::WeakPtr<content::WebContents> contents_;
  base::ScopedClosureRunner capturer_;
  bool attached_ = false;
  // Last, so the callback is gone before anything it reads.
  base::CallbackListSubscription selection_;
};

// static
TangentAgentSessions* TangentAgentSessions::GetInstance() {
  static base::NoDestructor<TangentAgentSessions> instance;
  return instance.get();
}

TangentAgentSessions::TangentAgentSessions()
    : delegate_(std::make_unique<EndpointDelegate>()) {}

TangentAgentSessions::~TangentAgentSessions() = default;

bool TangentAgentSessions::Start() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (started_) {
    return true;
  }
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    LOG(ERROR) << "Agent endpoint not started: no user data directory";
    return false;
  }
  UiRunner() = content::GetUIThreadTaskRunner({});
  // The values ChromeContentBrowserClient::GetProduct/GetUserAgent return;
  // content::GetContentClient() is reserved to content's implementation.
  AgentEndpointConfig config{
      .user_data_dir = user_data_dir,
      .product = version_info::GetProductNameAndVersionForUserAgent(),
      .revision = std::string(version_info::GetLastChange()),
      .user_agent = embedder_support::GetUserAgent(),
      .js_version = V8_VERSION_STRING,
  };
  AgentBridgeCallbacks callbacks{
      .attach = &OnAttach,
      .dispatch = &OnDispatch,
      .detach = &OnDetach,
      .open_tab = &OnOpenTab,
      .close_tab = &OnCloseTab,
  };
  const std::optional<int32_t> result =
      StartAgentEndpointGpuiMac(config, callbacks);
  if (!result || (*result != 0 && *result != 1)) {
    LOG(ERROR) << "Agent endpoint not started: "
               << (result ? *result : -1);
    return false;
  }
  started_ = true;
  browser_observation_.Observe(GlobalBrowserCollection::GetInstance());
  GlobalBrowserCollection::GetInstance()->ForEach(
      [this](BrowserWindowInterface* browser) {
        ObserveBrowser(browser);
        return true;
      });
  PushTabs();
  return true;
}

void TangentAgentSessions::Attach(uint64_t attach,
                                  const std::string& target_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  scoped_refptr<content::DevToolsAgentHost> host =
      content::DevToolsAgentHost::GetForId(target_id);
  content::WebContents* contents = host ? host->GetWebContents() : nullptr;
  // The endpoint chose the target from the tab fact; this is the receipt
  // that it still names an ordinary tab of a space, on an allowed page.
  if (clients_.contains(attach) || !contents ||
      host->GetType() != content::DevToolsAgentHost::kTypePage ||
      !SpaceTabOf(contents) ||
      !AgentMayAttachTo(contents->GetLastCommittedURL(), /*is_webui=*/false)) {
    delegate_->Attached(attach, false);
    return;
  }
  std::unique_ptr<Hold>& hold = holds_[target_id];
  if (!hold) {
    hold = std::make_unique<Hold>(host, contents);
  }
  auto client = std::make_unique<Client>(this, attach, host, target_id);
  if (!client->AttachToHost()) {
    if (hold->clients == 0) {
      holds_.erase(target_id);
    }
    delegate_->Attached(attach, false);
    return;
  }
  ++hold->clients;
  clients_.emplace(attach, std::move(client));
  delegate_->Attached(attach, true);
}

void TangentAgentSessions::Dispatch(uint64_t attach, std::string message) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = clients_.find(attach);
  if (it != clients_.end()) {
    it->second->Dispatch(message);
  }
}

void TangentAgentSessions::Detach(uint64_t attach) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = clients_.find(attach);
  if (it == clients_.end()) {
    return;
  }
  const std::string target_id = it->second->target_id();
  clients_.erase(it);
  ReleaseHold(target_id);
}

void TangentAgentSessions::OnClientClosed(uint64_t attach) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto node = clients_.extract(attach);
  if (node.empty()) {
    return;
  }
  ReleaseHold(node.mapped()->target_id());
  delegate_->Detached(attach);
  // Chromium is still inside this client's AgentHostClosed.
  base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(
      FROM_HERE, std::move(node.mapped()));
}

void TangentAgentSessions::ReleaseHold(const std::string& target_id) {
  auto it = holds_.find(target_id);
  if (it != holds_.end() && --it->second->clients <= 0) {
    holds_.erase(it);
  }
}

void TangentAgentSessions::OpenTab(uint64_t request,
                                   const std::string& profile_key,
                                   std::optional<std::string> space_id,
                                   const std::string& space_name,
                                   const GURL& url) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  // The client's space, if it still exists in the granted profile. A space the
  // user deleted, or rebound to another profile, is not followed: the grant
  // names a profile, never a space, so a new one is made.
  if (space_id) {
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(*space_id);
    if (space && space->profile_key.value() == profile_key) {
      OpenInSpace(request, *space_id, url);
      return;
    }
  }
  const std::string created = base::Uuid::GenerateRandomV4().AsLowercaseString();
  service->CreateDetachedSpace(
      created, profile_key, space_name, kAgentSpaceIcon,
      base::BindOnce(
          [](base::WeakPtr<TangentAgentSessions> self, uint64_t request,
             std::string space_id, GURL url, workspace::Status status) {
            if (!self) {
              return;
            }
            if (status != workspace::Status::kOk) {
              self->delegate_->Opened(request, std::nullopt, {}, {});
              return;
            }
            self->OpenInSpace(request, space_id, url);
          },
          weak_factory_.GetWeakPtr(), request, created, url));
}

void TangentAgentSessions::OpenInSpace(uint64_t request,
                                       const std::string& space_id,
                                       const GURL& url) {
  TangentWorkspaceService::GetInstance()->OpenTabInSpace(
      space_id, url,
      base::BindOnce(
          [](base::WeakPtr<TangentAgentSessions> self, uint64_t request,
             std::string space_id, std::optional<TabTarget> tab) {
            if (!self) {
              return;
            }
            const TangentWorkspaceService::ResolvedTabTarget resolved =
                tab ? TangentWorkspaceService::GetInstance()->Resolve(*tab)
                    : TangentWorkspaceService::ResolvedTabTarget();
            if (!resolved) {
              self->delegate_->Opened(request, std::nullopt, {}, {});
              return;
            }
            // The fact first, so the endpoint knows the tab before it hears
            // the receipt; both cross to its core thread in order.
            self->PushTabs();
            self->delegate_->Opened(
                request, tab,
                content::DevToolsAgentHost::GetOrCreateFor(resolved.contents)
                    ->GetId(),
                space_id);
          },
          weak_factory_.GetWeakPtr(), request, space_id));
}

void TangentAgentSessions::CloseTab(uint64_t request, TabTarget target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  // Only a space's ordinary tab: the endpoint chose it from the tab fact,
  // and this re-checks that a favorite or Peek cannot be closed through it.
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      TangentWorkspaceService::GetInstance()->Resolve(target);
  const bool ok = resolved && !resolved.is_favorite && resolved.space_id &&
                  TangentWorkspaceService::GetInstance()->CloseTab(target);
  delegate_->Closed(request, ok);
}

std::string TangentAgentSessions::TabsJson() const {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  base::ListValue tabs;
  for (const auto& [space_id, host] : service->LiveSpaceHosts()) {
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(space_id);
    if (!space) {
      continue;
    }
    TabStripModel* model = host->tab_strip_model();
    for (int i = 0; i < model->count(); ++i) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      const base::Uuid* id = TangentTabId::Get(contents);
      if (!id) {
        continue;
      }
      base::DictValue tab;
      tab.Set("tab_id", id->AsLowercaseString());
      tab.Set("space_id", space_id);
      tab.Set("profile", space->profile_key.value());
      tab.Set("target_id",
              content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId());
      tab.Set("url", contents->GetVisibleURL().spec());
      tab.Set("title", contents->GetTitle());
      tab.Set("kind", "ordinary");
      const gfx::Size size = contents->GetContainerBounds().size();
      if (!size.IsEmpty()) {
        base::ListValue displayed;
        displayed.Append(size.width());
        displayed.Append(size.height());
        tab.Set("displayed_size", std::move(displayed));
      }
      tabs.Append(std::move(tab));
    }
  }
  return base::WriteJson(tabs).value_or("[]");
}

void TangentAgentSessions::PushTabs() {
  push_scheduled_ = false;
  if (started_) {
    delegate_->Tabs(TabsJson());
  }
}

void TangentAgentSessions::SchedulePushTabs() {
  // Coalesce a burst of strip changes (a restore, a rebind's carry) into one
  // fact per task.
  if (!started_ || push_scheduled_) {
    return;
  }
  push_scheduled_ = true;
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentAgentSessions::PushTabs,
                                weak_factory_.GetWeakPtr()));
}

void TangentAgentSessions::ObserveBrowser(BrowserWindowInterface* browser) {
  if (TabStripModel* model = browser->GetTabStripModel()) {
    model->AddObserver(this);
  }
}

void TangentAgentSessions::OnBrowserCreated(BrowserWindowInterface* browser) {
  ObserveBrowser(browser);
  SchedulePushTabs();
}

void TangentAgentSessions::OnBrowserClosed(BrowserWindowInterface* browser) {
  SchedulePushTabs();
}

void TangentAgentSessions::OnTabStripModelChanged(
    TabStripModel* tab_strip_model,
    const TabStripModelChange& change,
    const TabStripSelectionChange& selection) {
  if (change.type() != TabStripModelChange::kSelectionOnly) {
    SchedulePushTabs();
  }
}

void TangentAgentSessions::OnTabChangedAt(tabs::TabInterface* tab,
                                          TabChangeType change_type) {
  SchedulePushTabs();
}

void TangentAgentSessions::SetDelegateForTesting(
    std::unique_ptr<Delegate> delegate) {
  delegate_ = std::move(delegate);
}

bool TangentAgentSessions::IsHeldForTesting(
    content::WebContents* contents) const {
  return contents && content::DevToolsAgentHost::HasFor(contents) &&
         holds_.contains(
             content::DevToolsAgentHost::GetOrCreateFor(contents)->GetId());
}

}  // namespace tangent
