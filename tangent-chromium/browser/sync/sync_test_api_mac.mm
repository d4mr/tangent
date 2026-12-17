// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::sync_test {
namespace {

// Linking the browser for its real stores also links tangent_sync_api from
// the account coordinator. Give that entry point the fixture's Rust table
// without starting the UI or opening an account on this machine.
extern "C" const void* sync_test_api();
extern "C" const void* sync_test_observed_api();

class FixtureApi final : public testing::Environment {
 public:
  void SetUp() override {
    gpui_bridge_internal::g_api.sync_api = sync_test_api;
    gpui_bridge_internal::g_api.observed_api = sync_test_observed_api;
  }
  void TearDown() override {
    gpui_bridge_internal::g_api.observed_api = nullptr;
    gpui_bridge_internal::g_api.sync_api = nullptr;
  }
};

[[maybe_unused]] auto* const environment =
    testing::AddGlobalTestEnvironment(new FixtureApi);

}  // namespace
}  // namespace tangent::sync_test
