// Copyright 2026 The Tangent Authors

#include "base/functional/bind.h"
#include "base/test/launcher/unit_test_launcher.h"
#include "base/test/test_suite.h"
#include "build/build_config.h"
#include "mojo/core/embedder/embedder.h"

#if BUILDFLAG(IS_MAC)
#include <optional>
#include <string_view>

#include "tangent/browser/sync/sync_profile_test_process.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace {
// In unit_tests ChromeUnitTestSuite supplies the process for these fixtures.
class BridgeProfiles : public testing::EmptyTestEventListener {
  void OnTestStart(const testing::TestInfo& test) override {
    if (std::string_view(test.test_suite_name()).starts_with("TangentSavedTabBridge"))
      process_.emplace();
  }
  void OnTestEnd(const testing::TestInfo&) override { process_.reset(); }
  std::optional<tangent::sync_test::ProfileTestProcess> process_;
};
}  // namespace
#endif

int main(int argc, char** argv) {
  base::TestSuite suite(argc, argv);
  mojo::core::Init();
#if BUILDFLAG(IS_MAC)
  testing::UnitTest::GetInstance()->listeners().Append(new BridgeProfiles);
#endif
  return base::LaunchUnitTests(
      argc, argv, base::BindOnce(&base::TestSuite::Run, base::Unretained(&suite)));
}
