// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_AGENT_TANGENT_AGENT_SESSIONS_H_
#define TANGENT_BROWSER_AGENT_TANGENT_AGENT_SESSIONS_H_

#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>

#include "base/containers/span.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/scoped_observation.h"
#include "base/sequence_checker.h"
#include "chrome/browser/ui/browser_window/public/browser_collection_observer.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "url/gurl.h"

namespace content {
class WebContents;
}

namespace tangent {

// The Chromium half of the agent endpoint. Rust owns every decision: pairing,
// classification, scrubbing, which tabs a client may see. This adapter only
// executes what Rust asks for, on the UI thread, and reports what Chromium did:
//
//  * one DevToolsAgentHostClient per client session (Attach / Dispatch /
//    Detach), untrusted, refused on WebUI, file and extension pages;
//  * one hold per attached tab, shared by every session on it and released
//    with the last: a capturer handle that keeps the hidden tab painting at
//    foreground priority without changing GetVisibility() or taking a wake
//    lock, plus an internal session that keeps focus emulated;
//  * the window-free open and close gateways, and the tab fact Rust filters.
//
// No fact is owned here. Attach, dispatch and detach go through the one adapter
// call each; tab membership goes through the workspace service. Receipts:
// Attached carries whether AttachClient took, Opened the tab the service
// created, Closed whether the close resolved. Two-window behaviour: none;
// nothing here names a window or a viewport.
class TangentAgentSessions : public BrowserCollectionObserver,
                             public TabStripModelObserver {
 public:
  // Where Chromium's answers go. Production sends them to the endpoint; a
  // browsertest records them.
  class Delegate {
   public:
    virtual ~Delegate() = default;
    virtual void Tabs(std::string json) = 0;
    virtual void Attached(uint64_t attach, bool ok) = 0;
    virtual void Message(uint64_t attach, base::span<const uint8_t> json) = 0;
    virtual void Detached(uint64_t attach) = 0;
    virtual void Opened(uint64_t request,
                        std::optional<workspace::TabTarget> tab,
                        std::string target_id,
                        std::string space_id) = 0;
    virtual void Closed(uint64_t request, bool ok) = 0;
  };

  static TangentAgentSessions* GetInstance();

  TangentAgentSessions(const TangentAgentSessions&) = delete;
  TangentAgentSessions& operator=(const TangentAgentSessions&) = delete;

  // Starts the endpoint once, after the GPUI bridge loaded. True when it runs.
  bool Start();
  bool started() const { return started_; }

  // The effects Rust asks for, already on the UI thread.
  void Attach(uint64_t attach, const std::string& target_id);
  void Dispatch(uint64_t attach, std::string message);
  void Detach(uint64_t attach);
  void OpenTab(uint64_t request,
               const std::string& profile_key,
               std::optional<std::string> space_id,
               const std::string& space_name,
               const GURL& url);
  void CloseTab(uint64_t request, workspace::TabTarget target);

  // The JSON tab fact: every space host's tabs, with their DevTools ids.
  std::string TabsJson() const;

  void SetDelegateForTesting(std::unique_ptr<Delegate> delegate);
  bool IsHeldForTesting(content::WebContents* contents) const;
  size_t client_count_for_testing() const { return clients_.size(); }

  // The floor a held tab renders at when it was never displayed.
  static constexpr int kDefaultFloorWidth = 1280;
  static constexpr int kDefaultFloorHeight = 800;
  static constexpr char kAgentSpaceIcon[] = "phosphor:robot";

 private:
  friend class base::NoDestructor<TangentAgentSessions>;
  class Client;
  class Hold;

  TangentAgentSessions();
  ~TangentAgentSessions() override;

  // BrowserCollectionObserver:
  void OnBrowserCreated(BrowserWindowInterface* browser) override;
  void OnBrowserClosed(BrowserWindowInterface* browser) override;

  // TabStripModelObserver:
  void OnTabStripModelChanged(
      TabStripModel* tab_strip_model,
      const TabStripModelChange& change,
      const TabStripSelectionChange& selection) override;
  void OnTabChangedAt(tabs::TabInterface* tab,
                      TabChangeType change_type) override;

  void ObserveBrowser(BrowserWindowInterface* browser);
  void SchedulePushTabs();
  void PushTabs();
  void OpenInSpace(uint64_t request, const std::string& space_id,
                   const GURL& url);
  void OnClientClosed(uint64_t attach);
  void ReleaseHold(const std::string& target_id);

  bool started_ = false;
  bool push_scheduled_ = false;
  std::unique_ptr<Delegate> delegate_;
  std::map<uint64_t, std::unique_ptr<Client>> clients_;
  std::map<std::string, std::unique_ptr<Hold>> holds_;
  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      browser_observation_{this};

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<TangentAgentSessions> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_AGENT_TANGENT_AGENT_SESSIONS_H_
