// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface_audit.h"

#include <string>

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

// Tests keep an explicit list of the unowned surfaces Tangent knowingly shows
// as stock: one on it is reported and counted but not fatal; everything off it
// still fails.
TEST(TangentSurfaceAuditTest, AKnownUnownedSurfaceIsReportedButNotFatal) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->AppendSwitch(
      switches::kTangentStrictSurfaces);
  SurfaceAudit::EnsureStarted();
  const std::string known = "infobar:93";
  ASSERT_TRUE(SurfaceAudit::IsKnownUnownedForTesting(known));
  const auto& counts = SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(known) ? counts.at(known) : 0;
  SurfaceAudit::ReportUnowned(known);
  EXPECT_EQ(SurfaceAudit::UnownedCountsForTesting().at(known), before + 1);
  EXPECT_CHECK_DEATH(SurfaceAudit::ReportUnowned("infobar:94"));
}

// A known surface left on a hidden host's window, which nobody sees, is
// never known-good: the hidden-host name is fatal even though the base
// name is listed.
TEST(TangentSurfaceAuditTest, AKnownSurfaceOnAHiddenHostIsStillFatal) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->AppendSwitch(
      switches::kTangentStrictSurfaces);
  ASSERT_TRUE(SurfaceAudit::IsKnownUnownedForTesting("QRCodeGeneratorBubble"));
  EXPECT_FALSE(SurfaceAudit::IsKnownUnownedForTesting(
      "hidden-host:QRCodeGeneratorBubble"));
  EXPECT_CHECK_DEATH(
      SurfaceAudit::ReportUnowned("hidden-host:QRCodeGeneratorBubble"));
}

}  // namespace
}  // namespace tangent::surfaces
