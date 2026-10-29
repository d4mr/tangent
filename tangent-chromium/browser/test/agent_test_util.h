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
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/memory/scoped_refptr.h"
#include "base/test/run_until.h"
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
    std::optional<workspace::TabTarget> tab;
    std::string target_id;
    std::string space_id;
  };

  void Tabs(std::string json) override { tabs.push_back(std::move(json)); }
  void Attached(uint64_t attach, bool ok) override { attached[attach] = ok; }
  void Message(uint64_t attach, base::span<const uint8_t> json) override {
    messages[attach].emplace_back(json.begin(), json.end());
  }
  void Detached(uint64_t attach) override { detached.push_back(attach); }
  void Opened(uint64_t request,
              std::optional<workspace::TabTarget> tab,
              std::string target_id,
              std::string space_id) override {
    opened[request] = {std::move(tab), std::move(target_id),
                       std::move(space_id)};
  }
  void Closed(uint64_t request, bool ok) override { closed[request] = ok; }

  // The reply to command `id` on `attach`, once it arrives.
  std::optional<base::DictValue> Reply(uint64_t attach, int id) const {
    auto it = messages.find(attach);
    if (it == messages.end()) {
      return std::nullopt;
    }
    for (const std::string& raw : it->second) {
      std::optional<base::DictValue> message =
          base::JSONReader::ReadDict(raw, base::JSON_PARSE_RFC);
      if (message && message->FindInt("id") == id) {
        return message;
      }
    }
    return std::nullopt;
  }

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
  explicit RawClient(scoped_refptr<content::DevToolsAgentHost> host)
      : host_(std::move(host)) {}
  ~RawClient() override { Detach(); }

  bool Attach() {
    attached_ = host_->AttachClient(this);
    return attached_;
  }
  void Detach() {
    if (attached_) {
      host_->DetachClient(this);
      attached_ = false;
    }
  }

  // Sends `method` and waits for its reply.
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
    const std::string json = base::WriteJson(command).value_or("{}");
    host_->DispatchProtocolMessage(this, base::as_byte_span(json));
    std::optional<base::DictValue> reply;
    EXPECT_TRUE(base::test::RunUntil([&] {
      reply = Find(id);
      return reply.has_value();
    })) << method << " got no reply";
    return reply ? std::move(*reply) : base::DictValue();
  }

  const std::vector<std::string>& messages() const { return messages_; }

  // content::DevToolsAgentHostClient:
  void DispatchProtocolMessage(content::DevToolsAgentHost* host,
                               base::span<const uint8_t> message) override {
    messages_.emplace_back(message.begin(), message.end());
  }
  void AgentHostClosed(content::DevToolsAgentHost* host) override {
    attached_ = false;
  }

 private:
  std::optional<base::DictValue> Find(int id) const {
    for (const std::string& raw : messages_) {
      std::optional<base::DictValue> message =
          base::JSONReader::ReadDict(raw, base::JSON_PARSE_RFC);
      if (message && message->FindInt("id") == id) {
        return message;
      }
    }
    return std::nullopt;
  }

  scoped_refptr<content::DevToolsAgentHost> host_;
  std::vector<std::string> messages_;
  bool attached_ = false;
  int next_id_ = 1;
};

}  // namespace tangent::agent_test

#endif  // TANGENT_BROWSER_TEST_AGENT_TEST_UTIL_H_
