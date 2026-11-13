#!/usr/bin/env python3
"""wiring-edit-sites.py classifies each wiring tuple by where it enters
upstream. The classification is the measure the seam refactor is judged by,
so each kind is pinned here on a small, hand-written tuple, and the real
wiring module must load and classify every tuple."""

import importlib.util
import tempfile
import textwrap
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("wiring-edit-sites.py")
_spec = importlib.util.spec_from_file_location("wiring_edit_sites", SCRIPT)
assert _spec and _spec.loader
sites = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sites)


class ClassifyTest(unittest.TestCase):
    def test_include_lines(self):
        self.assertEqual(
            sites.classify("chrome/a.cc", '#include "a.h"\n',
                           '#include "a.h"\n#include "tangent/b.h"\n'),
            "include")

    def test_forward_declarations_are_include_like(self):
        self.assertEqual(
            sites.classify("chrome/a.h", "namespace web_app {\n",
                           "namespace tangent {\nclass Gate;\n"
                           "}  // namespace tangent\n\nnamespace web_app {\n"),
            "include")

    def test_build_file(self):
        self.assertEqual(
            sites.classify("chrome/browser/ui/BUILD.gn", '  "a.cc",\n',
                           '  "a.cc",\n  "//tangent:x",\n'),
            "include")

    def test_call_at_function_entry_is_a_seam(self):
        anchor = "int Controller::GetWindowId() const {\n  return id_;\n"
        insertion = ("int Controller::GetWindowId() const {\n"
                     "  if (int id = tangent::Id(this); id >= 0) {\n"
                     "    return id;\n  }\n  return id_;\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "seam")

    def test_entry_after_a_multiline_signature_is_a_seam(self):
        anchor = ("bool Unload::ShouldRun(\n"
                  "    content::WebContents* contents) {\n  return x;\n")
        insertion = ("bool Unload::ShouldRun(\n"
                     "    content::WebContents* contents) {\n"
                     "  tangent::Hook(contents);\n  return x;\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "seam")

    def test_entry_of_a_method_defined_in_a_cc_local_class_is_a_seam(self):
        anchor = ("  ~SessionRestoreImpl() override {\n"
                  "    GetActiveSessionRestorers().erase(this);\n")
        insertion = ("  ~SessionRestoreImpl() override {\n"
                     "    tangent::Abandon(profile_);\n"
                     "    GetActiveSessionRestorers().erase(this);\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "seam")

    def test_a_lambda_opening_a_block_is_not_a_signature(self):
        anchor = "  Visit([&](Browser* browser) {\n    Use(browser);\n"
        insertion = ("  Visit([&](Browser* browser) {\n"
                     "    tangent::Hook(browser);\n    Use(browser);\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")

    def test_rewriting_the_first_statement_is_a_body_edit(self):
        anchor = ("bool Unload::ShouldRun(\n"
                  "    content::WebContents* contents) {\n  return x;\n")
        insertion = ("bool Unload::ShouldRun(\n"
                     "    content::WebContents* contents) {\n"
                     "  return !tangent::Skip() && x;\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")

    def test_new_top_level_function_is_a_seam(self):
        anchor = "void Foo::Bar() {\n"
        insertion = ("void Foo::TangentHook() {\n  tangent::Do();\n}\n\n"
                     "void Foo::Bar() {\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "seam")

    def test_a_commented_new_top_level_function_is_a_seam(self):
        anchor = "}  // namespace\n"
        insertion = ("// Tangent: why the hook exists.\n"
                     "bool IsTangentView(NSView* view) {\n  return false;\n}\n"
                     "\n}  // namespace\n")
        self.assertEqual(sites.classify("chrome/a.mm", anchor, insertion),
                         "seam")

    def test_a_comment_before_a_statement_is_still_a_body_edit(self):
        anchor = "  Foo();\n  Bar();\n"
        insertion = ("  Foo();\n  // Tangent: a guard.\n"
                     "  if (tangent::Skip()) {\n    return;\n  }\n  Bar();\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")

    def test_insertion_inside_a_block_is_a_body_edit(self):
        anchor = textwrap.dedent("""\
              for (auto& window : windows) {
                if (window->show_state == kMinimized) {
            """)
        insertion = textwrap.dedent("""\
              for (auto& window : windows) {
                if (tangent::IsInternal(window)) {
                  continue;
                }
                if (window->show_state == kMinimized) {
            """)
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")

    def test_an_if_block_is_not_a_function_entry(self):
        anchor = "if (ready) {\n  Go();\n"
        insertion = "if (ready) {\n  tangent::Hook();\n  Go();\n"
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")

    def test_header_member_is_a_declaration(self):
        anchor = "  void OnTabDetached() override;\n"
        insertion = ("  void OnTabDetached() override;\n"
                     "  virtual bool ShouldBind();\n")
        self.assertEqual(sites.classify("chrome/a.h", anchor, insertion),
                         "declaration")

    def test_worst_hunk_wins(self):
        anchor = ('#include "a.h"\n\nvoid F() {\n  int x = 1;\n  Use(x);\n')
        insertion = ('#include "a.h"\n#include "tangent/t.h"\n\nvoid F() {\n'
                     "  int x = 1;\n  tangent::Hook(x);\n  Use(x);\n")
        self.assertEqual(sites.classify("chrome/a.cc", anchor, insertion),
                         "body")


class MeasureTest(unittest.TestCase):
    def write_wiring(self, body: str) -> Path:
        directory = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: [p.unlink() for p in directory.iterdir()] and
                        directory.rmdir())
        path = directory / "apply-wiring.py"
        path.write_text(body)
        return path

    def test_counts_per_file_and_transitions(self):
        path = self.write_wiring(textwrap.dedent('''\
            TRANSITIONS = [("chrome/a.cc", "old", "new")]
            EDITS = [
                ("chrome/a.cc", '#include "a.h"\\n',
                 '#include "a.h"\\n#include "t.h"\\n', "t.h"),
                ("chrome/a.cc", "  Go();\\n", "  tangent::Hook();\\n  Go();\\n",
                 "Hook"),
                ("chrome/b.cc", "void F() {\\n", "void F() {\\n  T();\\n", "T"),
            ]
            '''))
        report = sites.measure(sites.load_wiring(path))
        self.assertEqual(report["edits"], 3)
        self.assertEqual(report["files"], 2)
        self.assertEqual(report["transitions"], 1)
        self.assertEqual(report["totals"],
                         {"include": 1, "seam": 1, "declaration": 0,
                          "body": 1})
        self.assertEqual(report["per_file"]["chrome/a.cc"]["total"], 2)
        self.assertEqual(report["per_file"]["chrome/a.cc"]["transitions"], 1)

    def test_the_real_wiring_classifies_every_tuple(self):
        report = sites.measure(sites.load_wiring(sites.WIRING))
        self.assertGreater(report["edits"], 0)
        self.assertEqual(sum(report["totals"].values()), report["edits"])


if __name__ == "__main__":
    unittest.main()
