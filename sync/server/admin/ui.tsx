import { useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import * as stylex from "@stylexjs/stylex";
import { Check, Copy, type LucideIcon } from "lucide-react";
import { DAY, ago, date } from "./format.ts";
import { color, font, motion, shadow } from "./tokens.stylex.ts";

const HOVER = ":hover:not(:disabled)";
const ACTIVE = ":active:not(:disabled)";

type Pressable = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "style" | "className">;

export function IconButton({ icon: Icon, label, small, ...rest }: Pressable & { icon: LucideIcon; label: string; small?: boolean }) {
  return (
    <button type="button" aria-label={label} title={label} {...rest} {...stylex.props(styles.pressable, styles.icon, small && styles.iconSmall)}>
      <Icon size={small ? 14 : 16} strokeWidth={1.9} aria-hidden />
    </button>
  );
}

export function Button({ primary, children, ...rest }: Pressable & { primary?: boolean }) {
  return <button type="button" {...rest} {...stylex.props(styles.pressable, styles.button, primary && styles.primary)}>{children}</button>;
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState(false);
  const copy = async () => {
    await navigator.clipboard.writeText(text);
    setDone(true);
    setTimeout(() => setDone(false), 1200);
  };
  return <IconButton small icon={done ? Check : Copy} label={done ? "Copied" : label} onClick={copy} />;
}

/** The first letter of an address. */
export const Face = ({ email, large }: { email: string; large?: boolean }) =>
  <span aria-hidden {...stylex.props(styles.face, large && styles.faceLarge)}>{[...email][0]}</span>;

/** When it was last used, with a dot that is green for the last 24 hours, amber for the last 7 days and grey before that. `full` says what it is, where no column does. */
export const LastUsed = ({ time, now, full }: { time: number; now: number; full?: boolean }) => (
  <span title={date(time)} {...stylex.props(styles.used)}>
    <i {...stylex.props(styles.dot, now - time < 7 * DAY && styles.week, now - time < DAY && styles.today)} />{full ? `Last used ${ago(time, now).replace("Just", "just")}` : ago(time, now)}
  </span>
);

export type Level = "fine" | "over" | "full";
export const levelOf = (bytes: number, limit: number): Level => (bytes / limit > 0.9 ? "full" : bytes / limit > 0.5 ? "over" : "fine");

export const Meter = ({ bytes, limit, large }: { bytes: number; limit: number; large?: boolean }) => (
  <span {...stylex.props(styles.meter, large && styles.meterLarge)}>
    {bytes > 0 && <i {...stylex.props(styles.meterFill, styles[levelOf(bytes, limit)], styles.wide(`${Math.min(100, (bytes / limit) * 100)}%`))} />}
  </span>
);

/** Where something will be once it's loaded. */
export const Bone = ({ width = "100%", height = 10 }: { width?: number | string; height?: number }) => <span {...stylex.props(styles.bone, styles.box(width, height))} />;

export const Note = ({ title, children }: { title: string; children: ReactNode }) => (
  <div {...stylex.props(styles.note)}><p {...stylex.props(styles.noteTitle)}>{title}</p><p>{children}</p></div>
);

const breathe = stylex.keyframes({ "50%": { opacity: 0.4 } });

const styles = stylex.create({
  pressable: {
    cursor: { default: "pointer", ":disabled": "default" },
    opacity: { default: 1, ":disabled": 0.35 },
    transition: motion.press,
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink, outlineOffset: 1,
  },
  icon: {
    display: "grid", placeItems: "center", flexShrink: 0, width: 32, height: 32, borderRadius: 9,
    color: { default: color.soft, [HOVER]: color.ink },
    backgroundColor: { default: "transparent", [HOVER]: color.fill, [ACTIVE]: color.press },
    transform: { default: null, [ACTIVE]: "scale(0.94)" },
  },
  iconSmall: { width: 28, height: 28, borderRadius: 8 },
  button: {
    height: 34, paddingInline: 14, borderRadius: 10, fontWeight: 500, whiteSpace: "nowrap", color: color.ink,
    backgroundColor: { default: color.fill, [HOVER]: color.press },
    transform: { default: null, [ACTIVE]: "scale(0.97)" },
  },
  primary: { color: color.plane, backgroundColor: { default: color.ink, [HOVER]: color.mark } },
  face: {
    display: "grid", placeItems: "center", flexShrink: 0, width: 32, height: 32, borderRadius: "50%", color: color.soft, backgroundColor: color.fill,
    boxShadow: `inset 0 0 0 1px ${color.line}`, fontSize: 13, fontWeight: 600, textTransform: "uppercase",
  },
  faceLarge: { width: 48, height: 48, fontSize: 19 },
  used: { display: "inline-grid", gridTemplateColumns: "6px auto", alignItems: "center", columnGap: 8 },
  dot: { width: 6, height: 6, borderRadius: "50%", boxShadow: `inset 0 0 0 1.5px ${color.faint}` },
  week: { backgroundColor: color.week, boxShadow: "none" },
  today: { backgroundColor: color.today, boxShadow: "none" },
  meter: { display: "block", height: 4, borderRadius: 4, overflow: "hidden", backgroundColor: color.press },
  meterLarge: { height: 8 },
  meterFill: { display: "block", height: "100%", minWidth: 3, borderRadius: 4 },
  fine: { backgroundColor: color.mark },
  over: { backgroundColor: color.over },
  full: { backgroundColor: color.full },
  wide: (width: string) => ({ width }),
  bone: { display: "block", borderRadius: 6, backgroundColor: color.fill, animationName: breathe, animationDuration: "1.6s", animationIterationCount: "infinite", animationTimingFunction: "ease-in-out" },
  box: (width: number | string, height: number) => ({ width, height }),
  note: { paddingBlock: 72, paddingInline: 24, textAlign: "center", color: color.soft, fontFamily: font.text, textWrap: "pretty" },
  noteTitle: { marginBottom: 3, color: color.ink, fontSize: 15, fontWeight: 600, letterSpacing: "-0.012em" },
});

/** Words that several places share. */
export const type = stylex.create({
  soft: { color: color.soft },
  numbers: { fontVariantNumeric: "tabular-nums" },
  heading: { fontSize: 13, fontWeight: 600, letterSpacing: "-0.008em" },
  figure: { fontVariantNumeric: "normal", fontSize: 27, fontWeight: 600, letterSpacing: "-0.035em", lineHeight: 1.2 },
  title: { fontSize: 17, fontWeight: 600, letterSpacing: "-0.018em", lineHeight: 1.3 },
  over: { color: color.over, fontWeight: 500 },
  full: { color: color.full, fontWeight: 500 },
  fine: { color: color.soft },
  card: { backgroundColor: color.surface, boxShadow: shadow.card },
});
