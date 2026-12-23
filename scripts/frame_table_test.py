#!/usr/bin/env python3
"""scripts/frame-table.py counts frames that were shown, not ticks that came."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

TABLE = Path(__file__).with_name("frame-table.py")
TICK = 1 / 120
DRAWN = ("total=900 view=100 layout=100 paint=100 acquire={wait} encode=200 submit=100 gpu=2000 drawn=0.5 "
         "passes=1 chains=0 layers=0 canvas=0 draws=9 uploads=0 builds=1 memo=0 reused=60 built=12 kept=1 measures=0 shapes=0")


def log(ticks):
    """One span. Each tick: "shown", "unshown" (replaced before the glass),
    "silent" (the display reports nothing), "refused", or "late" (no tick)."""
    lines, frame, shown = ["FrameSpan begin=move page=still t=10.0"], 0, []
    for index, what in enumerate(ticks):
        at = 10 + index * TICK
        if what == "late":
            continue
        if what == "refused":
            surface = "over[refused=1 acquire=2000]"
        else:
            frame += 1
            surface = f"over[{DRAWN.format(wait=100)}]"
            glass = at + 0.012 if what == "shown" else 0
            lines.append(f"Tangent present layer=0x1 frame={frame} cpu_us=900 acquire_us=100 gpu_us=0 sent={at:.6f} shown=[]")
            shown.append(f"({frame}, {glass:.6f})")
        lines.append(f"TangentFrame win=1 t={at:.6f} work=1000 next=1 wake=0 inputs=0 input=0 input_max=0 {surface}")
    lines.append("FrameSpan end=move page=still t=20.0")
    lines.append(f"Tangent present layer=0x1 frame=9999 cpu_us=1 acquire_us=0 gpu_us=0 sent=20.0 shown=[{', '.join(shown)}]")
    return "\n".join(lines)


def count(ticks):
    with tempfile.TemporaryDirectory() as folder:
        source, out = Path(folder, "log"), Path(folder, "json")
        source.write_text(log(ticks))
        subprocess.run([sys.executable, TABLE, "--json", out, source], check=True, stdout=subprocess.DEVNULL)
        return json.loads(out.read_text())["still/move"]


class FrameTableTest(unittest.TestCase):
    def expect(self, ticks, missed, sent, **late):
        got = count(ticks)
        self.assertEqual((got["due"], got["missed"], got["sent"], got["late"]), (len(ticks) - 1, missed, sent, late))
        return got

    def test_every_frame_shown(self):
        got = self.expect(["shown"] * 10, 0, 10)
        self.assertAlmostEqual(got["to_glass"][0], 12, places=1)

    def test_a_late_tick(self):
        self.expect(["shown"] * 4 + ["late"] + ["shown"] * 4, 1, 8, clock=1)

    def test_a_tick_on_time_that_leaves_its_frame_out_is_missed(self):
        got = self.expect(["shown"] * 4 + ["refused"] * 3 + ["shown"] * 4, 3, 8, refused=3)
        self.assertEqual(got["late_ticks"], 0, "what the count before this rule saw")

    def test_a_late_tick_that_leaves_its_frame_out_misses_both(self):
        self.expect(["shown"] * 4 + ["late", "refused"] + ["shown"] * 4, 2, 8, clock=1, refused=1)

    def test_a_frame_replaced_before_the_glass_is_missed(self):
        self.expect(["shown"] * 4 + ["unshown"] + ["shown"] * 4, 1, 9, unshown=1)

    def test_a_display_that_reports_nothing_says_nothing_about_frames(self):
        got = self.expect(["silent"] * 10, 0, 10)
        self.assertIsNone(got["to_glass"])


if __name__ == "__main__":
    unittest.main()
