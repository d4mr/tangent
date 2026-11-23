// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_AGENT_TEST_UTIL_H_
#define TANGENT_BROWSER_TEST_AGENT_TEST_UTIL_H_

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

#include "base/containers/span.h"
#include "base/memory/scoped_refptr.h"
#include "base/values.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/devtools_agent_host_client.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"

namespace tangent::agent_test {

// Records what the sessions adapter would have sent to the endpoint, so a
// browsertest can drive the C++ half without the Rust core.
class RecordingDelegate : public TangentAgentSessions::Delegate {
 public:
  struct OpenedTab {
    OpenedTab();
    OpenedTab(std::optional<workspace::TabTarget> tab,
              std::string target_id,
              std::string space_id);
    OpenedTab(const OpenedTab&);
    OpenedTab(OpenedTab&&);
    OpenedTab& operator=(const OpenedTab&);
    OpenedTab& operator=(OpenedTab&&);
    ~OpenedTab();

    std::optional<workspace::TabTarget> tab;
    std::string target_id;
    std::string space_id;
  };

  RecordingDelegate();
  ~RecordingDelegate() override;

  // TangentAgentSessions::Delegate:
  void Tabs(std::string json) override;
  void Attached(uint64_t attach, bool ok) override;
  void Message(uint64_t attach, base::span<const uint8_t> json) override;
  void Detached(uint64_t attach) override;
  void Opened(uint64_t request,
              std::optional<workspace::TabTarget> tab,
              std::string target_id,
              std::string space_id) override;
  void Closed(uint64_t request, bool ok) override;

  // The reply to command `id` on `attach`, once it arrives.
  std::optional<base::DictValue> Reply(uint64_t attach, int id) const;

  std::vector<std::string> tabs;
  std::map<uint64_t, bool> attached;
  std::map<uint64_t, std::vector<std::string>> messages;
  std::vector<uint64_t> detached;
  std::map<uint64_t, OpenedTab> opened;
  std::map<uint64_t, bool> closed;
};

// A stock DevTools session: what an inspector window, or any other client
// Tangent does not mediate, can do to the same tab.
class RawClient : public content::DevToolsAgentHostClient {
 public:
  explicit RawClient(scoped_refptr<content::DevToolsAgentHost> host);
  ~RawClient() override;

  bool Attach();
  void Detach();

  // Sends `method` and waits for its reply.
  base::DictValue Call(const std::string& method,
                       base::DictValue params = {},
                       const std::string& session_id = {});

  const std::vector<std::string>& messages() const { return messages_; }

  // content::DevToolsAgentHostClient:
  void DispatchProtocolMessage(content::DevToolsAgentHost* host,
                               base::span<const uint8_t> message) override;
  void AgentHostClosed(content::DevToolsAgentHost* host) override;

 private:
  std::optional<base::DictValue> Find(int id) const;

  scoped_refptr<content::DevToolsAgentHost> host_;
  std::vector<std::string> messages_;
  bool attached_ = false;
  int next_id_ = 1;
};

}  // namespace tangent::agent_test

#endif  // TANGENT_BROWSER_TEST_AGENT_TEST_UTIL_H_
