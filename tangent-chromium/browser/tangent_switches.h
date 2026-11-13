// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TANGENT_SWITCHES_H_
#define TANGENT_BROWSER_TANGENT_SWITCHES_H_

namespace tangent {
namespace switches {

// Dev-only synthetic-input harness: the ACTIVE window replays commands from
// <dir>/tangent-test-input.txt through the real input path (TangentTestInput).
// The optional value is <dir>; bare, it is /tmp, as scripts/run-tangent.sh
// passes it. The browser test gives each run its own directory.
extern const char kTangentTestInput[];

// Development override for fast iteration: value is the path to a freshly
// built libtangent_ui.dylib (scripts/run-tangent.sh passes this). A normal
// install falls through to the bundle-adjacent copies.
extern const char kTangentDylib[];

// Surface audit strictness: a stock Chromium surface Tangent does not own
// CHECKs instead of logging. Browser tests pass it so a test that wanders into
// an unreplaced surface fails.
extern const char kTangentStrictSurfaces[];

}  // namespace switches
}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_SWITCHES_H_
