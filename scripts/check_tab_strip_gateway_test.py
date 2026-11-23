#!/usr/bin/env python3
"""Prove `check-tab-strip-gateway.py` can fail, for every reason it claims."""

from __future__ import annotations

import importlib.util
import pathlib
import sys
import unittest

MODULE_PATH = pathlib.Path(__file__).resolve().parent / "check-tab-strip-gateway.py"
spec = importlib.util.spec_from_file_location("tab_strip_gateway", MODULE_PATH)
assert spec and spec.loader
gateway = importlib.util.module_from_spec(spec)
sys.modules["tab_strip_gateway"] = gateway
spec.loader.exec_module(gateway)

ROLLBACK = "model->CloseWebContentsAt(index, TabCloseTypes::CLOSE_NONE);\n"


def clean_tree() -> dict[str, str]:
    files = {path: "model->MoveWebContentsAt(1, 2, false);\n" for path in gateway.GATEWAYS}
    for path, _ in gateway.BIRTH_ROLLBACKS:
        files[path] = ROLLBACK
    files["ui/views/tangent_other.cc"] = "service->ReorderTab(target, 2);\n"
    return files


class CheckTabStripGatewayTest(unittest.TestCase):
    def test_a_clean_tree_passes(self) -> None:
        self.assertEqual(gateway.check(clean_tree()), [])

    def test_every_mutator_outside_a_gateway_fails(self) -> None:
        for mutator in gateway.MUTATORS:
            with self.subTest(mutator):
                files = clean_tree()
                files["ui/views/tangent_other.cc"] = f"model->{mutator}(1);\n"
                problems = gateway.check(files)
                self.assertEqual(len(problems), 1)
                self.assertIn(mutator, problems[0])

    def test_a_second_call_beside_a_rollback_fails(self) -> None:
        files = clean_tree()
        path = "ui/views/tangent_saved_tabs_controller.cc"
        files[path] = ROLLBACK + ROLLBACK
        self.assertTrue(gateway.check(files))

    def test_another_mutator_in_a_rollback_file_fails(self) -> None:
        files = clean_tree()
        path = "ui/views/tangent_saved_tabs_controller.cc"
        files[path] = ROLLBACK + "model->ActivateTabAt(0);\n"
        self.assertTrue(gateway.check(files))

    def test_a_stale_exception_fails(self) -> None:
        files = clean_tree()
        files["ui/views/tangent_browser_view_commands.cc"] = "// gone\n"
        self.assertTrue(gateway.check(files))

    def test_a_missing_gateway_fails(self) -> None:
        files = clean_tree()
        del files["workspace/tangent_workspace_service.cc"]
        self.assertTrue(gateway.check(files))

    def test_an_empty_tree_fails(self) -> None:
        self.assertTrue(gateway.check({}))

    def test_comments_and_tests_are_not_calls(self) -> None:
        files = clean_tree()
        files["ui/views/tangent_other.cc"] = "// model->ActivateTabAt(0);\n"
        files["ui/views/tangent_other_unittest.cc"] = "model->ActivateTabAt(0);\n"
        files["test/tangent_helper.cc"] = "model->ActivateTabAt(0);\n"
        self.assertEqual(gateway.check(files), [])

    def test_the_real_tree_passes(self) -> None:
        self.assertEqual(gateway.check(gateway.read_tree()), [])


if __name__ == "__main__":
    unittest.main()
