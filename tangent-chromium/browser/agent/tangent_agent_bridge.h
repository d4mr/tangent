// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_AGENT_TANGENT_AGENT_BRIDGE_H_
#define TANGENT_BROWSER_AGENT_TANGENT_AGENT_BRIDGE_H_

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>

#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "ui/gfx/geometry/rect_f.h"

namespace tangent {

// The agent block of the GPUI FFI (tangent_gpui_agent_*), resolved by the
// dylib loader in tangent_browser_view_mac.mm. Every call is a no-op while the
// bridge is not loaded; Start loads it first.

// The C callbacks the endpoint calls on its own thread.
struct AgentBridgeCallbacks {
  void (*attach)(uint64_t attach, const char* target_id) = nullptr;
  void (*dispatch)(uint64_t attach, const uint8_t* message, size_t len) =
      nullptr;
  void (*detach)(uint64_t attach) = nullptr;
  void (*open_tab)(uint64_t request,
                   const char* profile_key,
                   const char* space_id,
                   const char* space_name,
                   const char* url) = nullptr;
  void (*close_tab)(uint64_t request,
                    const char* profile_key,
                    const char* tab_id) = nullptr;
};

struct AgentEndpointConfig {
  base::FilePath user_data_dir;
  std::string product;
  std::string revision;
  std::string user_agent;
  std::string js_version;
};

// tangent_gpui_agent_start's result, or nullopt when the bridge is not
// loaded.
std::optional<int32_t> StartAgentEndpointGpuiMac(
    const AgentEndpointConfig& config,
    const AgentBridgeCallbacks& callbacks);
void SetAgentTabsGpuiMac(std::string_view json);
void AgentAttachedGpuiMac(uint64_t attach, bool ok);
void AgentMessageGpuiMac(uint64_t attach, base::span<const uint8_t> json);
void AgentDetachedGpuiMac(uint64_t attach);
// Pass `error` for a failure; otherwise the three ids of the new tab.
void AgentOpenedGpuiMac(uint64_t request,
                        std::string_view tab_id,
                        std::string_view target_id,
                        std::string_view space_id,
                        std::optional<std::string_view> error);
void AgentClosedGpuiMac(uint64_t request, bool ok);
// A null profile declines.
void AgentAnswerPairingGpuiMac(uint64_t prompt,
                               std::optional<std::string_view> profile_key,
                               bool sealed);
uint64_t AgentPendingPromptGpuiMac();
// The selection bounds of target_id's widget in view DIPs, or none.
void AgentSelectionGpuiMac(std::string_view target_id,
                           std::optional<gfx::RectF> bounds);
// What the agent overlay draws for the tab of target_id, as JSON; empty
// while no agent drives it.
std::string AgentIndicatorsGpuiMac(std::string_view target_id);

}  // namespace tangent

#endif  // TANGENT_BROWSER_AGENT_TANGENT_AGENT_BRIDGE_H_
