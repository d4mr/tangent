// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/agent_test_util.h"

#include <utility>

#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/test/run_until.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::agent_test {

namespace {

// The message in `raw` whose "id" is `id`, if any.
std::optional<base::DictValue> FindReply(const std::vector<std::string>& raw,
                                         int id) {
  for (const std::string& json : raw) {
    std::optional<base::DictValue> message =
        base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
    if (message && message->FindInt("id") == id) {
      return message;
    }
  }
  return std::nullopt;
}

}  // namespace

RecordingDelegate::OpenedTab::OpenedTab() = default;
RecordingDelegate::OpenedTab::OpenedTab(
    std::optional<workspace::TabTarget> tab,
    std::string target_id,
    std::string space_id)
    : tab(std::move(tab)),
      target_id(std::move(target_id)),
      space_id(std::move(space_id)) {}
RecordingDelegate::OpenedTab::OpenedTab(const OpenedTab&) = default;
RecordingDelegate::OpenedTab::OpenedTab(OpenedTab&&) = default;
RecordingDelegate::OpenedTab& RecordingDelegate::OpenedTab::operator=(
    const OpenedTab&) = default;
RecordingDelegate::OpenedTab& RecordingDelegate::OpenedTab::operator=(
    OpenedTab&&) = default;
RecordingDelegate::OpenedTab::~OpenedTab() = default;

RecordingDelegate::RecordingDelegate() = default;
RecordingDelegate::~RecordingDelegate() = default;

void RecordingDelegate::Tabs(std::string json) {
  tabs.push_back(std::move(json));
}

void RecordingDelegate::Attached(uint64_t attach, bool ok) {
  attached[attach] = ok;
}

void RecordingDelegate::Message(uint64_t attach,
                                base::span<const uint8_t> json) {
  messages[attach].emplace_back(json.begin(), json.end());
}

void RecordingDelegate::Detached(uint64_t attach) {
  detached.push_back(attach);
}

void RecordingDelegate::Opened(uint64_t request,
                               std::optional<workspace::TabTarget> tab,
                               std::string target_id,
                               std::string space_id) {
  opened[request] = OpenedTab(std::move(tab), std::move(target_id),
                              std::move(space_id));
}

void RecordingDelegate::Closed(uint64_t request, bool ok) {
  closed[request] = ok;
}

std::optional<base::DictValue> RecordingDelegate::Reply(uint64_t attach,
                                                        int id) const {
  auto it = messages.find(attach);
  if (it == messages.end()) {
    return std::nullopt;
  }
  return FindReply(it->second, id);
}

RawClient::RawClient(scoped_refptr<content::DevToolsAgentHost> host)
    : host_(std::move(host)) {}

RawClient::~RawClient() {
  Detach();
}

bool RawClient::Attach() {
  attached_ = host_->AttachClient(this);
  return attached_;
}

void RawClient::Detach() {
  if (attached_) {
    host_->DetachClient(this);
    attached_ = false;
  }
}

base::DictValue RawClient::Call(const std::string& method,
                                base::DictValue params,
                                const std::string& session_id) {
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

void RawClient::DispatchProtocolMessage(content::DevToolsAgentHost* host,
                                        base::span<const uint8_t> message) {
  messages_.emplace_back(message.begin(), message.end());
}

void RawClient::AgentHostClosed(content::DevToolsAgentHost* host) {
  attached_ = false;
}

std::optional<base::DictValue> RawClient::Find(int id) const {
  return FindReply(messages_, id);
}

}  // namespace tangent::agent_test
