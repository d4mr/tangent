#!/usr/bin/env python3
"""A panel over a page is made of the kit's one glass and of nothing else.

`Kit::floating_glass` (docs/materials.md) is blur, tint, edge and shadow in
one. A surface that sets a backdrop, a material or a floating edge by itself
looks different from every card beside it, so those calls are refused outside
the places named here.
"""
from pathlib import Path
import re

SOURCE = Path(__file__).resolve().parents[1] / "tangent-ui" / "src"
OWN_GLASS = re.compile(r"\.(?:backdrop|material|floating)\(|\bMaterial::|\bfloating_(?:rim|shadows)\b")
# Not cards over a page: setup's own scene, the veil over a still picture that
# is the whole island, and the pill of development builds, which is always on
# and so stays solid.
ALLOWED = {
    ("secant_onboarding.rs", ".backdrop("): 3,
    ("secant_remote_active.rs", ".backdrop("): 1,
    ("secant_feedback.rs", ".floating("): 1,
}


def own_glass(name, text):
    """The places in one file beyond the allowed ones."""
    code = [line.split("//")[0] for line in text.splitlines()]
    found, seen = [], {}
    for number, line in enumerate(code, 1):
        for match in OWN_GLASS.finditer(line):
            key = (name, match.group())
            seen[key] = seen.get(key, 0) + 1
            if seen[key] > ALLOWED.get(key, 0):
                found.append(f"{name}:{number}: {match.group()}")
    return found


# The check catches what it is for, and only that.
assert own_glass("card.rs", "el()\n    .backdrop(Backdrop::blur(20.0))") == ["card.rs:2: .backdrop("]
assert own_glass("card.rs", "el().fill(x).floating(cx, 3)") and own_glass("card.rs", "m(Material::Thick)")
assert own_glass("secant_feedback.rs", "a.floating(cx, 3)\nb.floating(cx, 3)") == ["secant_feedback.rs:2: .floating("]
assert not own_glass("card.rs", "el().floating_glass(cx, 4) // not .backdrop(")

files = sorted(SOURCE.rglob("*.rs"))
assert len(files) > 50, f"no sources under {SOURCE}"
problems = [p for f in files for p in own_glass(f.name, f.read_text())]
if problems:
    raise SystemExit("Glass of its own; use floating_glass (docs/materials.md):\n" + "\n".join(problems))
print("Every floating panel is made of the kit's glass.")
