#!/usr/bin/env python3
"""Count and classify the edit sites apply-wiring.py makes in upstream files.

The cost of a Chromium bump is the number of anchors that can drift, and an
anchor in the middle of a function body drifts far more often than one on a
signature (docs/chromium-upgrade.md, "Re-anchor"). This reports, per upstream
file, how many EDITS tuples apply-wiring.py carries and what kind each one is:

  include      only #include / #import / import lines, or a BUILD/.gni file;
  seam         the edit enters upstream at a stable signature: new top-level
               definitions (a function, a class), or a pure insertion as the
               first statement of a function whose signature the anchor
               names;
  declaration  member declarations added inside a class in a header (a new
               field, method or friend; the signature it hooks is upstream's);
  body         anything else: an edit inside a function body.

A tuple takes the worst kind of any of its hunks (body > declaration > seam >
include). TRANSITIONS are counted separately: they migrate an already-wired
tree and never apply to a pristine one.

The classification is mechanical on purpose, so a number can be compared
across commits. It reads only the wiring module; no Chromium tree is needed.

Usage: scripts/wiring-edit-sites.py [--json] [--files PATH...] [--wiring FILE]
"""

from __future__ import annotations

import argparse
import collections
import difflib
import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WIRING = ROOT / "tangent-chromium" / "patches" / "apply-wiring.py"

KINDS = ("include", "seam", "declaration", "body")
RANK = {kind: rank for rank, kind in enumerate(KINDS)}

INCLUDE_RE = re.compile(
    r"^\s*(#\s*(include|import)\b|import\s|export\s+\*\s+from\s)"
    # Forward declarations and the namespace braces around them.
    r"|^(class|struct)\s+\w+;\s*$|^namespace\s+\w+\s*\{\s*$"
    r"|^\}\s*//\s*namespace\b")
BUILD_SUFFIXES = (".gn", ".gni")


def load_wiring(path: Path):
    spec = importlib.util.spec_from_file_location("apply_wiring_sites", path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def is_include_line(line: str) -> bool:
    return not line.strip() or bool(INCLUDE_RE.match(line))


def is_top_level(line: str) -> bool:
    """A line starting a declaration at file scope (column 0)."""
    return bool(line) and not line[0].isspace() and not line.startswith(
        ("}", "//", "#", "/*", "*"))


def opens_function_body(lines: list[str], index: int) -> bool:
    """Whether lines[index] ends a function signature that starts at column 0.

    Walks back over continuation lines (indented, not ending a statement)
    to the line the signature began on.
    """
    line = lines[index].rstrip()
    if not line.endswith("{") or line.lstrip().startswith(("if ", "if(", "for ",
                                                          "for(", "while ",
                                                          "switch ", "} else",
                                                          "else", "do ")):
        return False
    for back in range(index, -1, -1):
        candidate = lines[back]
        if is_top_level(candidate):
            # A class/struct/namespace head is not a function body.
            return not re.match(r"^(class|struct|namespace|enum|union)\b",
                                candidate)
        if is_in_class_definition_head(candidate):
            # A method defined inside a class body (a .cc-local class such as
            # SessionRestoreImpl is defined that way).
            return True
        stripped = candidate.rstrip()
        if back != index and stripped.endswith((";", "}", "{")):
            return False
    return False


STATEMENT_KEYWORDS = ("if", "for", "while", "switch", "return", "else", "do",
                      "case", "try", "catch", "using", "auto", "const",
                      "static_assert")


def is_in_class_definition_head(line: str) -> bool:
    """A method signature written inside a class body: indented exactly two
    spaces, naming a function, and nothing a statement would contain (an
    assignment, a lambda, a terminating semicolon, a control keyword)."""
    if not re.match(r"^  [^\s]", line):
        return False
    body = line.strip()
    first = re.split(r"[\s(<:]", body, maxsplit=1)[0]
    if first in STATEMENT_KEYWORDS or first.startswith(("//", "}", "#")):
        return False
    if any(token in body for token in ("=", "[", ";", "->", ".", "<<")):
        return False
    return "(" in body or body.startswith("~")


def in_class_body(lines: list[str], index: int) -> bool:
    """Whether lines[index] sits directly in a class/struct body (a header
    member list): the nearest enclosing open brace is a class head."""
    depth = 0
    for back in range(index, -1, -1):
        stripped = lines[back].strip()
        depth += stripped.count("}") - stripped.count("{")
        if depth < 0:
            return bool(re.match(r"^(class|struct)\b", lines[back].lstrip()))
    return False


def classify_hunk(path: str, anchor: list[str], insertion: list[str],
                  tag: str, a0: int, a1: int, b0: int, b1: int) -> str:
    removed = anchor[a0:a1]
    added = insertion[b0:b1]
    if path.endswith(BUILD_SUFFIXES):
        return "include"
    if all(is_include_line(line) for line in removed + added):
        return "include"
    pure_insertion = tag == "insert"
    # The first inserted line that is code: a definition's leading comment
    # does not make it a body edit.
    first_added = next((line for line in added if line.strip()
                        and not line.lstrip().startswith(("//", "/*", "*"))),
                       "")
    in_class = a0 > 0 and in_class_body(anchor, a0 - 1)
    # New definitions at file scope: the inserted text starts at column 0
    # and replaces nothing.
    if pure_insertion and is_top_level(first_added) and not in_class:
        return "seam"
    # A pure insertion as a function's first statement.
    if pure_insertion and a0 > 0 and opens_function_body(anchor, a0 - 1):
        return "seam"
    # Members added to (or changed in) a class's declaration list: a header
    # line at one level of indentation, outside any function body.
    first_changed = next((line for line in removed + added if line.strip()
                          and not line.lstrip().startswith("//")), "")
    if path.endswith(".h") and (in_class or re.match(r"^  \S", first_changed)):
        return "declaration"
    return "body"


def classify(path: str, anchor: str, insertion: str) -> str:
    a = anchor.splitlines()
    b = insertion.splitlines()
    kinds = []
    matcher = difflib.SequenceMatcher(a=a, b=b, autojunk=False)
    for tag, a0, a1, b0, b1 in matcher.get_opcodes():
        if tag == "equal":
            continue
        kinds.append(classify_hunk(path, a, b, tag, a0, a1, b0, b1))
    if not kinds:
        return "include"
    return max(kinds, key=RANK.__getitem__)


def measure(wiring) -> dict:
    per_file: dict[str, collections.Counter] = collections.defaultdict(
        collections.Counter)
    for path, anchor, insertion, _marker in wiring.EDITS:
        per_file[path][classify(path, anchor, insertion)] += 1
    totals = collections.Counter()
    for counts in per_file.values():
        totals.update(counts)
    transitions = collections.Counter(path for path, _, _ in
                                      wiring.TRANSITIONS)
    return {
        "edits": len(wiring.EDITS),
        "files": len(per_file),
        "transitions": sum(transitions.values()),
        "totals": {kind: totals[kind] for kind in KINDS},
        "per_file": {
            path: {kind: counts[kind] for kind in KINDS} |
            {"total": sum(counts.values()),
             "transitions": transitions.get(path, 0)}
            for path, counts in per_file.items()
        },
    }


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--wiring", type=Path, default=WIRING)
    parser.add_argument("--files", nargs="*", default=None,
                        help="report only these upstream paths")
    parser.add_argument("--top", type=int, default=0,
                        help="list only the N files with the most edits")
    args = parser.parse_args(argv)

    report = measure(load_wiring(args.wiring))
    rows = sorted(report["per_file"].items(),
                  key=lambda item: (-item[1]["total"], item[0]))
    if args.files is not None:
        wanted = set(args.files)
        rows = [row for row in rows if row[0] in wanted]
        missing = wanted - {path for path, _ in rows}
        rows += [(path, {**{kind: 0 for kind in KINDS}, "total": 0,
                         "transitions": 0}) for path in sorted(missing)]
    elif args.top:
        rows = rows[:args.top]

    if args.json:
        print(json.dumps({**report, "per_file": dict(rows)}, indent=2,
                         sort_keys=True))
        return 0

    print(f"{'total':>5} {'body':>4} {'decl':>4} {'seam':>4} {'incl':>4}  "
          "file")
    for path, counts in rows:
        extra = (f"  (+{counts['transitions']} transition)"
                 if counts["transitions"] else "")
        print(f"{counts['total']:>5} {counts['body']:>4} "
              f"{counts['declaration']:>4} {counts['seam']:>4} "
              f"{counts['include']:>4}  {path}{extra}")
    totals = report["totals"]
    print(f"\n{report['edits']} edit sites in {report['files']} upstream "
          f"files: {totals['body']} in function bodies, "
          f"{totals['declaration']} class declarations, {totals['seam']} at "
          f"signatures, {totals['include']} include/BUILD lines; "
          f"{report['transitions']} transition(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
