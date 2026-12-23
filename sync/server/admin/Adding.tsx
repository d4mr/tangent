import { useEffect, useRef, useState, type MouseEvent } from "react";
import * as stylex from "@stylexjs/stylex";
import { addAccounts } from "./api.ts";
import { count } from "./format.ts";
import { color, font, shadow } from "./tokens.stylex.ts";
import { Button, CopyButton, type } from "./ui.tsx";

const AT_ONCE = 200;
const COMMAND = `npm run -s backfill -- ${location.hostname.includes("stg") ? "staging" : "production"}`;

/** For accounts from before there was a dashboard. */
export function Adding({ onClose, onAdded }: { onClose: () => void; onAdded: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState("");
  const [state, setState] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => dialog.current!.showModal(), []);

  const outside = ({ target, clientX: x, clientY: y }: MouseEvent) => {
    const box = dialog.current!.getBoundingClientRect();
    if (target === dialog.current && (x < box.left || x > box.right || y < box.top || y > box.bottom)) dialog.current!.close();
  };
  const add = async () => {
    const ids = [...new Set(text.match(/\b[0-9a-f]{64}\b/g) ?? [])];
    if (ids.length === 0) return setState("There are no IDs in there yet.");
    setBusy(true);
    const sum = { indexed: 0, empty: 0, failed: 0 };
    try {
      for (let from = 0; from < ids.length; from += AT_ONCE) {
        setState(`Adding ${count(from + 1)} of ${count(ids.length)}…`);
        const some = await addAccounts(ids.slice(from, from + AT_ONCE));
        for (const name of ["indexed", "empty", "failed"] as const) sum[name] += some[name];
      }
      setState([`${count(sum.indexed)} added`, sum.empty > 0 && `${count(sum.empty)} empty`, sum.failed > 0 && `${count(sum.failed)} failed`].filter(Boolean).join(", "));
      onAdded();
    } catch (error) {
      setState((error as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialog} aria-labelledby="adding" onClose={onClose} onClick={outside} {...stylex.props(styles.dialog)}>
      <h2 id="adding" {...stylex.props(type.title)}>Add accounts</h2>
      <p {...stylex.props(type.soft, styles.text)}>
        Accounts show up by themselves the next time they're used. To add the ones that aren't listed yet, run this in <b {...stylex.props(styles.strong)}>sync/server</b> and paste what it prints.
      </p>
      <div {...stylex.props(styles.command)}><code {...stylex.props(styles.code)}>{COMMAND}</code><CopyButton text={COMMAND} label="Copy the command" /></div>
      <textarea value={text} onChange={(event) => setText(event.target.value)} aria-label="Durable Object IDs" placeholder="One ID on each line" spellCheck={false} {...stylex.props(styles.ids)} />
      <div {...stylex.props(styles.actions)}>
        <span role="status" {...stylex.props(type.soft, styles.state)}>{state}</span>
        <Button onClick={() => dialog.current!.close()}>Close</Button>
        <Button primary disabled={busy} onClick={add}>Add</Button>
      </div>
    </dialog>
  );
}

const enter = stylex.keyframes({ from: { opacity: 0, transform: "scale(0.97)" } });
const styles = stylex.create({
  dialog: {
    width: "min(480px, calc(100vw - 32px))", padding: 24, borderWidth: 0, borderRadius: 20, color: color.ink, backgroundColor: color.surface, boxShadow: shadow.high,
    animationName: enter, animationDuration: "180ms", animationTimingFunction: "cubic-bezier(0.23, 1, 0.32, 1)",
    "::backdrop": { backgroundColor: color.scrim },
  },
  text: { marginTop: 6, textWrap: "pretty" },
  strong: { color: color.ink, fontWeight: 500 },
  command: { display: "flex", alignItems: "center", marginTop: 16, marginBottom: 10, paddingBlock: 5, paddingLeft: 14, paddingRight: 5, borderRadius: 11, backgroundColor: color.fill },
  code: { flexGrow: 1, fontFamily: font.mono, fontSize: 12 },
  ids: {
    display: "block", width: "100%", height: 124, paddingBlock: 11, paddingInline: 14, borderWidth: 0, borderRadius: 11, resize: "vertical", backgroundColor: color.plane,
    boxShadow: { default: `inset 0 0 0 1px ${color.line}`, ":focus": shadow.focus }, outlineStyle: "none", fontFamily: font.mono, fontSize: 12, lineHeight: 1.6,
    "::placeholder": { color: color.soft, opacity: 1 },
  },
  actions: { display: "flex", alignItems: "center", gap: 8, marginTop: 18 },
  state: { flexGrow: 1 },
});
