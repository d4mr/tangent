import * as stylex from "@stylexjs/stylex";
import { ArrowDown, ArrowUp } from "lucide-react";
import type { ReactNode } from "react";
import type { Column, Summary } from "../src/summary.ts";
import type { List, View } from "./api.ts";
import { ago, count, date, percent, size } from "./format.ts";
import { color, motion } from "./tokens.stylex.ts";
import { Bone, Face, LastUsed, Meter, levelOf, type } from "./ui.tsx";

const COLUMNS: [Column, string][] = [
  ["email", "Email"], ["active", "Last used"], ["uploaded", "Last upload"], ["uploads", "Uploads"], ["devices", "Devices"], ["created", "Joined"], ["storage", "Storage"],
];

export const accountButton = (id: string) => document.querySelector<HTMLElement>(`[data-account="${CSS.escape(id)}"]`);

const Time = ({ time, now }: { time: number | null; now: number }) =>
  time === null ? <span {...stylex.props(type.soft)}>Never</span> : <span title={date(time)}>{ago(time, now)}</span>;

function Row({ account, list, open, onOpen }: { account: Summary; list: List; open: boolean; onOpen: (id: string) => void }) {
  const { accountId, email, storeBytes } = account;
  const { now, storeLimitBytes: limit } = list;
  const at = email.lastIndexOf("@");
  const cells: Record<Exclude<Column, "email">, ReactNode> = {
    active: <LastUsed time={account.lastActiveAt} now={now} />,
    uploaded: <Time time={account.lastUploadAt} now={now} />,
    uploads: count(account.uploadCount),
    devices: count(account.deviceCount),
    created: <Time time={account.createdAt} now={now} />,
    storage: (
      <span {...stylex.props(styles.storage)}>
        <span {...stylex.props(styles.meter)}><Meter bytes={storeBytes} limit={limit} /></span>
        <span {...stylex.props(styles.size)}>{size(storeBytes)}</span>
        <span {...stylex.props(styles.share, type[levelOf(storeBytes, limit)])}>{percent(storeBytes, limit)}</span>
      </span>
    ),
  };
  return (
    <div role="row" onClick={() => onOpen(accountId)} {...stylex.props(styles.row, styles.press, open && styles.open)}>
      <div role="cell" {...stylex.props(styles.cell, styles.first)}>
        <button type="button" data-account={accountId} title={email} aria-expanded={open} {...stylex.props(styles.who)}>
          <Face email={email} />
          <span {...stylex.props(styles.address)}>{email.slice(0, at)}<span {...stylex.props(styles.domain)}>{email.slice(at)}</span></span>
        </button>
      </div>
      {COLUMNS.slice(1).map(([name]) => <div key={name} role="cell" {...stylex.props(styles.cell, columns[name])}>{cells[name as Exclude<Column, "email">]}</div>)}
    </div>
  );
}

const Waiting = () => Array.from({ length: 9 }, (_, i) => (
  <div key={i} aria-hidden {...stylex.props(styles.row)}>
    <div {...stylex.props(styles.cell, styles.first, styles.who)}><Face email=" " /><Bone width={150 + ((i * 53) % 90)} /></div>
    {COLUMNS.slice(1).map(([name]) => <div key={name} {...stylex.props(styles.cell, columns[name])}><Bone width={name === "storage" ? 120 : 46} /></div>)}
  </div>
));

export function Accounts({ list, view, busy, open, onSort, onOpen }: {
  list: List | null; view: View; busy: boolean; open: string; onSort: (column: Column) => void; onOpen: (id: string) => void;
}) {
  const Arrow = view.order === "desc" ? ArrowDown : ArrowUp;
  return (
    <div {...stylex.props(styles.container)}>
      <div role="table" aria-label="Accounts" aria-busy={busy} {...stylex.props(styles.table)}>
        <div role="row" {...stylex.props(styles.head)}>
          {COLUMNS.map(([name, label], i) => {
            const on = view.sort === name;
            return (
              <div key={name} role="columnheader" aria-sort={on ? (view.order === "desc" ? "descending" : "ascending") : undefined}
                {...stylex.props(styles.cell, i === 0 && styles.first, columns[name], name === "active" && styles.pastDot)}>
                <button type="button" onClick={() => onSort(name)} {...stylex.props(styles.sort, on && styles.sorted)}>
                  {label}{on && <Arrow size={12} strokeWidth={2.4} aria-hidden />}
                </button>
              </div>
            );
          })}
        </div>
        {list ? list.accounts.map((account) => <Row key={account.accountId} account={account} list={list} open={account.accountId === open} onOpen={onOpen} />) : <Waiting />}
      </div>
    </div>
  );
}

const narrow = (width: number) => `@container (max-width: ${width}px)` as const;
const styles = stylex.create({
  container: { containerType: "inline-size", marginInline: -12 },
  table: { display: "grid", gridTemplateColumns: "minmax(0, 1fr) repeat(6, max-content)" },
  head: {
    gridColumn: "1 / -1", display: "grid", gridTemplateColumns: "subgrid", alignItems: "center", height: 36, marginBottom: 4,
    borderBottomWidth: 1, borderBottomStyle: "solid", borderBottomColor: color.line,
  },
  row: { gridColumn: "1 / -1", display: "grid", gridTemplateColumns: "subgrid", alignItems: "center", height: 52, borderRadius: 12 },
  press: { cursor: "pointer", backgroundColor: { default: "transparent", ":hover": color.fill, ":active": color.press } },
  open: { backgroundColor: { default: color.press, ":hover": color.press } },
  cell: { paddingInline: 12, textAlign: "right", whiteSpace: "nowrap", fontVariantNumeric: "tabular-nums", display: "flex", justifyContent: "flex-end", minWidth: 0 },
  first: { justifyContent: "flex-start" },
  /** Over the times, and not over the dots beside them. */
  pastDot: { paddingLeft: 26 },
  sort: {
    display: "inline-flex", alignItems: "center", gap: 3, height: 26, marginInline: -7, paddingInline: 7, borderRadius: 7, fontSize: 12.5, cursor: "pointer",
    color: { default: color.soft, ":hover": color.ink }, backgroundColor: { default: "transparent", ":hover": color.fill, ":active": color.press }, transition: motion.press,
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink,
  },
  sorted: { color: color.ink, fontWeight: 500 },
  who: {
    display: "flex", alignItems: "center", gap: 12, minWidth: 0, maxWidth: "100%", cursor: "pointer", borderRadius: 8,
    outlineStyle: { default: "none", ":focus-visible": "solid" }, outlineWidth: 2, outlineColor: color.ink, outlineOffset: 3,
  },
  address: { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", fontSize: 14, fontWeight: 500 },
  domain: { color: color.soft, fontWeight: 400 },
  storage: { display: "grid", gridTemplateColumns: { default: "56px 62px 36px", [narrow(520)]: "auto" }, alignItems: "center", columnGap: 10 },
  meter: { display: { default: "block", [narrow(520)]: "none" } },
  size: { textAlign: "right" },
  share: { textAlign: "right", display: { default: "block", [narrow(520)]: "none" } },
});

/** Times start at the left and numbers end at the right, so both line up. Widths that hold while the list loads and when the order changes. Some columns go when there's no room: the open account shows all of it. */
const columns = stylex.create({
  email: {},
  active: { minWidth: 118, justifyContent: "flex-start" },
  uploaded: { minWidth: 112, justifyContent: "flex-start", display: { default: "flex", [narrow(900)]: "none" } },
  uploads: { minWidth: 84, display: { default: "flex", [narrow(660)]: "none" } },
  devices: { minWidth: 84, display: { default: "flex", [narrow(660)]: "none" } },
  created: { minWidth: 104, paddingLeft: 24, justifyContent: "flex-start", display: { default: "flex", [narrow(790)]: "none" } },
  storage: { minWidth: { default: 198, [narrow(520)]: 92 } },
});
