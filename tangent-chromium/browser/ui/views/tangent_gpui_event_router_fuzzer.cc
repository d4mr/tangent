// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_gpui_event_router.h"

#include <cstddef>
#include <cstdint>
#include <string_view>

#include "base/check.h"
#include "base/check_op.h"
#include "base/values.h"

namespace {

// The router must classify arbitrary bytes without dispatching; a null-ish
// sink that only counts proves kDispatched is reachable while any crash or
// CHECK inside parse/route is the finding.
class CountingSink : public tangent::GpuiEventSink {
 public:
  void DispatchGpuiEvent(std::string_view type,
                         const base::DictValue& event) override {
    ++dispatched_;
  }

  size_t dispatched() const { return dispatched_; }

 private:
  size_t dispatched_ = 0;
};

}  // namespace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t* data, size_t size) {
  CountingSink sink;
  const tangent::GpuiEventRouteResult result = tangent::ParseAndRouteGpuiEvent(
      std::string_view(reinterpret_cast<const char*>(data), size), &sink);
  CHECK_EQ(sink.dispatched(),
           result == tangent::GpuiEventRouteResult::kDispatched ? 1u : 0u);
  // The ordinary standalone driver always supplies this generated, handled
  // event. Unlike arbitrary fuzz bytes, it is a mandatory reachability seed:
  // removing known-event recognition or sink dispatch must fail the smoke
  // executable rather than silently shrinking coverage.
  constexpr std::string_view kDispatchReachabilitySeed =
      R"({"type":"tab_selected"})";
  if (std::string_view(reinterpret_cast<const char*>(data), size) ==
      kDispatchReachabilitySeed) {
    CHECK_EQ(result, tangent::GpuiEventRouteResult::kDispatched);
    CHECK_EQ(sink.dispatched(), 1u);
  }
  return 0;
}
