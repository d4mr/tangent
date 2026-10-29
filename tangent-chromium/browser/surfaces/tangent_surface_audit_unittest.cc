// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface_audit.h"

#include "base/command_line.h"
#include "base/test/gtest_util.h"
#include "base/test/scoped_command_line.h"
#include "tangent/browser/tangent_switches.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::surfaces {
namespace {

constexpr char kName[] = "StrictAuditTestSurface";

// The strict gate fails on purpose: an unowned surface under
// --tangent-strict-surfaces ends the process.
TEST(TangentSurfaceAuditTest, StrictSurfacesMakeAnUnownedSurfaceFatal) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->AppendSwitch(
      switches::kTangentStrictSurfaces);
  EXPECT_CHECK_DEATH(SurfaceAudit::ReportUnowned(kName));
}

TEST(TangentSurfaceAuditTest, AnUnownedSurfaceIsOnlyLoggedWhenNotStrict) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->RemoveSwitch(
      switches::kTangentStrictSurfaces);
  SurfaceAudit::ReportUnowned(kName);
}

// The allowance covers exactly the named surface, and only while it lives.
TEST(TangentSurfaceAuditTest, AnExpectedUnownedSurfaceIsNotFatalWhileExpected) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->AppendSwitch(
      switches::kTangentStrictSurfaces);
  {
    SurfaceAudit::ScopedExpectedUnownedForTesting expected(kName);
    SurfaceAudit::ReportUnowned(kName);
    EXPECT_CHECK_DEATH(SurfaceAudit::ReportUnowned("SomeOtherSurface"));
  }
  EXPECT_CHECK_DEATH(SurfaceAudit::ReportUnowned(kName));
}

}  // namespace
}  // namespace tangent::surfaces
