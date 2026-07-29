// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_EVENT_ROUTER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_EVENT_ROUTER_H_

#include <cstddef>
#include <string_view>

#include "base/values.h"

namespace tangent {

inline constexpr size_t kMaxGpuiEventBytes = 1024 * 1024;

enum class GpuiEventRouteResult {
  kDispatched,
  kTooLarge,
  kInvalidJson,
  kNotDictionary,
  kMissingType,
  kUnknownType,
};

// Testable trust-boundary seam for GPUI -> Chromium events. Parsing, root/type
// validation, and generated dispatch-name lookup happen here; production then
// invokes its real handlers through the sink, while fuzzers use a null or
// recording sink and never need a BrowserView.
class GpuiEventSink {
 public:
  virtual ~GpuiEventSink() = default;
  virtual void DispatchGpuiEvent(std::string_view type,
                                 const base::DictValue& event) = 0;
};

GpuiEventRouteResult ParseAndRouteGpuiEvent(std::string_view event_json,
                                            GpuiEventSink* sink);

// Uses the same declaration list that constructs TangentBrowserView's actual
// member-function map. This is intentionally distinct from generated-name
// recognition: a known HostEvent without a browser handler must fail tests.
bool HasGpuiEventHandler(std::string_view type);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_EVENT_ROUTER_H_
