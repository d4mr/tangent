import type { ReactNode } from "react";
import * as stylex from "@stylexjs/stylex";
import { Laptop } from "lucide-react";
import { Activity } from "./Activity.tsx";
import type { Problem, Shown } from "./api.ts";
import { ago, count, date, day, measure, percent, size } from "./format.ts";
import { color, font } from "./tokens.stylex.ts";
import { Bone, CopyButton, Face, LastUsed, Meter, Note, levelOf, type } from "./ui.tsx";

const LEVEL = { fine: "", over: ", over half", full: ", nearly full" };

const Fact = ({ name, title, children }: { name: string; title?: string; children: ReactNode }) => (
  <div {...stylex.props(styles.fact)}><dt {...stylex.props(type.soft, styles.small)}>{name}</dt><dd title={title} {...stylex.props(styles.value, type.numbers)}>{children}</dd></div>
);

type Device = NonNullable<Shown["devices"]>[number];
/** Signed in first, and the newest of each first. */
const newest = (a: Device, b: Device) => Number(a.out !== null) - Number(b.out !== null) || (b.out ?? b.first) - (a.out ?? a.first);

export function Account({ account, problem }: { account: Shown | undefined; problem: Problem | undefined }) {
  if (problem?.gone) return <Note title="This account is gone">It was erased, and isn't in the list any more.</Note>;
  if (problem && !account?.hours) return <Note title="This account can't be shown">{problem.message}</Note>;
  if (!account) return <div {...stylex.props(styles.body)}><Bone height={48} /><div {...stylex.props(styles.section)}><Bone height={420} /></div></div>;
  const { email, now, hours, devices, storeBytes, storeLimitBytes: limit } = account;
  const [stored, unit] = measure(storeBytes);
  const level = levelOf(storeBytes, limit);
  return (
    <div {...stylex.props(styles.body)}>
      <div {...stylex.props(styles.top)}>
        <Face email={email} large />
        <div {...stylex.props(styles.fit)}>
          <h2 {...stylex.props(type.title, styles.wrap)}>{email}</h2>
          <span {...stylex.props(type.soft)}><LastUsed time={account.lastActiveAt} now={now} full /></span>
        </div>
      </div>
      {problem && <p {...stylex.props(type.over, styles.problem)}>This may be out of date. {problem.message}</p>}
      <dl {...stylex.props(styles.facts)}>
        <Fact name="Last upload" title={account.lastUploadAt === null ? undefined : date(account.lastUploadAt)}>{account.lastUploadAt === null ? "Never" : ago(account.lastUploadAt, now)}</Fact>
        <Fact name="Uploads">{count(account.uploadCount)}</Fact>
        <Fact name="Joined" title={date(account.createdAt)}>{day(account.createdAt)}</Fact>
        <Fact name="Devices">{count(account.deviceCount)}</Fact>
      </dl>
      <section {...stylex.props(styles.section)}>
        <h3 {...stylex.props(type.heading)}>Storage</h3>
        <p {...stylex.props(styles.figure, type.numbers)}>
          <span><b {...stylex.props(type.figure)}>{stored}</b> {unit} <span {...stylex.props(type.soft)}>of {size(limit)}</span></span>
          <span {...stylex.props(type[level])}>{percent(storeBytes, limit)}{LEVEL[level]}</span>
        </p>
        <Meter bytes={storeBytes} limit={limit} large />
      </section>
      <section {...stylex.props(styles.section)}>{hours ? <Activity hours={hours} /> : <><h3 {...stylex.props(type.heading, styles.gap)}>Activity</h3><Bone height={216} /></>}</section>
      <section {...stylex.props(styles.section)}>
        <h3 {...stylex.props(type.heading, styles.gap)}>Devices</h3>
        {!devices ? <Bone height={96} /> : devices.length === 0 ? <p {...stylex.props(type.soft)}>No device is signed in.</p> : (
          <ul {...stylex.props(styles.devices)}>
            {devices.toSorted(newest).map((device, i) => (
              <li key={i} {...stylex.props(styles.device, i > 0 && styles.later)}>
                <Laptop size={18} strokeWidth={1.6} aria-hidden {...stylex.props(styles.laptop, device.out !== null && styles.gone)} />
                <div {...stylex.props(styles.fit)}>
                  <p {...stylex.props(styles.wrap, device.out !== null && type.soft)}>{device.name}</p>
                  <p title={date(device.out ?? device.first)} {...stylex.props(type.soft, styles.small)}>{device.out === null ? `Since ${day(device.first)}` : `Signed out ${day(device.out)}`}</p>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
      <div {...stylex.props(styles.id)}>Account ID<code {...stylex.props(styles.code)}>{account.accountId}</code><CopyButton text={account.accountId} label="Copy the account ID" /></div>
    </div>
  );
}

const styles = stylex.create({
  body: { paddingTop: 4, paddingBottom: 40, paddingInline: { default: 28, "@media (max-width: 760px)": 20 } },
  top: { display: "flex", alignItems: "center", gap: 14 },
  fit: { minWidth: 0 },
  wrap: { overflowWrap: "anywhere" },
  problem: { marginTop: 18 },
  facts: {
    display: "grid", gridTemplateColumns: "1fr 1fr", gap: 1, marginTop: 24, borderRadius: 14, overflow: "hidden", backgroundColor: color.line,
    borderWidth: 1, borderStyle: "solid", borderColor: color.line, backgroundClip: "padding-box",
  },
  fact: { minWidth: 0, paddingBlock: 12, paddingInline: 16, backgroundColor: color.surface },
  small: { fontSize: 12.5 },
  value: { marginTop: 1, fontSize: 15, fontWeight: 500, letterSpacing: "-0.012em" },
  section: { marginTop: 32 },
  gap: { marginBottom: 8 },
  figure: { display: "flex", alignItems: "baseline", justifyContent: "space-between", marginTop: 2, marginBottom: 10 },
  devices: { listStyle: "none" },
  device: { display: "flex", alignItems: "center", gap: 14, paddingBlock: 10 },
  later: { borderTopWidth: 1, borderTopStyle: "solid", borderTopColor: color.line },
  laptop: { flexShrink: 0, color: color.soft },
  gone: { color: color.faint },
  id: {
    display: "flex", alignItems: "center", gap: 6, marginTop: 32, paddingTop: 12, borderTopWidth: 1, borderTopStyle: "solid", borderTopColor: color.line,
    color: color.soft, fontSize: 12.5,
  },
  code: { flexGrow: 1, textAlign: "right", fontFamily: font.mono, fontSize: 12, overflowWrap: "anywhere", userSelect: "all" },
});
