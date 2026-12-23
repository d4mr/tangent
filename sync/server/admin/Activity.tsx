import { useState, type KeyboardEvent } from "react";
import * as stylex from "@stylexjs/stylex";
import type { Hour } from "../src/summary.ts";
import { HOUR, clock, count, many, measure, size } from "./format.ts";
import { color, shadow } from "./tokens.stylex.ts";
import { type } from "./ui.tsx";

type Measure = "uploads" | "bytes";
const MEASURES: Measure[] = ["uploads", "bytes"];
const LABEL = { uploads: "Uploads", bytes: "Data" };

/** The next number that reads well at the top of the chart. */
function top(most: number, measured: Measure): number {
  const unit = measured === "bytes" ? 1024 ** Math.min(3, Math.floor(Math.log(most) / Math.log(1024))) : 1;
  const digit = 10 ** Math.floor(Math.log10(most / unit));
  return digit * unit * [1, 2, 5, 10].find((times) => digit * unit * times >= most)!;
}
const sum = (hours: Hour[]) =>
  hours.reduce((all, { uploads, bytes, records }) => ({ uploads: all.uploads + uploads, bytes: all.bytes + bytes, records: all.records + records }), { uploads: 0, bytes: 0, records: 0 });
const span = ({ hour }: Hour) => `${clock(hour)} to ${clock(hour + HOUR)}`;

/** The headline is about all 24 hours, or the hour that's pointed at. */
export function Activity({ hours }: { hours: Hour[] }) {
  const [measured, setMeasured] = useState<Measure>("uploads");
  const [on, setOn] = useState(-1);
  const [numbers, setNumbers] = useState(false);
  const chosen = hours[on];
  const { uploads, bytes, records } = chosen ?? sum(hours);
  const [figure, unit] = measured === "bytes" ? measure(bytes) : [count(uploads), uploads === 1 ? "upload" : "uploads"];
  const most = top(Math.max(1, ...hours.map((hour) => hour[measured])), measured);
  const last = hours.length - 1;
  const busy = hours.filter(({ uploads }) => uploads > 0).reverse();

  const onKeyDown = (event: KeyboardEvent) => {
    const to = { ArrowLeft: on < 0 ? last : on - 1, ArrowRight: on < 0 ? 0 : on + 1, Home: 0, End: last }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    setOn(Math.max(0, Math.min(last, to)));
  };

  return (
    <>
      <div {...stylex.props(styles.line)}>
        <h3 {...stylex.props(type.heading)}>Activity</h3>
        <div role="group" aria-label="What the chart shows" {...stylex.props(styles.switch)}>
          {MEASURES.map((name) => (
            <button key={name} type="button" aria-pressed={name === measured} onClick={() => setMeasured(name)} {...stylex.props(styles.option, name === measured && styles.chosen)}>
              {LABEL[name]}
            </button>
          ))}
        </div>
      </div>
      <p {...stylex.props(styles.figure, type.numbers)}><b {...stylex.props(type.figure)}>{figure}</b> {unit}</p>
      <p aria-live="polite" {...stylex.props(type.soft, type.numbers)}>
        {[chosen ? span(chosen) : "Last 24 hours", measured === "bytes" ? many(uploads, "upload") : size(bytes), many(records, "record")].join(" · ")}
      </p>
      <div role="img" aria-label={`${LABEL[measured]} in each of the last 24 hours. The numbers are in the table below.`} tabIndex={0}
        onPointerLeave={() => setOn(-1)} onBlur={() => setOn(-1)} onKeyDown={onKeyDown} {...stylex.props(styles.plot)}>
        <span {...stylex.props(styles.top, type.numbers)}>{measured === "bytes" ? size(most) : count(most)}</span>
        {hours.map((hour, i) => (
          <div key={hour.hour} onPointerEnter={() => setOn(i)} {...stylex.props(styles.slot)}>
            <i {...stylex.props(styles.bar, hour[measured] > 0 && styles.some, hour[measured] > 0 && styles.high(`max(4px, ${(hour[measured] / most) * 82}%)`),
              chosen && i !== on && styles.away, i === on && (hour[measured] > 0 ? styles.on : styles.onNothing))} />
          </div>
        ))}
      </div>
      <div aria-hidden {...stylex.props(styles.times, type.numbers)}>
        {[0, 6, 12, 18].map((i) => <span key={i} {...stylex.props(styles.time)}>{clock(hours[i]!.hour)}</span>)}
        <span {...stylex.props(styles.now)}>Now</span>
      </div>
      {busy.length > 0 && (
        <button type="button" aria-expanded={numbers} onClick={() => setNumbers(!numbers)} {...stylex.props(styles.more)}>{numbers ? "Hide the numbers" : "Show the numbers"}</button>
      )}
      {numbers && (
        <table {...stylex.props(styles.table, type.numbers)}>
          <thead><tr>{["Hour", "Uploads", "Data", "Records"].map((name, i) => <th key={name} scope="col" {...stylex.props(styles.cell, styles.th, i === 0 && styles.start)}>{name}</th>)}</tr></thead>
          <tbody>
            {busy.map((hour) => (
              <tr key={hour.hour}>
                {[span(hour), count(hour.uploads), size(hour.bytes), count(hour.records)].map((text, i) => <td key={i} {...stylex.props(styles.cell, styles.td, i === 0 && styles.start)}>{text}</td>)}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  );
}

const styles = stylex.create({
  line: { display: "flex", alignItems: "center", justifyContent: "space-between", minHeight: 28 },
  switch: { display: "flex", padding: 2, borderRadius: 9, backgroundColor: color.fill },
  option: {
    height: 24, paddingInline: 10, borderRadius: 7, fontSize: 12.5, fontWeight: 500, cursor: "pointer", color: { default: color.soft, ":hover": color.ink },
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink,
  },
  chosen: { color: color.ink, backgroundColor: color.raised, boxShadow: shadow.small },
  figure: { marginTop: 4 },
  plot: {
    position: "relative", display: "flex", height: 128, marginTop: 14, marginInline: -2, touchAction: "pan-y",
    borderTopWidth: 1, borderTopStyle: "solid", borderTopColor: color.line,
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink, outlineOffset: 4,
  },
  top: { position: "absolute", top: 4, right: 2, color: color.soft, fontSize: 11, pointerEvents: "none" },
  slot: { flexGrow: 1, flexBasis: 0, display: "flex", alignItems: "flex-end", paddingInline: 2 },
  bar: { width: "100%", height: 2, borderRadius: 1, backgroundColor: color.press, transition: "opacity 120ms" },
  some: { borderRadius: "4px 4px 1px 1px", backgroundColor: color.mark },
  high: (height: string) => ({ height }),
  away: { opacity: 0.32 },
  on: { backgroundColor: color.ink },
  onNothing: { backgroundColor: color.faint },
  times: { position: "relative", display: "flex", marginTop: 7, color: color.soft, fontSize: 11 },
  time: { width: "25%" },
  now: { position: "absolute", right: 0 },
  more: {
    display: "block", marginTop: 12, marginInline: -8, paddingBlock: 4, paddingInline: 8, borderRadius: 7, fontSize: 12.5, cursor: "pointer",
    color: { default: color.soft, ":hover": color.ink }, backgroundColor: { default: "transparent", ":hover": color.fill, ":active": color.press },
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink,
  },
  table: { width: "100%", marginTop: 6, borderCollapse: "collapse" },
  cell: { height: 30, padding: 0, textAlign: "right", fontWeight: 400 },
  start: { textAlign: "left" },
  th: { color: color.soft, fontSize: 12 },
  td: { borderTopWidth: 1, borderTopStyle: "solid", borderTopColor: color.line },
});
