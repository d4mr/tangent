// Copyright 2026 The Tangent Authors

#include "base/functional/bind.h"
#include "base/test/launcher/unit_test_launcher.h"
#include "base/test/test_suite.h"
#include "build/build_config.h"
#include "mojo/core/embedder/embedder.h"

#if BUILDFLAG(IS_MAC)
namespace tangent::sync_test {
void InstallBridgeProfiles();
}
#endif

int main(int argc, char** argv) {
  base::TestSuite suite(argc, argv);
  mojo::core::Init();
#if BUILDFLAG(IS_MAC)
  tangent::sync_test::InstallBridgeProfiles();
#endif
  return base::LaunchUnitTests(
      argc, argv, base::BindOnce(&base::TestSuite::Run, base::Unretained(&suite)));
}
