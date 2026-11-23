// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Runtime check for the --tangent-test-input harness (TangentTestInput). The
// fuzzer drives a real Tangent through this harness, so a harness that
// silently stopped polling, stopped consuming its file, or stopped writing
// its state dump would turn every fuzz run green while exercising nothing.
// This test runs it in the browser-test window (placed off screen by the
// test lanes) instead of a real-screen launch.

#if !defined(OFFICIAL_BUILD)

#include <optional>
#include <set>
#include <string>

#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/test/run_until.h"
#include "base/threading/thread_restrictions.h"
#include "base/values.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"

namespace tangent {
namespace {

class TangentTestInputBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUpCommandLine(base::CommandLine* command_line) override {
    TangentBrowserTestBase::SetUpCommandLine(command_line);
    base::ScopedAllowBlockingForTesting allow_blocking;
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    // Its own directory, so parallel shards and a developer's running
    // Tangent never share the /tmp command file.
    command_line->AppendSwitchPath(switches::kTangentTestInput, dir_.GetPath());
  }

  base::FilePath InputPath() const {
    return dir_.GetPath().Append("tangent-test-input.txt");
  }
  base::FilePath StatePath() const {
    return dir_.GetPath().Append("tangent-test-state.json");
  }

  base::ScopedTempDir dir_;
};

// Commands written to the file are consumed by the active window's poll, run
// through the same dispatch as the fuzzer's, and "dump" writes a state file
// that describes this window's committed space.
IN_PROC_BROWSER_TEST_F(TangentTestInputBrowserTest,
                       ActiveWindowConsumesCommandsAndDumpsState) {
  TangentBrowserView* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_NE(view, nullptr);
  view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(view->has_gpui_bridge());
  BrowserForInterface(browser())->GetWindow()->Activate();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view->GetWidget()->IsActive();
  })) << "the harness only polls in the active window";

  {
    base::ScopedAllowBlockingForTesting allow_blocking;
    ASSERT_TRUE(base::WriteFile(InputPath(),
                                "move 12 12\n"
                                "key escape\n"
                                "invariants\n"
                                "dump\n"));
  }

  std::string input_after;
  std::string state_json;
  ASSERT_TRUE(base::test::RunUntil([&] {
    base::ScopedAllowBlockingForTesting allow_blocking;
    return base::ReadFileToString(InputPath(), &input_after) &&
           input_after.empty() &&
           base::ReadFileToString(StatePath(), &state_json) &&
           !state_json.empty();
  })) << "input file: \""
      << input_after << "\", state file: \"" << state_json << "\"";

  std::optional<base::Value> parsed =
      base::JSONReader::Read(state_json, base::JSON_PARSE_CHROMIUM_EXTENSIONS);
  ASSERT_TRUE(parsed && parsed->is_dict()) << state_json;
  const base::DictValue& state = parsed->GetDict();

  const std::string* active_space = state.FindString("active_space");
  ASSERT_NE(active_space, nullptr);
  EXPECT_FALSE(active_space->empty());

  const base::ListValue* spaces = state.FindList("spaces");
  ASSERT_NE(spaces, nullptr);
  std::set<std::string> space_ids;
  for (const base::Value& space : *spaces) {
    ASSERT_TRUE(space.is_dict());
    const std::string* id = space.GetDict().FindString("id");
    ASSERT_NE(id, nullptr);
    space_ids.insert(*id);
  }
  EXPECT_TRUE(space_ids.contains(*active_space))
      << "the dump names a committed space it does not list";

  const base::ListValue* viewports = state.FindList("viewports");
  ASSERT_NE(viewports, nullptr);
  bool viewport_presents_active_space = false;
  for (const base::Value& viewport : *viewports) {
    const std::string* committed =
        viewport.GetDict().FindString("committed_space");
    viewport_presents_active_space |= committed && *committed == *active_space;
  }
  EXPECT_TRUE(viewport_presents_active_space);

  EXPECT_GE(state.FindInt("browser_count").value_or(0), 1);
  const base::DictValue* invariants = state.FindDict("invariants");
  ASSERT_NE(invariants, nullptr);
  EXPECT_EQ(invariants->FindBool("ok"), std::optional<bool>(true))
      << invariants->DebugString();
}

}  // namespace
}  // namespace tangent

#endif  // !defined(OFFICIAL_BUILD)
