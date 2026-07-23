// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_gpui_event_router.h"

#include <string>
#include <string_view>
#include <vector>

#include "base/values.h"
#include "tangent/browser/ui/tangent_event_names.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

class RecordingSink : public GpuiEventSink {
 public:
  void DispatchGpuiEvent(std::string_view type,
                         const base::DictValue& event) override {
    types.emplace_back(type);
    last_event = event.Clone();
  }

  std::vector<std::string> types;
  base::DictValue last_event;
};

TEST(TangentGpuiEventRouterTest, MalformedInputsAreClassifiedWithoutDispatch) {
  RecordingSink sink;
  EXPECT_EQ(ParseAndRouteGpuiEvent("", &sink),
            GpuiEventRouteResult::kInvalidJson);
  EXPECT_EQ(ParseAndRouteGpuiEvent("not json at all", &sink),
            GpuiEventRouteResult::kInvalidJson);
  EXPECT_EQ(ParseAndRouteGpuiEvent("[1,2,3]", &sink),
            GpuiEventRouteResult::kNotDictionary);
  EXPECT_EQ(ParseAndRouteGpuiEvent("42", &sink),
            GpuiEventRouteResult::kNotDictionary);
  EXPECT_EQ(ParseAndRouteGpuiEvent("{\"no_type\":true}", &sink),
            GpuiEventRouteResult::kMissingType);
  EXPECT_EQ(ParseAndRouteGpuiEvent("{\"type\":7}", &sink),
            GpuiEventRouteResult::kMissingType);
  EXPECT_EQ(ParseAndRouteGpuiEvent("{\"type\":\"definitely_not_real\"}", &sink),
            GpuiEventRouteResult::kUnknownType);
  EXPECT_TRUE(sink.types.empty());
}

TEST(TangentGpuiEventRouterTest, OversizePayloadRejectedBeforeParsing) {
  RecordingSink sink;
  std::string huge(kMaxGpuiEventBytes + 1, 'x');
  EXPECT_EQ(ParseAndRouteGpuiEvent(huge, &sink),
            GpuiEventRouteResult::kTooLarge);
  EXPECT_TRUE(sink.types.empty());
}

TEST(TangentGpuiEventRouterTest, DeeplyNestedJsonDoesNotRecurseUnbounded) {
  // base::JSONReader enforces its own depth cap; the router must surface
  // that as invalid JSON, never a crash.
  RecordingSink sink;
  std::string deep;
  for (int i = 0; i < 5000; ++i) {
    deep += "[";
  }
  EXPECT_EQ(ParseAndRouteGpuiEvent(deep, &sink),
            GpuiEventRouteResult::kInvalidJson);
  EXPECT_TRUE(sink.types.empty());
}

TEST(TangentGpuiEventRouterTest, KnownTypeDispatchesOnceWithPayload) {
  RecordingSink sink;
  const std::string json = "{\"type\":\"" + std::string(events::kTabSelected) +
                           "\",\"tab_id\":\"abc\"}";
  EXPECT_EQ(ParseAndRouteGpuiEvent(json, &sink),
            GpuiEventRouteResult::kDispatched);
  ASSERT_EQ(sink.types.size(), 1u);
  EXPECT_EQ(sink.types[0], events::kTabSelected);
  const std::string* tab_id = sink.last_event.FindString("tab_id");
  ASSERT_NE(tab_id, nullptr);
  EXPECT_EQ(*tab_id, "abc");
}

TEST(TangentGpuiEventRouterTest, EveryGeneratedNameRoutes) {
  // The generated kAll array is the dispatch-name authority: every name the
  // Rust side can emit must classify as dispatched, so a renamed variant
  // fails here instead of silently dropping events at runtime.
  RecordingSink sink;
  for (std::string_view name : events::kAll) {
    const std::string json = "{\"type\":\"" + std::string(name) + "\"}";
    EXPECT_EQ(ParseAndRouteGpuiEvent(json, &sink),
              GpuiEventRouteResult::kDispatched)
        << name;
  }
  EXPECT_EQ(sink.types.size(), events::kAll.size());
}

}  // namespace
}  // namespace tangent
