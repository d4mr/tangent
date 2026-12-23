import { useCallback, useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import * as stylex from "@stylexjs/stylex";
import { ChevronDown, ChevronUp, Plus, RotateCw, Search, X } from "lucide-react";
import type { Column } from "../src/summary.ts";
import { Account } from "./Account.tsx";
import { Accounts, accountButton } from "./Accounts.tsx";
import { Adding } from "./Adding.tsx";
import { Problem, getAccount, getList, type List, type Shown, type View } from "./api.ts";
import { clock, count, measure, percent } from "./format.ts";
import { color, font, motion, shadow } from "./tokens.stylex.ts";
import { Button, IconButton, Note, type } from "./ui.tsx";

/** The address says which account is open, so that Back closes it and a reload keeps it. */
function useOpen(): [string, (id: string, replace?: boolean) => void] {
  const read = () => location.hash.slice(1);
  const [open, setOpen] = useState(read);
  useEffect(() => {
    const follow = () => setOpen(read());
    addEventListener("popstate", follow);
    return () => removeEventListener("popstate", follow);
  }, []);
  const go = useCallback((id: string, replace = false) => {
    history[replace ? "replaceState" : "pushState"](null, "", id ? `#${id}` : location.pathname);
    setOpen(id);
  }, []);
  return [open, go];
}

function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const media = matchMedia(query);
    const follow = () => setMatches(media.matches);
    media.addEventListener("change", follow);
    return () => media.removeEventListener("change", follow);
  }, [query]);
  return matches;
}

const Total = ({ name, unit, children }: { name: string; unit?: string; children: ReactNode }) => (
  <div {...stylex.props(styles.total)}>
    <dt {...stylex.props(styles.totalName)}>{name}</dt>
    <dd {...stylex.props(type.figure)}>{children}{unit && <small {...stylex.props(styles.unit)}>{unit}</small>}</dd>
  </div>
);

export function App() {
  const [view, setView] = useState<View>({ search: "", sort: "active", order: "desc" });
  const [typed, setTyped] = useState("");
  const [list, setList] = useState<List | null>(null);
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);
  const [adding, setAdding] = useState(false);
  const [open, go] = useOpen();
  /** What accounts said about themselves, so that going back to one shows it at once. */
  const [details, setDetails] = useState<Record<string, { account?: Shown; problem?: Problem }>>({});
  const [round, setRound] = useState(0);
  const covering = useMedia("(max-width: 1079px)");
  const search = useRef<HTMLInputElement>(null);
  const panel = useRef<HTMLElement>(null);
  const turn = useRef(0);

  const load = useCallback(async (view: View, from = 0) => {
    const own = ++turn.current;
    setBusy(true);
    try {
      const next = await getList(view, from);
      if (own !== turn.current) return;
      setList((list) => (from > 0 && list ? { ...next, accounts: [...list.accounts, ...next.accounts] } : next));
      setProblem("");
    } catch (error) {
      if (own === turn.current) setProblem((error as Error).message);
    } finally {
      if (own === turn.current) setBusy(false);
    }
  }, []);
  useEffect(() => void load(view), [load, view, round]);
  useEffect(() => {
    const timer = setTimeout(() => setView((view) => (view.search === typed.trim() ? view : { ...view, search: typed.trim() })), 180);
    return () => clearTimeout(timer);
  }, [typed]);

  const ask = useEffectEvent(async (id: string) => {
    try {
      const account = await getAccount(id);
      setDetails((details) => ({ ...details, [id]: { account } }));
      // Asking the account brought its row up to date too.
      const { hours: _, devices: __, ...summary } = account;
      setList((list) => list && { ...list, accounts: list.accounts.map((each) => (each.accountId === id ? summary : each)) });
    } catch (error) {
      setDetails((details) => ({ ...details, [id]: { ...details[id], problem: error as Problem } }));
      if ((error as Problem).gone) void load(view);
    }
  });
  useEffect(() => {
    panel.current!.scrollTop = 0;
    if (open) void ask(open);
  }, [open, round]);

  // It covers the list then, so whoever uses the keyboard goes there too.
  useEffect(() => { if (open && covering) panel.current!.focus(); }, [open, covering]);

  const accounts = list?.accounts ?? [];
  const at = accounts.findIndex(({ accountId }) => accountId === open);
  const listed = accounts[at];
  const { account = listed && { ...listed, storeLimitBytes: list!.storeLimitBytes, now: list!.now }, problem: trouble } = details[open] ?? {};

  const close = () => {
    go("");
    requestAnimationFrame(() => accountButton(open)?.focus({ preventScroll: true }));
  };
  const step = (by: number) => {
    const next = at < 0 ? undefined : accounts[at + by]?.accountId;
    if (!next) return;
    go(next, true);
    accountButton(next)?.scrollIntoView({ block: "nearest" });
  };
  const sort = (column: Column) => {
    const order = view.sort === column ? (view.order === "desc" ? "asc" : "desc") : column === "email" ? "asc" : "desc";
    setView({ ...view, sort: column, order });
  };

  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey || adding) return;
    const target = event.target as HTMLElement;
    const searching = target === search.current;
    if (event.key === "/" && !searching && !(open && covering)) {
      event.preventDefault();
      search.current!.select();
    } else if (event.key === "Escape") {
      if (searching && typed) setTyped("");
      else if (searching) search.current!.blur();
      else if (open) close();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const by = event.key === "ArrowDown" ? 1 : -1;
      const focused = accounts.findIndex(({ accountId }) => accountId === target.dataset?.account);
      if (!open && !searching && focused < 0) return;
      event.preventDefault();
      if (open) step(by);
      else accountButton(accounts[Math.max(0, Math.min(accounts.length - 1, focused + by))]?.accountId ?? "")?.focus();
    }
  });
  useEffect(() => {
    addEventListener("keydown", onKey);
    return () => removeEventListener("keydown", onKey);
  }, []);

  const totals = list?.totals;
  const [stored, unit] = measure(totals?.storeBytes ?? 0);
  return (
    <div {...stylex.props(styles.stage, open !== "" && !covering && styles.beside)}>
      <main inert={open !== "" && covering} {...stylex.props(styles.main)}>
        <header {...stylex.props(styles.header)}>
          <h1 {...stylex.props(styles.h1)}>Accounts</h1>
          <span role="status" {...stylex.props(type.soft, type.numbers, styles.updated)}>{list && `Updated ${clock(list.now)}`}</span>
          <IconButton icon={RotateCw} label="Refresh" disabled={busy} onClick={() => setRound(round + 1)} />
          <IconButton icon={Plus} label="Add accounts" onClick={() => setAdding(true)} />
        </header>
        {problem && (
          <div role="alert" {...stylex.props(type.card, styles.problem)}>
            <p {...stylex.props(styles.grow)}>{problem}</p>
            <Button onClick={() => setRound(round + 1)}>Try again</Button>
          </div>
        )}
        <dl {...stylex.props(type.card, styles.totals)}>
          <Total name="Accounts">{totals ? count(totals.accounts) : "–"}</Total>
          <Total name="Active in 24 hours" unit={totals && percent(totals.activeDay, totals.accounts)}>{totals ? count(totals.activeDay) : "–"}</Total>
          <Total name="Active in 7 days" unit={totals && percent(totals.activeWeek, totals.accounts)}>{totals ? count(totals.activeWeek) : "–"}</Total>
          <Total name="Storage used" unit={totals && unit}>{totals ? stored : "–"}</Total>
          <Total name="Over half full">{totals ? count(totals.overHalf) : "–"}</Total>
        </dl>
        <div {...stylex.props(styles.tools)}>
          <div {...stylex.props(styles.search)}>
            <Search size={15} strokeWidth={2} aria-hidden {...stylex.props(styles.glass)} />
            <input ref={search} type="text" value={typed} onChange={(event) => setTyped(event.target.value)} placeholder="Search by email" aria-label="Search by email"
              autoComplete="off" spellCheck={false} {...stylex.props(styles.input)} />
            {typed ? <span {...stylex.props(styles.clear)}><IconButton small icon={X} label="Clear the search" onClick={() => { setTyped(""); search.current!.focus(); }} /></span>
              : <kbd aria-hidden {...stylex.props(styles.key)}>/</kbd>}
          </div>
          <span role="status" {...stylex.props(type.soft, type.numbers, styles.matching)}>{list && view.search && list.matching > 0 && `${count(list.matching)} found`}</span>
        </div>
        {(list || !problem) && <Accounts list={list} view={view} busy={busy} open={open} onSort={sort} onOpen={(id) => (id === open ? close() : go(id))} />}
        {list?.accounts.length === 0 && (view.search ? <Note title="No matches">No account's email has “{view.search}” in it.</Note>
          : <Note title="No accounts yet">They show up here once they're used.</Note>)}
        {list && list.accounts.length < list.matching && <div {...stylex.props(styles.more)}><Button disabled={busy} onClick={() => load(view, list.accounts.length)}>Show more</Button></div>}
      </main>
      <aside ref={panel} tabIndex={-1} aria-label="Account" inert={open === ""} {...stylex.props(styles.panel, covering && styles.floating, open !== "" && styles.shown)}>
        <div {...stylex.props(styles.bar)}>
          <IconButton icon={ChevronUp} label="Previous account" disabled={at <= 0} onClick={() => step(-1)} />
          <IconButton icon={ChevronDown} label="Next account" disabled={at < 0 || at === accounts.length - 1} onClick={() => step(1)} />
          <span {...stylex.props(styles.grow)} />
          <IconButton icon={X} label="Close" onClick={close} />
        </div>
        {open && <Account key={open} account={account} problem={trouble} />}
      </aside>
      {adding && <Adding onClose={() => setAdding(false)} onAdded={() => setRound((round) => round + 1)} />}
    </div>
  );
}

const PANEL = 440;
const SMALL = "@media (max-width: 760px)";
const styles = stylex.create({
  stage: {
    minHeight: "100dvh", color: color.ink, backgroundColor: color.plane, fontFamily: font.text, fontSize: 13.5, lineHeight: 1.45, letterSpacing: "-0.005em",
    transitionProperty: "padding-right", transitionDuration: "280ms", transitionTimingFunction: "cubic-bezier(0.32, 0.72, 0, 1)",
  },
  beside: { paddingRight: PANEL },
  main: { maxWidth: 1180, marginInline: "auto", paddingTop: { default: 44, [SMALL]: 24 }, paddingBottom: 96, paddingInline: { default: 36, [SMALL]: 20 } },
  grow: { flexGrow: 1 },
  header: { display: "flex", alignItems: "center", gap: 2, marginBottom: 24 },
  h1: { flexGrow: 1, fontSize: 25, fontWeight: 600, letterSpacing: "-0.028em", lineHeight: 1.2 },
  updated: { marginRight: 8, fontSize: 12.5 },
  problem: { display: "flex", alignItems: "center", gap: 14, marginBottom: 16, paddingBlock: 10, paddingLeft: 18, paddingRight: 10, borderRadius: 14 },
  totals: {
    display: "grid", gridTemplateColumns: { default: "repeat(5, 1fr)", [SMALL]: "1fr 1fr" }, gap: 1, marginBottom: 32, borderRadius: 16, overflow: "hidden",
    backgroundColor: color.line,
  },
  total: { minWidth: 0, paddingTop: 16, paddingBottom: 15, paddingInline: 20, backgroundColor: color.surface, gridColumn: { default: null, [SMALL]: { default: null, ":first-child": "1 / -1" } } },
  totalName: { marginBottom: 4, color: color.soft, fontSize: 12.5, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" },
  unit: { marginLeft: 6, color: color.soft, fontSize: 13, fontWeight: 400, letterSpacing: "-0.005em" },
  tools: { display: "flex", alignItems: "center", gap: 14, marginBottom: 10 },
  search: { position: "relative", display: "flex", alignItems: "center", flexGrow: { default: 0, [SMALL]: 1 }, width: { default: 300, [SMALL]: "auto" } },
  matching: { display: { default: null, ":empty": "none" } },
  glass: { position: "absolute", left: 11, color: color.soft, pointerEvents: "none" },
  input: {
    width: "100%", height: 36, paddingLeft: 34, paddingRight: 36, borderWidth: 0, borderRadius: 10, outlineStyle: "none",
    backgroundColor: { default: color.fill, ":hover": color.press, ":focus": color.surface }, boxShadow: { default: "none", ":focus": shadow.focus },
    transition: "background-color 120ms, box-shadow 120ms", "::placeholder": { color: color.soft, opacity: 1 },
  },
  clear: { position: "absolute", right: 4 },
  key: {
    position: "absolute", right: 9, display: { default: "grid", [SMALL]: "none" }, placeItems: "center", width: 19, height: 19, borderRadius: 5, color: color.soft,
    backgroundColor: color.surface, boxShadow: shadow.card, fontFamily: font.text, fontSize: 11, pointerEvents: "none",
  },
  more: { display: "grid", placeItems: "center", marginTop: 22 },
  panel: {
    position: "fixed", insetBlock: 0, right: 0, zIndex: 1, outlineStyle: "none", width: `min(${PANEL}px, 100vw)`, overflowY: "auto", overscrollBehavior: "contain", backgroundColor: color.surface,
    boxShadow: `-1px 0 0 ${color.line}`, transform: "translateX(100%)", visibility: "hidden", transition: `transform ${motion.slide}, visibility 0s 280ms`,
  },
  floating: { boxShadow: shadow.high },
  shown: { transform: "none", visibility: "visible", transition: `transform ${motion.slide}, visibility 0s` },
  bar: { position: "sticky", top: 0, zIndex: 1, display: "flex", padding: 14, paddingBottom: 8, backgroundImage: `linear-gradient(${color.surface} 75%, transparent)` },
});
