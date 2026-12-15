// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_

#if !defined(OFFICIAL_BUILD)

#include <string_view>

#include "base/files/file_path.h"
#include "base/memory/raw_ref.h"
#include "base/timer/timer.h"

namespace tangent {

class TangentBrowserView;

// Dev-only synthetic input (--tangent-test-input[=<dir>]): polls
// <dir>/tangent-test-input.txt and replays mouse events through OnMouseEvent
// -- the exact path real input takes past AppKit -- so the chrome can be
// exercised autonomously; "dump" writes <dir>/tangent-test-state.json. <dir>
// defaults to /tmp, where scripts/fuzz-tangent.py looks. Absent from official
// builds because the command file is intentionally writable by local test
// tooling. Owned by the TangentBrowserView it drives; only the active (key)
// window consumes the file.
class TangentTestInput {
 public:
  TangentTestInput(TangentBrowserView& view, const base::FilePath& dir);
  TangentTestInput(const TangentTestInput&) = delete;
  TangentTestInput& operator=(const TangentTestInput&) = delete;
  ~TangentTestInput();

  // Starts polling the command file every 50 ms.
  void Start();

 private:
  bool WelcomePanelIsKey() const;
  void PollTestInput();
  void RunCommands(std::string_view commands);
  void WriteStateDump();

  const raw_ref<TangentBrowserView> view_;
  const base::FilePath input_path_;
  const base::FilePath state_path_;
  base::RepeatingTimer timer_;
  base::RepeatingTimer scroll_timer_;
};

}  // namespace tangent

#endif  // !defined(OFFICIAL_BUILD)

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_TEST_INPUT_H_
