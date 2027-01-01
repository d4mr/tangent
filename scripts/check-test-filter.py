#!/usr/bin/env python3
"""Require every Tangent test case to be linked and selected exactly once."""

import argparse
import fnmatch
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/lib"))
from chromium_tree import shared_chromium_dir

UNIT = "unit_tests"
SYNC = "tangent_sync_unittests"
BROWSER = "tangent_browser_tests"
# Browser tests that run apart from the rest: on the real clock, and one at a time.
APART = ("real_time", "serial")
MACROS = {"TEST", "TEST_F", "TEST_P", "IN_PROC_BROWSER_TEST_F", "IN_PROC_BROWSER_TEST_P"}


def filters():
    spec = json.loads((ROOT / "scripts/test-filters.json").read_text())
    for key in (UNIT, BROWSER, *APART):
        if not spec.get(key) or not all(isinstance(s, str) and s for s in spec[key]):
            raise ValueError(f"missing test filters for {key}")
    apart = [":".join(spec[key]) for key in APART]
    return {UNIT: [":".join(spec[UNIT])],
            BROWSER: [":".join(spec[BROWSER]) + "-" + ":".join(apart), *apart]}


def cases(path):
    # gtest names live in macro arguments before expansion. Ask Clang's lexer
    # for tokens without requiring Chromium headers, defines or a built tree.
    result = subprocess.run(["clang", "-cc1", "-x", "objective-c++",
                             "-dump-raw-tokens", path], capture_output=True,
                            text=True, check=True)
    tokens = []
    for line in result.stderr.splitlines():
        kind, separator, rest = line.partition(" '")
        if kind == "raw_identifier":
            tokens.append(rest.partition("'")[0])
        elif kind in ("l_paren", "r_paren", "comma"):
            tokens.append(kind)
        elif kind not in ("unknown", "comment") and kind.isidentifier() and separator:
            tokens.append(None)
    for i, token in enumerate(tokens):
        if token in MACROS and tokens[i + 1:i + 6:2] == ["l_paren", "comma", "r_paren"]:
            yield f"{tokens[i + 2]}.{tokens[i + 4]}"


def registered(binary):
    if not binary.is_file():
        raise RuntimeError(f"built test binary is missing: {binary}")
    output = subprocess.check_output([binary, "--gtest_list_tests"], text=True, timeout=300)
    suite = None
    for line in output.splitlines():
        name = line.partition("#")[0].strip()
        if not name:
            continue
        if name.endswith("."):
            suite = name[:-1]
        elif suite and line[0].isspace():
            # Parameterized tests use Prefix/Suite.Case/N.
            for part in suite.split("/"):
                yield f"{part}.{name.split('/')[0]}"


def selected(name, expression):
    include, _, exclude = expression.partition("-")
    return (any(fnmatch.fnmatchcase(name, p) for p in include.split(":"))
            and not any(fnmatch.fnmatchcase(name, p) for p in exclude.split(":")))


def verify(root, out, plan):
    problems = []
    total = 0
    source = root / "tangent-chromium"
    suites = {UNIT: set(), SYNC: set(), BROWSER: set()}
    for label in ("unittest", "browsertest"):
        for path in sorted(source.rglob(f"*{label}*")):
            if path.suffix not in (".cc", ".mm"):
                continue
            binary = BROWSER if label == "browsertest" else UNIT
            if binary == UNIT and source / "browser/sync" in path.parents:
                binary = SYNC
            suites[binary].update(cases(path))
    for binary, expected in suites.items():
        linked = set(registered(out / binary))
        if not expected:
            problems.append(f"{binary}: no test cases discovered")
        for name in sorted(expected):
            if name not in linked:
                problems.append(f"{binary}: {name} not registered")
            # The dedicated sync binary runs unfiltered.
            if binary != SYNC and sum(selected(name, expr) for expr in plan[binary]) != 1:
                problems.append(f"{binary}: {name} must be selected once")
        total += len(expected)
    for group, names in zip(APART, plan[BROWSER][1:], strict=True):
        for name in names.split(":"):
            if name not in suites[BROWSER]:
                problems.append(f"stale {group} test: {name}")
    if problems:
        raise RuntimeError("\n".join(problems))
    print(f"Verified {total} linked and selected test cases.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter", choices=[UNIT, BROWSER, *APART])
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    try:
        plan = filters()
        if args.filter:
            print(plan[BROWSER][1 + APART.index(args.filter)] if args.filter in APART
                  else plan[args.filter][0])
        else:
            verify(ROOT, args.out or shared_chromium_dir(ROOT) / "src/out/Tangent", plan)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
