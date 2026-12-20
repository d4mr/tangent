#!/usr/bin/env python3
"""Analyze macOS production sources with their actual GN compile commands."""
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
import functools
import hashlib
import json
import os
import shlex
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "scripts/lib"))
from chromium_tree import shared_chromium_dir
import patches
import contracts

SRC = shared_chromium_dir(ROOT) / "src"
OUT = SRC / "out/Tangent"
NINJA = SRC / "third_party/ninja/ninja"
CACHE = ROOT / "target/semantic"
LLVM = Path(os.environ.get("TANGENT_LLVM", "/opt/homebrew/opt/llvm"))
TOOL = CACHE / "inspect"
EXT = contracts.EXT


def output(*args):
    return subprocess.check_output(args, cwd=OUT, text=True)


def build_tool():
    CACHE.mkdir(parents=True, exist_ok=True)
    version = subprocess.check_output([LLVM / "bin/llvm-config", "--version"], text=True).strip()
    if version.split('.')[0] != "23":
        sys.exit(f"Expected LLVM 23, got {version}. Set TANGENT_LLVM to its prefix.")
    source = HERE / "inspect.cc"
    key = hashlib.sha256(source.read_bytes() + str(LLVM.resolve()).encode() + version.encode()).hexdigest()
    stamp = CACHE / "version"
    if not TOOL.exists() or not stamp.exists() or stamp.read_text() != key:
        subprocess.run([LLVM / "bin/clang++", "-std=c++20", "-fno-rtti", "-isystem",
                        LLVM / "include", source, "-L", LLVM / "lib", f"-Wl,-rpath,{LLVM}/lib",
                        "-lclang-cpp", "-lLLVM", "-o", TOOL], check=True)
        stamp.write_text(key)
    return key


def production(path):
    if path.startswith("tangent/browser/"):
        # This gtest fixture builds a synthetic strip in tangent_sync_unittests.
        if path == "tangent/browser/sync/tangent_sync_tabs.cc":
            return False
        return "/test/" not in path and not path.endswith(("test.cc", "test.mm", "_fuzzer.cc"))

    return not any(x in path for x in ("/test/", "/tests/", "/android/", "test_util", "_uitest_",
                                       "test_support", "test.cc", "test.mm", "_fuzzer", "_test_"))


def candidates():
    # This only schedules compiler work. All decisions use resolved AST nodes.
    files = (set(patches.targets(ROOT)) | set(contracts.DIALOG_LIFECYCLE) |
             set(contracts.HOST_BINDING_FILES) | set(contracts.SESSION_RESTORE_INFOBAR_FILES))
    dirs = ["tangent/browser", *EXT[:3], "chrome/browser/ui"]
    ui_view_markers = (
        b"LocationBarBubbleDelegateView",
        b"TabDialogManager",
        b"kActiveContentsWebViewRetrievalId",
        b"CreateBubble",
        b"CreateDialogWidget",
    )
    for directory in dirs:
        for f in (SRC / directory).rglob("*"):
            if f.suffix not in (".cc", ".mm"):
                continue
            path = f.relative_to(SRC).as_posix()
            if path.startswith("chrome/browser/ui/") and not path.startswith(EXT):
                content = f.read_bytes()
                if path.startswith("chrome/browser/ui/views/"):
                    if not any(marker in content for marker in ui_view_markers):
                        continue
                elif b"TabDialogManager" not in content:
                    continue
            files.add(path)
    return {p for p in files if p.endswith((".cc", ".mm")) and production(p)}


def additions(wired):
    # Patches can apply at an offset. Attribute calls using the verified
    # checkout, including tracked edits inside nested DEPS repositories.
    groups = defaultdict(list)
    for path in wired:
        if path.endswith((".cc", ".mm", ".h")):
            repo, inner = patches.owning_repo(SRC, path)
            groups[repo].append(inner)
    result = {}
    for repo, paths in groups.items():
        diff = subprocess.check_output(
            ["git", "diff", "--no-ext-diff", "--no-color", "--no-renames",
             "--src-prefix=a/", "--dst-prefix=b/", "--unified=0", "HEAD", "--", *sorted(paths)],
            cwd=SRC / repo, text=True)
        result.update(contracts.added_lines(diff, repo + "/" if repo else ""))
    return result


def compilation_commands(paths):
    # Ninja's read-only graph tools expand the toolchain's rsp variables
    # without invoking a build or materializing Chromium's entire compdb.
    # The sync test target can compile instrumented copies instead of these
    # originals. Use its flags to inspect the original, preserving the path
    # and source locations. Prefer a direct command whenever one exists.
    generated = {
        "gen/chrome/test/cookie_mutant.cc": "tangent/browser/sync/cookie_recorder.cc",
        "gen/chrome/test/tab_mutant.cc": "tangent/browser/sync/tab_reporter.cc",
    }
    stems = {Path(p).stem for p in (*paths, *generated)}
    fallback = {}
    objects = [line.split(": ", 1)[0] for line in output(NINJA, "-t", "targets", "all").splitlines()
               if line.endswith((".o: cxx", ".o: objcxx")) and
               Path(line.split(": ", 1)[0]).stem in stems]
    if not objects:
        sys.exit("No compilation commands. Build a Tangent snapshot first.")
    commands = {}
    for line in output(NINJA, "-t", "commands", "-s", *objects).splitlines():
        argv = shlex.split(line)
        if "-c" not in argv:
            continue
        src = argv[argv.index("-c") + 1].removeprefix("../../")
        if src not in paths and generated.get(src) not in paths:
            continue
        # The standalone frontend owns code generation and dependency output.
        # Keep the original language, SDK, defines and include search paths.
        args = []
        it = iter(argv[1:])
        for flag in it:
            if flag in ("-MF", "-MT", "-o", "-c", "-Xclang", "-mllvm"):
                next(it)
            elif flag not in ("-MMD", "-MD"):
                args.append(flag)
        if src in generated:
            fallback[generated[src]] = args
        else:
            commands.setdefault(src, args)
    for src, args in fallback.items():
        commands.setdefault(src, args)
    return commands


@functools.cache
def stamp(path):
    try:
        return (OUT / path).stat().st_mtime_ns
    except FileNotFoundError:
        return None


def inspect(item):
    src, args = item
    name = CACHE / src
    name.parent.mkdir(parents=True, exist_ok=True)
    key = hashlib.sha256(json.dumps([args, version, str(OUT)]).encode()).hexdigest()
    if name.exists():
        data = json.loads(name.read_bytes())
        if data["key"] == key and all(
                stamp(path) == expected for path, expected in data["deps"].items()):
            return data["facts"]
    with tempfile.TemporaryDirectory() as tmp:
        dep = Path(tmp) / "unit.d"
        cmd = [TOOL, LLVM / "bin/clang++", *args, "-w", "-fsyntax-only", "-MD", "-MF",
               dep, "-MT", "unit", "../../" + src]
        result = subprocess.run(cmd, cwd=OUT, text=True, capture_output=True)
        if result.returncode:
            raise RuntimeError(f"{src}: {result.stderr[:1800]}")
        facts = [json.loads(line) for line in result.stdout.splitlines()]
        paths = shlex.split(dep.read_text().replace("\\\n", " ").partition(":")[2])
        deps = {path: stamp(path) for path in paths}
        if not deps or None in deps.values():
            raise RuntimeError(f"{src}: invalid dependencies")
        temp = name.with_suffix(".tmp")
        temp.write_text(json.dumps(dict(key=key, facts=facts, deps=deps)))
        temp.replace(name)
        print(f"Analyzed {src}", flush=True)
        return facts


if __name__ == "__main__":
    if not (SRC / "tangent").is_symlink() or (SRC / "tangent").resolve() != ROOT / "tangent-chromium":
        sys.exit("Shared Chromium tree is serving a different checkout. Build this checkout first.")
    version = build_tool()
    paths = candidates()
    commands = compilation_commands(paths)
    omitted = paths - commands.keys()
    print(f"{len(commands)} production units, {len(omitted)} outside build graph", flush=True)
    (CACHE / "omitted").write_text("\n".join(sorted(omitted)))
    (CACHE / "commands.json").write_text(json.dumps(commands))
    missing = {p for p in omitted if p.startswith("tangent/")} | (omitted & patches.targets(ROOT))
    unsupported = {"android_webview/browser/aw_content_browser_client.cc",
                   "chromecast/browser/cast_content_browser_client.cc"}
    errors = []
    if missing - unsupported:
        errors.append(f"Missing production compile commands: {sorted(missing - unsupported)}")
        print(errors[-1], file=sys.stderr)
    wired = patches.targets(ROOT)
    changed = additions(wired)
    with ThreadPoolExecutor(max_workers=4) as pool:
        order = sorted(commands.items(), key=lambda item: (
            not item[0].startswith("tangent/"), item[0] not in wired, item[0]))
        futures = [pool.submit(inspect, item) for item in order]
        for future in as_completed(futures):
            problem = future.exception()
            if problem:
                errors.append(str(problem))
                print(problem, file=sys.stderr, flush=True)
    if errors:
        sys.exit(f"Analysis incomplete ({len(errors)} errors)")
    if (SRC / "tangent").resolve() != ROOT / "tangent-chromium" or additions(wired) != changed:
        sys.exit("Chromium inputs changed during the audit. Rerun check-semantic.sh.")
    results = (future.result() for future in futures)
    problems = contracts.check((fact for unit in results for fact in unit),
                               changed)
    if problems:
        sys.exit("\n".join(problems))
    print(f"Semantic contracts passed for {len(commands)} translation units.")
