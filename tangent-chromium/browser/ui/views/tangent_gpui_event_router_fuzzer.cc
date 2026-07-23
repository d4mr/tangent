// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <cstddef>
#include <cstdint>
#include <string_view>

#include "base/values.h"
#include "tangent/browser/ui/views/tangent_gpui_event_router.h"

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
  tangent::ParseAndRouteGpuiEvent(
      std::string_view(reinterpret_cast<const char*>(data), size), &sink);
  return 0;
}
