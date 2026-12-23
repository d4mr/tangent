#!/usr/bin/env python3
"""What the browser costs while nobody does anything.

Usage: scripts/idle-cost.py SNAPSHOT [--seconds 120] [--settle 20] [--json FILE]
                            [--log FILE] [--each]
       scripts/idle-cost.py --compare BEFORE.json AFTER.json

Starts TangentIdleCostTest of a build snapshot in a data folder of its own:
40 tabs in 8 spaces with the pages below, served from here. Six cases: the
window in front and still, covered, and the app hidden, each with every tab
awake and then with all of them asleep that may sleep. Per process it reads
CPU time, instructions, wake-ups, bytes written and memory from the kernel's
own counters at the start and the end of each case (proc_pid_rusage, which
needs no rights for processes of your own), and counts the frames that the
chrome drew from its trace.

CPU time and wake-ups depend on what else the Mac does. Instructions hardly
do, so compare those between two runs. Set TANGENT_TEST_DISPLAY=offscreen to
keep the window off your screen.
"""
import argparse
import base64
from collections import defaultdict
import ctypes
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
TEXT = "<p>The path follows the river for a while, then climbs past the old mill and the orchard wall.</p>" * 60
# What the tab with this number does. All others only show text.
KINDS = {
    3: "second", 7: "second", 11: "second", 17: "second", 22: "second", 28: "second",
    13: "tenth", 26: "tenth",
    19: "socket",
    9: "animation", 33: "frames",
}
SCRIPTS = {
    "text": "",
    "second": "<b id=n></b><script>setInterval(() => n.textContent = Date.now(), 1000)</script>",
    "tenth": "<b id=n></b><script>setInterval(() => n.textContent = Date.now(), 100)</script>",
    "socket": "<b id=n></b><script>new WebSocket(`ws://${location.host}/socket`)"
              ".onmessage = e => n.textContent = e.data</script>",
    "animation": "<style>@keyframes a{to{transform:rotate(1turn)}}#n{animation:a 2s linear infinite;width:80px;"
                 "height:80px;background:teal}</style><div id=n></div>",
    "frames": "<b id=n></b><script>(function f() { n.textContent = performance.now(); requestAnimationFrame(f) })()</script>",
}
# Every tab but the one on screen.
SLEEPERS = 39
CASES = [f"{tabs}-{window}" for tabs in ("awake", "asleep") for window in ("front", "covered", "hidden")]


class Pages(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == "/socket":
            return self.socket()
        number = re.fullmatch(r"/(\d+)", self.path)
        if number:
            n = int(number[1])
            body = (f"<!doctype html><meta charset=utf-8><title>Page {n}</title><link rel=icon href=/icon/{n}>"
                    f"<body style='font:16px/1.5 system-ui;max-width:760px;margin:40px auto'>"
                    f"{SCRIPTS[KINDS.get(n, 'text')]}{TEXT}")
            kind = "text/html"
        elif self.path.startswith("/icon/"):
            hue = int(self.path.split("/")[-1]) * 47 % 360
            body = (f"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'>"
                    f"<rect width='32' height='32' rx='7' fill='hsl({hue},70%,50%)'/></svg>")
            kind = "image/svg+xml"
        else:
            return self.send_error(404)
        data = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def socket(self):
        """A message every five seconds, as a chat that is open sends."""
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        self.close_connection = True
        try:
            while True:
                text = str(time.time()).encode()
                self.wfile.write(bytes([0x81, len(text)]) + text)
                time.sleep(5)
        except OSError:
            pass


class Usage(ctypes.Structure):
    """struct rusage_info_v4 of <sys/resource.h>."""
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(name, ctypes.c_uint64) for name in (
        "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins", "wired_size", "resident_size",
        "phys_footprint", "proc_start_abstime", "proc_exit_abstime", "child_user_time", "child_system_time",
        "child_pkg_idle_wkups", "child_interrupt_wkups", "child_pageins", "child_elapsed_abstime",
        "diskio_bytesread", "diskio_byteswritten",
        "cpu_time_qos_default", "cpu_time_qos_maintenance", "cpu_time_qos_background", "cpu_time_qos_utility",
        "cpu_time_qos_legacy", "cpu_time_qos_user_initiated", "cpu_time_qos_user_interactive",
        "billed_system_time", "serviced_system_time", "logical_writes", "lifetime_max_phys_footprint",
        "instructions", "cycles", "billed_energy", "serviced_energy", "interval_max_phys_footprint", "runnable_time")]


class Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


LIBC = ctypes.CDLL(None, use_errno=True)
TIMEBASE = Timebase()
LIBC.mach_timebase_info(ctypes.byref(TIMEBASE))


def usage(pid):
    u = Usage()
    if LIBC.proc_pid_rusage(pid, 4, ctypes.byref(u)):
        return None
    to_ms = TIMEBASE.numer / TIMEBASE.denom / 1e6
    return {"cpu_ms": (u.user_time + u.system_time) * to_ms, "wakeups": u.pkg_idle_wkups + u.interrupt_wkups,
            "minstr": u.instructions / 1e6, "written": u.diskio_byteswritten, "logical": u.logical_writes,
            "energy_mj": u.billed_energy / 1e6, "footprint": u.phys_footprint}


def processes(browser):
    """The browser and its children: pid -> what it is."""
    out = subprocess.run(["/bin/ps", "-axo", "pid=,ppid=,command="], text=True, capture_output=True, check=True).stdout
    found = {browser: "browser"}
    for line in out.splitlines():
        pid, parent, command = line.split(None, 2)
        if int(parent) != browser:
            continue
        kind = re.search(r"--type=(\S+)", command)
        part = re.search(r"--utility-sub-type=(?:\w+\.mojom\.)?(\w+)", command)
        if kind:
            found[int(pid)] = part[1] if part else kind[1].replace("-process", "")
    return found


def snapshot(browser):
    return time.monotonic(), {pid: (kind, u) for pid, kind in processes(browser).items() if (u := usage(pid))}


def difference(before, after):
    (start, old), (end, new) = before, after
    rows = []
    for pid, (kind, now) in new.items():
        was = old.get(pid, (kind, dict.fromkeys(now, 0)))[1]
        row = {k: (now[k] - was[k]) / (end - start) for k in now if k != "footprint"}
        rows.append({"kind": kind, "pid": pid, "footprint": now["footprint"], **row})
    return {"seconds": end - start, "processes": rows, "ended": len(old.keys() - new.keys())}


def by_kind(case):
    total = defaultdict(lambda: defaultdict(float))
    for row in case["processes"]:
        for key in (row["kind"], "all"):
            total[key]["count"] += 1
            for name, value in row.items():
                if name not in ("kind", "pid"):
                    total[key][name] += value
    return total


HEAD = f"{'':14}{'':>4}{'CPU ms/s':>10}{'Minstr/s':>10}{'wakes/s':>9}{'KB/s disk':>10}{'MB':>8}"


def line(name, t):
    return (f"{name[:14]:14}{t['count']:4.0f}{t['cpu_ms']:10.2f}{t['minstr']:10.2f}{t['wakeups']:9.1f}"
            f"{t['written'] / 1024:10.2f}{t['footprint'] / 2**20:8.0f}")


def show(cases, each):
    for name, case in cases.items():
        print(f"\n{name}: {case['seconds']:.0f} s, {case['asleep']} asleep, chrome drew {case['frames']} frames"
              f" and its clock ticked {case['ticks']} times, visible={case['visible']} hidden={case['hidden']}")
        print(HEAD)
        total = by_kind(case)
        for kind in sorted(total, key=lambda k: (k == "all", -total[k]["minstr"])):
            print(line(kind, total[kind]))
        if each:
            for row in sorted(case["processes"], key=lambda r: -r["minstr"])[:12]:
                print("  " + line(f"{row['kind']} {row['pid']}", {"count": 1, **row}))


def compare(before, after):
    old, new = (json.loads(Path(p).read_text()) for p in (before, after))
    print(f"{'':38}{'CPU ms/s':>17}{'Minstr/s':>17}{'wakes/s':>17}{'MB':>15}{'frames':>13}")
    for name in new:
        if name not in old:
            continue
        a, b = by_kind(old[name]), by_kind(new[name])
        for kind in ("browser", "gpu", "renderer", "all"):
            x, y = a[kind], b[kind]
            cells = "".join(f"{x[k]:9.1f} >{y[k]:6.1f}" for k in ("cpu_ms", "minstr", "wakeups"))
            frames = f"{old[name]['frames']:7} >{new[name]['frames']:4}" if kind == "browser" else ""
            print(f"{name + ' ' + kind:38}{cells}{x['footprint'] / 2**20:8.0f} >{y['footprint'] / 2**20:5.0f}{frames}")


def measure(args):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    total = 6 * (args.seconds + args.settle) + 300
    env = dict(os.environ, TANGENT_IDLE_SERVER=f"http://127.0.0.1:{server.server_port}",
               TANGENT_IDLE_SECONDS=str(args.seconds), TANGENT_IDLE_SETTLE=str(args.settle),
               TANGENT_IDLE_SLEEPERS=str(SLEEPERS), TANGENT_TRACE_PRESENT="1")
    cases, before, current = {}, None, None
    with tempfile.TemporaryDirectory(prefix="tangent-idle-") as folder:
        process = subprocess.Popen(
            [str(ROOT / "scripts/test-snapshot.sh"), args.snapshot, "tangent_browser_tests",
             "--gtest_filter=TangentIdleCostTest.MANUAL_NobodyDoesAnything", "--run-manual",
             "--test-launcher-jobs=1", "--test-launcher-retry-limit=0",
             f"--test-launcher-timeout={total * 1000}", f"--ui-test-action-max-timeout={total * 1000}",
             f"--ui-test-action-timeout={total * 1000}", f"--test-timeout={total * 1000}",
             f"--user-data-dir={folder}/data", *args.arguments],
            env=env, text=True, errors="replace", stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        log = open(args.log, "w") if args.log else None
        for text in process.stdout:
            if log:
                log.write(text)
                log.flush()
            mark = re.search(r"IdleCase (begin|end)=(\S+) pid=(\d+) asleep=(\d+) visible=(\d) hidden=(\d)", text)
            if current is not None:
                current["frames"] += "TangentFrame " in text
                current["ticks"] += "FrameVSync " in text
            if not mark:
                continue
            edge, name, pid, asleep, visible, hidden = mark.groups()
            if edge == "begin":
                before = snapshot(int(pid))
                current = {"asleep": int(asleep), "visible": int(visible), "hidden": int(hidden), "frames": 0, "ticks": 0}
            else:
                cases[name] = {**difference(before, snapshot(int(pid))), **current}
                current = None
                if args.after:
                    subprocess.run([args.after, name, pid], check=False)
                show({name: cases[name]}, args.each)
                sys.stdout.flush()
        code = process.wait()
    if args.json:
        Path(args.json).write_text(json.dumps(cases, indent=1))
    missing = [name for name in CASES if name not in cases]
    if code or missing:
        sys.exit(f"The test ended with {code}. Missing: {', '.join(missing) or 'nothing'}. Use --log to see why.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("snapshot", nargs="?")
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--settle", type=int, default=20)
    parser.add_argument("--json")
    parser.add_argument("--log")
    parser.add_argument("--each", action="store_true", help="also the busiest processes of each case")
    parser.add_argument("--after", help="a program to run at the end of each case, with its name and the browser's pid")
    parser.add_argument("--compare", nargs=2, metavar=("BEFORE", "AFTER"))
    args, args.arguments = parser.parse_known_args()
    if args.compare:
        compare(*args.compare)
    elif args.snapshot:
        measure(args)
    else:
        parser.error("name a snapshot")


if __name__ == "__main__":
    main()
