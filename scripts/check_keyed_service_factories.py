"""Check the factory list without a Chromium checkout. Clang checks resolved calls."""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1] / "tangent-chromium"
REGISTRATION = "chrome/browser/profiles/chrome_browser_main_extra_parts_profiles.cc"


def missing_factories(root):
    factories = set()
    for path in (root / "browser").rglob("*"):
        if (path.suffix not in {".cc", ".mm", ".h", ".inc"} or
                "test" in path.relative_to(root).parts or
                path.name.endswith(("test.cc", "test.mm"))):
            continue
        source = re.sub(r"//[^\n]*|/\*.*?\*/", "", path.read_text(), flags=re.S)
        factories.update(re.findall(
            r"\b(?:class|struct)\s+(\w+)\s*(?:final\s*)?:\s*(?:public\s+)?"
            r"(?:\w+::)*(?:Refcounted)?(?:Profile|BrowserContext)KeyedServiceFactory\b",
            source))
    for patch in (root / "patches").glob("*.patch"):
        in_list = False
        for line in patch.read_text().splitlines():
            if line.startswith("+++ "):
                in_list = line == "+++ b/" + REGISTRATION
            if in_list and line.startswith("+"):
                match = re.fullmatch(
                    r"\+\s*tangent::(?:Ensure(\w+)Built|(\w+)::GetInstance)\(\);\s*", line)
                if match:
                    factories.discard(match[1] or match[2])
    return factories


if __name__ == "__main__":
    missing = missing_factories(ROOT)
    if missing:
        sys.exit(f"Register {', '.join(sorted(missing))} before profile creation in {REGISTRATION}")
