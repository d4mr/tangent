"""Compiler probes for both accepted constructs and deliberate regressions."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import analyze
import contracts


class CompilerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        analyze.build_tool()

    def compile(self, path, source):
        with tempfile.TemporaryDirectory() as tmp:
            unit = Path(tmp) / path
            unit.parent.mkdir(parents=True, exist_ok=True)
            unit.write_text(source)
            output = subprocess.check_output(
                [analyze.TOOL, analyze.LLVM / "bin/clang++", "-fsyntax-only",
                 "-std=c++20", "-Wno-objc-root-class", path], cwd=tmp, text=True)
            return [json.loads(line) for line in output.splitlines()]

    def test_resolved_owner_through_alias_and_macro(self):
        rows = self.compile("tangent/browser/example.cc", r"""
            struct TabStripModel { void ActivateTabAt(int); };
            struct Other { void ActivateTabAt(int); };
            using Model = TabStripModel;
            #define ACTIVATE(m) (m).ActivateTabAt(1)
            void Allowed(Other& object) { ACTIVATE(object); }
            // model.ActivateTabAt(1)
            void Violation(Model& model) { ACTIVATE(model); }
        """)
        edges = contracts.collect(rows, {})[0]
        self.assertEqual(set(edges["writers"]), {"Violation -> TabStripModel::ActivateTabAt"})

    def test_viz_test_recording_is_unavailable_to_production(self):
        rows = self.compile("components/viz/host/host_frame_sink_manager.cc", """
            namespace viz::mojom {
            struct FrameSinkManager {
              void CreateMetricsRecorderForTest();
              void GetPresentedFrameCount();
            };
            }
            void Sample(viz::mojom::FrameSinkManager& manager) {
              manager.CreateMetricsRecorderForTest();
              manager.GetPresentedFrameCount();
            }
        """)
        # Chromium's existing test helper is fine. A new production call is not.
        self.assertFalse(contracts.collect(rows, {})[-1])
        changed = {"components/viz/host/host_frame_sink_manager.cc": {9, 10}}
        failures = contracts.collect(rows, changed)[-1]
        self.assertEqual(len(failures), 1)
        self.assertIn(":9: Viz test recording", failures[0])

    def test_download_history_accessor_does_not_load_history(self):
        source = """
            struct DownloadCoreService { void GetDownloadHistory(); void InitializeHistory(); };
            namespace tangent {
            struct TangentDownloadsController {
              void RebindProfile(DownloadCoreService& service) { service.CALL(); }
            };
            }
        """
        for call, invalid in (("GetDownloadHistory", True), ("InitializeHistory", False)):
            rows = self.compile("tangent/browser/example.cc", source.replace("CALL", call))
            self.assertEqual(bool(contracts.collect(rows, {})[-1]), invalid)

    def test_split_writers_include_restore_and_membership(self):
        rows = self.compile("tangent/browser/split.cc", """
            struct TabStripModel {
              void RestoreSplit();
              void MoveTabForSplit();
              void UpdateTabInSplit();
            };
            void Bypass(TabStripModel& model) {
              model.RestoreSplit();
              model.MoveTabForSplit();
              model.UpdateTabInSplit();
            }
        """)
        writers = contracts.collect(rows, {})[0]["writers"]
        self.assertEqual(set(writers), {
            f"Bypass -> TabStripModel::{name}"
            for name in ("RestoreSplit", "MoveTabForSplit", "UpdateTabInSplit")
        })

    def test_implicit_split_partner(self):
        source = """
            struct TabStripModel { void AddToNewSplit(int const (&)[2]);
                                  void AddToNewSplit(int const (&)[1]); };
            namespace tangent::production::SplitParticipants {
            void Commit(TabStripModel& model) { model.AddToNewSplit({1, 2}); }
            }
        """
        for arg, invalid in (("1, 2", False), ("1", True)):
            rows = self.compile("tangent/browser/split.cc", source.replace("1, 2", arg))
            self.assertEqual(bool(contracts.collect(rows, {})[-1]), invalid)

    def test_cursor_requires_this_windows_positive_guard(self):
        source = """
            enum { NSWindowStyleMaskFullScreen = 1 };
            @interface Window
            @property(readonly) unsigned styleMask;
            @end
            @interface NSCursor
            + (id)currentSystemCursor;
            @end
            @interface View
            @property(readonly) Window* window;
            @end
            @implementation View
            - (void)mouseEvent:(View*)other {
              if (GUARD [NSCursor currentSystemCursor]) {}
            }
            @end
        """
        mask = "(self.window.styleMask & NSWindowStyleMaskFullScreen)"
        for guard, valid in ((mask + " &&", True), ("!" + mask + " &&", False),
                             (mask + " ||", False), ("", False),
                             (mask.replace("self", "other") + " &&", False)):
            rows = self.compile("render_widget_host_view_cocoa.mm", source.replace("GUARD", guard))
            self.assertTrue(any(row[3] == "cursor" for row in rows))
            self.assertEqual(not contracts.collect(rows, {})[-1], valid)

    def test_new_default_virtual_requires_policy_and_override(self):
        rows = self.compile("tangent/browser/interface.cc", """
            struct TabListInterface { virtual void Surprise() {} };
        """)
        problems = contracts.check(rows, {})
        self.assertTrue(any("TabListInterface::Surprise" in p for p in problems))

    def test_same_name_overload_needs_distinct_policy(self):
        rows = self.compile("tangent/browser/interface.cc", """
            struct TabListInterface {
              virtual void ActivateTab() {}
              virtual void ActivateTab(int) {}
            };
        """)
        self.assertTrue(any("ambiguous overloads" in p for p in contracts.check(rows, {})))

    def test_required_fullscreen_hook_at_updated_stock_location(self):
        path = "chrome/browser/ui/browser_web_contents_delegate.cc"
        rows = self.compile(path, """namespace tangent { bool IsFullscreenForPage(); }
            struct BrowserWebContentsDelegate {
              bool GetDisplayMode() { return tangent::IsFullscreenForPage(); }
            };""")
        # A zero-context diff can include a deletion and a shifted addition.
        changed = contracts.added_lines(f"+++ b/{path}\n@@ -1 +1,0 @@\n@@ -3,0 +3 @@\n")
        self.assertEqual(changed[path], {3})
        missing = ("missing hooks edge BrowserWebContentsDelegate::GetDisplayMode"
                   " -> tangent::IsFullscreenForPage")
        self.assertNotIn(missing, contracts.check(rows, changed))
        self.assertIn(missing, contracts.check([], changed))

    def test_wrong_handler_is_detected(self):
        rows = self.compile("tangent/browser/extensions/tangent_extension_functions.cc", """
            void Wrong();
            struct pair { pair(const char*, void (*)()); };
            void MakeFixedFlatMap(pair (&&)[1]);
            void Install() { MakeFixedFlatMap({{"tabs.move", &Wrong}}); }
        """)
        problems = contracts.check(rows, {})
        self.assertTrue(any("unreviewed functions edge tabs.move -> Wrong" in p for p in problems))
        self.assertIn("missing functions edge tabs.move -> tangent::TabMove", problems)

    def test_changed_stock_code_and_bubble(self):
        rows = self.compile("chrome/browser/extensions/example.cc", """
            void Navigate();
            struct LocationBarBubbleDelegateView {
              LocationBarBubbleDelegateView(int, void*);
            };
            void Bypass() { Navigate(); LocationBarBubbleDelegateView view(0, nullptr); }
        """)
        edges = contracts.collect(rows, {})[0]
        self.assertIn("Bypass -> Navigate", edges["extension-hosts"])
        self.assertTrue(edges["bubbles"])


if __name__ == "__main__":
    unittest.main()
