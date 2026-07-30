#!/usr/bin/env python3
"""Regression tests for release-dylib prerequisites in advertised test runners."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


def executable_lines(path: Path) -> list[str]:
    return [
        line.strip()
        for line in path.read_text().splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]


class TestEntrypointOrderTest(unittest.TestCase):
    def assert_release_ui_precedes_cargo_test(
        self, script: str, build_command: str, cargo_test_fragment: str
    ) -> None:
        lines = executable_lines(ROOT / script)
        self.assertIn(
            build_command,
            lines,
            f"{script} must invoke the release UI build as an executable command",
        )
        build_index = lines.index(build_command)
        cargo_test_index = next(
            index
            for index, line in enumerate(lines)
            if cargo_test_fragment in line
        )
        self.assertLess(
            build_index,
            cargo_test_index,
            f"{script} must build the release dylib before cargo test runs "
            "abi_drift against that real artifact",
        )

    def test_check_builds_release_dylib_before_cargo_test(self) -> None:
        self.assert_release_ui_precedes_cargo_test(
            "scripts/check.sh",
            '"$SCRIPT_DIR/build-ui.sh"',
            '"$CARGO_BIN" test --locked',
        )

    def test_test_all_builds_release_dylib_before_cargo_test(self) -> None:
        self.assert_release_ui_precedes_cargo_test(
            "scripts/test-all.sh",
            '"$TANGENT_SCRIPT_DIR/build-ui.sh"',
            '"$TANGENT_CARGO_BIN" test',
        )


if __name__ == "__main__":
    unittest.main()
