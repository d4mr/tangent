#!/usr/bin/env python3
"""Turn the logs of TangentFrameRateTest into one table of frames.

Usage: scripts/frame-table.py [--hz 120] [--json FILE] LOG...

The test marks each action ("FrameSpan"), the renderer writes one
"TangentFrame" line per host tick and "Tangent present" with the time a frame
reached the screen. Repeated actions and several logs are added up.

A frame is due one interval after a tick that asked for the next one. It is
missed when that tick came later than half an interval past its time, and
also when the tick came but its frame never reached the screen: a surface had
no drawable for it ("refused"), or the display replaced it before showing it
("unshown", only where the display reports times). So a tick that is on time
because it leaves its frame out gains nothing. Tables from before this rule
count late ticks only: `late_ticks` in the JSON is that number.

Own work is the tick and the input before it, without waiting for a drawable.
"Sent" is the ticks that gave the display something new, and "to glass" the
time from a tick's state to the screen.
"""
import argparse
from collections import Counter, defaultdict
import json
import re
from pathlib import Path

CAUSES = ("own", "task", "wait", "clock", "refused", "unshown")
SPAN = re.compile(r"FrameSpan (begin|end)=(\S+)(?: page=(\S+))? t=([0-9.]+)")
TASK = re.compile(r"FrameTask t=([0-9.]+) us=(\d+) from=(\S+)")
PAGE = re.compile(r"FramePage t=([0-9.]+) hidden=(\d)")
# TangentDownloadTrayTest's own marks.
TRAY = re.compile(r"TrayTrace (?:count=(\d+) moving=(\d)|(\w+))")
GAPS = re.compile(r"FramePageGaps name=(\S+) page=(\S+) (.*?)\"?$")
# Tasks that are the frames themselves: posted by the frame clock, or by the
# display link that drives it.
FRAMES = ("tangent_frame_clock", "cv_display_link")
PRESENT = re.compile(r"Tangent present layer=(\w+) frame=(\d+) .*?shown=\[(.*?)\]$")
SURFACE = re.compile(r" (under|over|card)\[(.*?)\]")


def numbers(text):
    return {k: float(v) for k, v in re.findall(r"(\w+)=(-?[0-9.]+)", text)}


def share(values, part):
    values = sorted(values)
    return values[min(len(values) - 1, int(len(values) * part))] if values else 0.0


class Row:
    def __init__(self):
        self.seen = self.due = self.missed = 0
        self.ticks = self.drawn = self.empty = 0
        self.gaps, self.own, self.gpu, self.wait = [], [], [], []
        self.input, self.view, self.layout, self.paint, self.encode = [], [], [], [], []
        self.passes = self.uploads = self.whole = self.canvas = self.builds = 0
        self.late, self.blame = Counter(), Counter()
        self.shown_gaps, self.shown_due, self.shown_missed, self.dropped = [], 0, 0, 0
        self.hidden = []
        self.sent, self.late_ticks, self.to_glass = 0, 0, []
        self.split = defaultdict(list)


def read(path, rows, pages, hz):
    span = None
    tray = ("0", "0")
    ticks, presents, receipts, tasks = [], [], {}, []
    uploads = {}
    hidden_at = None

    def close():
        # Each tick that asked for another owes one frame per interval.
        row = rows[span]
        row.seen += 1
        for a, b in zip(ticks, ticks[1:]):
            if not a["next"]:
                continue
            gap = b["t"] - a["t"]
            frames = max(1, round(gap * hz))
            row.due += frames
            row.missed += frames - 1
            row.gaps.append(gap * 1000)
            if frames > 1:
                row.late_ticks += frames - 1
                row.late[blame(a, b)] += frames - 1
            if b["refused"]:
                row.missed += 1
                row.late["refused"] += 1
        for tick in ticks:
            row.ticks += 1
            row.own.append(tick["own"] / 1000)
            row.input.append(tick["input_max"] / 1000)
            surfaces = tick["surfaces"]
            row.sent += any(frame > 0 for _, frame in tick["presents"])
            if not surfaces:
                continue
            row.wait.append(tick["wait"] / 1000)
            surfaces = {k: s for k, s in surfaces.items() if "refused" not in s}
            if not surfaces:
                continue
            drew = any(s["drawn"] > 0 for s in surfaces.values())
            row.drawn += drew
            row.empty += sum(s["drawn"] == 0 for s in surfaces.values())
            row.whole += any(s["drawn"] >= 1 for s in surfaces.values())
            total = lambda key: sum(s.get(key, 0) for s in surfaces.values())
            row.gpu.append(total("gpu") / 1000)
            for key in ("view", "layout", "paint", "encode"):
                getattr(row, key).append(total(key) / 1000)
            row.passes = max(row.passes, int(total("passes")))
            row.uploads += tick["uploads"]
            row.canvas += any(s["canvas"] for s in surfaces.values())
            row.builds += total("builds") > 0
            if drew:
                split = {"capture": tick.get("capture", 0), "build": total("view"), "layout and text": total("layout"),
                         "drawing": total("paint") + total("encode") + total("submit")}
                split["everything else"] = tick["own"] - sum(split.values())
                for part, spent in split.items():
                    row.split[part].append(spent / 1000)
                for count in ("built", "reused"):
                    row.split[count].append(total(count))
        spans.append((span, list(ticks)))

    def blame(a, b):
        limit = 1000 / hz
        if a["own"] / 1000 > limit or b["input"] / 1000 > limit:
            return "own"
        long = [(us, src) for t, us, src in tasks
                if t + us / 1e6 > a["t"] + a["work"] / 1e6 and t < b["t"]
                and not any(clock in src for clock in FRAMES)]
        if long and max(long)[0] / 1000 > limit / 3:
            us, src = max(long)
            rows[span].blame[src.split("/")[-1]] += 1
            return "task"
        if (a["wait"] + b["wait"]) / 1000 > limit / 2:
            return "wait"
        return "clock"

    spans = []
    for line in Path(path).read_text(errors="replace").splitlines():
        if match := SPAN.search(line):
            if match[1] == "begin":
                span, ticks, tasks = (match[3], match[2]), [], []
            elif span:
                close()
                span = None
        elif match := TRAY.search(line):
            if span:
                close()
            tray = (match[1], match[2]) if match[1] else tray
            action = "in" if match[1] else match[3]
            span = None if action == "end" else (
                ("still", "moving")[tray[1] == "1"], f"tray.{tray[0]}.{action}")
            ticks, tasks = [], []
        elif match := TASK.search(line):
            tasks.append((float(match[1]), int(match[2]), match[3]))
        elif match := PAGE.search(line):
            if match[2] == "1":
                hidden_at = float(match[1])
            elif hidden_at and span:
                rows[span].hidden.append((float(match[1]) - hidden_at) * 1000)
                hidden_at = None
        elif match := GAPS.search(line):
            pages[match[2], match[1]].append(numbers(match[3]))
        elif match := PRESENT.search(line):
            presents.append((match[1], int(match[2])))
            for index, when in re.findall(r"\((\d+), ([0-9.]+)\)", match[3]):
                receipts[match[1], int(index)] = float(when)
        elif "TangentFrame win=" in line:
            line = line[line.index("TangentFrame"):]
            surfaces = {m[1]: numbers(m[2]) for m in SURFACE.finditer(line)}
            tick = numbers(SURFACE.sub("", line).split(" ", 2)[2])
            tick["surfaces"], tick["presents"], presents = surfaces, presents, []
            tick["wait"] = sum(s["acquire"] for s in surfaces.values())
            tick["own"] = tick["work"] - tick["wait"] + tick["input"]
            tick["refused"] = any("refused" in s for s in surfaces.values())
            tick["uploads"] = 0
            for key, s in surfaces.items():
                if "refused" in s:
                    continue
                tick["uploads"] += max(0, s["uploads"] - uploads.get(key, s["uploads"]))
                uploads[key] = s["uploads"]
            if span:
                ticks.append(tick)

    # When frames reached the glass, where the display says so.
    for key, ticks in spans:
        row = rows[key]
        # A display that says 0 for most frames doesn't report at all.
        said = [receipts[p] for tick in ticks for p in tick["presents"] if p in receipts]
        reports = sum(t > 0 for t in said) * 2 > len(said)
        for tick in ticks if reports else ():
            times = [receipts.get(p) for p in tick["presents"]]
            if times and all(times):
                row.to_glass.append((max(times) - tick["t"]) * 1000)
        for a, b in zip(ticks, ticks[1:]):
            if reports and a["next"] and not b["refused"] and any(receipts.get(p) == 0 for p in b["presents"]):
                row.missed += 1
                row.late["unshown"] += 1
            both = []
            for tick in (a, b):
                times = [receipts.get(p) for p in tick["presents"]]
                row.dropped += tick is b and any(t == 0 for t in times)
                times = [t for t in times if t]
                both.append(max(times) if times else None)
            if a["next"] and all(both) and both[1] > both[0]:
                gap = both[1] - both[0]
                frames = max(1, round(gap * hz))
                row.shown_due += frames
                row.shown_missed += frames - 1
                row.shown_gaps.append(gap * 1000)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+")
    parser.add_argument("--hz", type=float, default=120)
    parser.add_argument("--json")
    parser.add_argument("--split", action="store_true", help="also what the own CPU time of each drawn frame went into")
    args = parser.parse_args()
    rows, pages = defaultdict(Row), defaultdict(list)
    for path in args.logs:
        read(path, rows, pages, args.hz)
    print("| page | action | frames due | missed | of these: own/task/wait/clock/refused/unshown | sent | to glass p50 / p99 | tick interval p50 / p95 / max | "
          "on glass: due / missed / dropped / max | own CPU p50 / p99 / max | drawable wait p99 / max | GPU p50 / p99 | "
          "passes | whole-frame draws | uploads | layouts | empty presents |")
    print("|" + "---|" * 17)
    out = {}
    for (page, name), r in rows.items():
        late = "/".join(str(r.late[k]) for k in CAUSES)
        glass = (f"{r.shown_due} / {r.shown_missed} / {r.dropped} / {max(r.shown_gaps):.1f}"
                 if r.shown_gaps else "-")
        to_glass = f"{share(r.to_glass, .5):.1f} / {share(r.to_glass, .99):.1f}" if r.to_glass else "-"
        print(f"| {page} | {name} | {r.due} | {r.missed} | {late} | {r.sent} | {to_glass} | "
              f"{share(r.gaps, .5):.1f} / {share(r.gaps, .95):.1f} / {max(r.gaps, default=0):.1f} | {glass} | "
              f"{share(r.own, .5):.1f} / {share(r.own, .99):.1f} / {max(r.own, default=0):.1f} | "
              f"{share(r.wait, .99):.1f} / {max(r.wait, default=0):.1f} | "
              f"{share(r.gpu, .5):.1f} / {share(r.gpu, .99):.1f} | {r.passes} | {r.whole}/{r.drawn} | {r.uploads} | "
              f"{r.builds} | {r.empty} |")
        out[f"{page}/{name}"] = {
            "due": r.due, "missed": r.missed, "late_ticks": r.late_ticks, "sent": r.sent,
            "to_glass": [share(r.to_glass, part) for part in (.5, .99)] if r.to_glass else None, "late": dict(r.late), "tasks": dict(r.blame.most_common(6)),
            "p99": {k: share(getattr(r, k), .99) for k in
                    ("own", "input", "view", "layout", "paint", "encode", "wait", "gpu")},
            "split": {k: [share(v, .5), share(v, .99)] for k, v in r.split.items()},
            "drawn": r.drawn, "canvas": r.canvas, "hidden_ms": r.hidden,
        }
    if args.split:
        parts = ("capture", "build", "layout and text", "drawing", "everything else")
        print("\nOwn CPU time of the frames that drew, ms, p50 / p99, and elements built and remembered views used again:\n")
        print("| page | action | drawn | own | " + " | ".join(parts) + " | built | reused |")
        print("|" + "---|" * 11)
        for (page, name), r in rows.items():
            if r.drawn:
                whole = [sum(one) for one in zip(*(r.split[part] for part in parts))]
                both = lambda values, form: f"{share(values, .5):{form}} / {share(values, .99):{form}}"
                print(f"| {page} | {name} | {r.drawn} | {both(whole, '.2f')} | "
                      + " | ".join(both(r.split[part], ".2f") for part in parts)
                      + f" | {both(r.split['built'], '.0f')} | {both(r.split['reused'], '.0f')} |")
    print("\nRest: a `rest.` row counts frames while nothing moves; `whole-frame draws` there should read 0/0.\n")
    for (page, name), values in pages.items():
        print(f"page {page} {name}: " + "; ".join(
            " ".join(f"{k}={v:g}" for k, v in one.items()) for one in values))
    for key, value in out.items():
        if value["tasks"] or value["hidden_ms"]:
            print(key, "tasks", value["tasks"], "page hidden ms", [round(h) for h in value["hidden_ms"]])
    if args.json:
        Path(args.json).write_text(json.dumps(out, indent=1))


if __name__ == "__main__":
    main()
