// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_

#if !defined(OFFICIAL_BUILD)

#include "base/memory/raw_ref.h"
#include "base/timer/timer.h"

namespace tangent {

class TangentBrowserView;

// Dev-only synthetic input (--tangent-test-input): polls a command file and
// replays mouse events through OnMouseEvent -- the exact path real input
// takes past AppKit -- so the chrome can be exercised autonomously. Absent
// from official builds because the command file is intentionally writable by
// local test tooling. Owned by the TangentBrowserView it drives; only the
// active (key) window consumes the file.
class TangentTestInput {
 public:
  explicit TangentTestInput(TangentBrowserView& view);
  TangentTestInput(const TangentTestInput&) = delete;
  TangentTestInput& operator=(const TangentTestInput&) = delete;
  ~TangentTestInput();

  // Starts polling the command file every 50 ms.
  void Start();

 private:
  void PollTestInput();

  const raw_ref<TangentBrowserView> view_;
  base::RepeatingTimer timer_;
};

}  // namespace tangent

#endif  // !defined(OFFICIAL_BUILD)

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_
