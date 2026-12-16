// Backups of one account in a bucket, and putting them back: section 9.3. What a file has to contain is decided before it's written and never changes,
// so every step can stop anywhere and be repeated. README.md says what the files are called and what's in them.
import type { AccountRules } from "./account.ts";
import { DAY, type Db } from "./db.ts";
import type { Secrets } from "./secrets.ts";
import type { Store, Upload } from "./store.ts";

/** What this needs from a bucket. R2 has it. */
export interface Bucket {
  put(name: string, text: string): Promise<unknown>;
  get(name: string): Promise<{ text(): Promise<string> } | null>;
  list(options: { prefix: string; cursor?: string }): Promise<{ objects: { key: string }[]; truncated: boolean; cursor?: string }>;
  delete(names: string[]): Promise<unknown>;
}

/** Once the server has removed something from a store, a new copy without it is made when the old one is this old. */
const COPY_LASTS = 30 * DAY;
/** A file stays this long after a newer copy replaced it. */
const KEPT = 30 * DAY;
/** R2 deletes at most this many files in one call. */
const MOST_AT_ONCE = 1000;

/** A copy of one store: a file with everything, or several if it's big, and then one for each time that uploads were added. */
interface Copy {
  store: string;
  made: number;
  started: number;
  key: number;
  /** It has the uploads up to this one. */
  to: number;
  bytes: number;
  /** Whether it ever had everything. */
  complete: boolean;
  /** The next file, while it's being written. It's decided before, so that trying again writes the same file again. */
  next: { to: number; last: number } | null;
}

interface Restore {
  /** Who asked. The same one can ask again to hear how it's going. */
  run: string;
  asked: number;
  account: string;
  moment: number;
  /** The store that the backup is being written to, and the files that aren't in it yet. Null before a backup was chosen. */
  into: { store: string; files: string[] } | null;
  /** `RESTORED`, or why it can't be done. Null while it's going on. */
  outcome: string | null;
}

interface State {
  /** Shows which record of the account is in the bucket. */
  account: string | null;
  copy: Copy | null;
  /** When to look for files that aren't needed any more. */
  tidy: number | null;
  restore: Restore | null;
}

const NOTHING: State = { account: null, copy: null, tidy: null, restore: null };
export const RESTORED = "restored";

/** The result of a step. It's carried out in one transaction, and only if nothing else happened to the backups meanwhile. */
type Result = () => State;

// Names of files

interface Part { name: string; made: number; started: number; key: number; from: number; to: number; last: number }

const iso = (time: number) => new Date(time).toISOString();
const folder = (account: string) => `${account}/`;
const recordName = (account: string, now: number) => `${folder(account)}account/${iso(now)}`;
const partName = (account: string, { made, started, key }: Copy, from: number, to: number, last: number) =>
  `${folder(account)}store/${iso(made)}/${iso(started)}/${key}/${from}-${to}-${last}`;

function partOf(name: string): Part | null {
  const [, made, started, key, from, to, last] = /^[^/]+\/store\/([^/]+)\/([^/]+)\/(\d+)\/(\d+)-(\d+)-(\d+)$/.exec(name) ?? [];
  if (last === undefined) return null;
  return { name, made: Date.parse(made!), started: Date.parse(started!), key: Number(key), from: Number(from), to: Number(to), last: Number(last) };
}

const newestRecord = (names: string[]) => names.filter((name) => name.split("/")[1] === "account").sort().at(-1);

/** A store is always newer than those before it. When its copies began says less: an account that was lost doesn't remember when the last one did. */
const byAge = (a: Part, b: Part) => a.made - b.made || a.started - b.started;

/** The parts of each copy that was complete at some point, oldest copy first, and only as far as that. */
function completeCopies(names: string[]): Part[][] {
  const copies = Map.groupBy(names.map(partOf).filter((part) => part !== null), ({ made, started }) => `${made}/${started}`);
  return [...copies.values()].map(furthest).filter((parts) => parts.length > 0).sort(([a], [b]) => byAge(a!, b!));
}

/** The parts up to the last upload at which the copy was complete. Nothing missing in between can go unnoticed, whatever files there are. */
function furthest(parts: Part[]): Part[] {
  const until = new Map<number, Part[]>([[0, []]]);
  let best: Part[] = [];
  for (const part of parts.sort((a, b) => a.from - b.from || a.to - b.to)) {
    const before = until.get(part.from);
    if (!before) continue;
    const chain = [...before, part];
    if (part.to > part.from && !until.has(part.to)) until.set(part.to, chain);
    if (part.to === part.last && part.to >= (best.at(-1)?.to ?? 0)) best = chain;
  }
  return best;
}

/** The files to restore the store from as it was at a moment, in the order to read them. */
export function choose(names: string[], moment: number): { key: number; files: string[] } | null {
  const copies = completeCopies(names).filter(([first]) => first!.made <= moment);
  // Of the last store that was there by then, the last copy that was. A later one knows the 30 days before it too, so it's second best.
  const sameStore = copies.filter(([first]) => first!.made === copies.at(-1)![0]!.made);
  const chosen = sameStore.findLast(([first]) => first!.started <= moment) ?? sameStore[0];
  return chosen ? { key: chosen[0]!.key, files: chosen.map(({ name }) => name) } : null;
}

/** The files that can go, and when the next ones can. */
export function unneeded(names: string[], now: number): { files: string[]; next: number | null } {
  const complete = completeCopies(names).map(([first]) => first!);
  const record = newestRecord(names);
  let next: number | null = null;
  const files = names.filter((name) => {
    const part = partOf(name);
    if (!part) return name !== record;
    const newer = complete.find((copy) => byAge(copy, part) > 0);
    if (!newer) return false;
    const until = newer.started + KEPT;
    if (until > now) next = Math.min(next ?? Infinity, until);
    return until <= now;
  });
  return { files, next };
}

function readUploads(text: string): Upload[][] | null {
  try {
    return text.split("\n").map((row) => JSON.parse(row) as Upload[]);
  } catch {
    return null;
  }
}

function unlocked(unlock: () => string): string | null {
  try {
    return unlock();
  } catch {
    return null;
  }
}

interface Needs {
  db: Db;
  rules: AccountRules;
  secrets: Secrets;
  bucket: Bucket;
  transaction: <T>(work: () => T) => T;
  /** Claims the address for an account that was lost. Returns false if another account has it. */
  claim: (email: string, account: string) => Promise<boolean>;
  /** How long an upload waits for its backup, so that one file holds the uploads of a whole day. */
  wait: number;
}

/** Nothing marks what still has to be written. It's whatever the account and the files written so far differ in, so no change can be forgotten. */
export class Backups {
  #needs: Needs;

  constructor(needs: Needs) {
    this.#needs = needs;
  }

  /** When the next step is due. */
  due(now: number): number | null {
    const state = this.#read(this.#text());
    if (state.restore?.outcome === null) return now;
    const times = [this.#unsaved(state)?.due, state.tidy].filter((time) => time != null);
    return times.length > 0 ? Math.max(Math.min(...times), now) : null;
  }

  /** When this upload has to be in the bucket. */
  dueFor = ({ at }: Upload) => at + this.#needs.wait;

  /** One step of what's due: at most one file is written or read. It can stop anywhere and be repeated. */
  async step(now: number): Promise<void> {
    const text = this.#text();
    const state = this.#read(text);
    const result = await this.#next(state, now);
    if (!result) return;
    this.#needs.transaction(() => {
      if (this.#text() === text) this.#save(result());
    });
  }

  /** Starts putting back a backup, or says how that's going if this run has started it already: null, `RESTORED`, or why it can't be done. */
  restore(run: string, account: string, moment: number, now: number): string | null {
    const state = this.#read(this.#text());
    if (state.restore?.run === run) return state.restore.outcome;
    this.#save({ ...state, restore: { run, asked: now, account, moment, into: null, outcome: null } });
    return null;
  }

  /** Removes everything in the bucket about an account that's being erased. */
  async erase(account: string): Promise<void> {
    await this.#delete(await this.#files(account));
  }

  #next(state: State, now: number): Promise<Result> | null {
    if (state.restore?.outcome === null) return this.#restoreStep(state, state.restore, now);
    const unsaved = this.#unsaved(state);
    if (unsaved && unsaved.due <= now) return unsaved.save(now);
    return state.tidy !== null && state.tidy <= now ? this.#tidy(state, now) : null;
  }

  // Writing backups

  /** What to do next so that everything is in the bucket. `since` is when the first thing came that would be lost without it, if anything would. */
  #unsaved(state: State): { due: number; since: number | null; save: (now: number) => Promise<Result> } | null {
    const { rules, wait } = this.#needs;
    const record = rules.record();
    if (!record) return null;
    const proof = this.#needs.secrets.mac("backups", record.text);
    // It comes before any copy, so that a copy never needs a master key that the record doesn't know.
    if (proof !== state.account) return { due: 0, since: 0, save: (now) => this.#saveRecord(state, record, proof, now) };

    const store = rules.stores.current();
    const last = rules.stores.last(store);
    const { copy } = state;
    const set = (copy: Copy) => async (): Promise<Result> => () => ({ ...state, copy: { ...copy, next: this.#nextFile(store, copy.to) } });
    const begin = (now: number) => set({
      store: store.id, made: store.made, started: Math.max(now, (copy?.started ?? 0) + 1), key: store.key, to: 0, bytes: 0, complete: false, next: null,
    })();
    // If uploads are gone from the store, the copy isn't one of this store any more.
    const same = copy?.store === store.id && (copy.next?.to ?? copy.to) <= last.n;
    const since = rules.stores.firstAfter(store, same ? copy.to : 0);
    if (!same) return { due: (since ?? store.made) + wait, since, save: begin };
    if (copy.next) return { due: 0, since, save: () => this.#savePart(state, record.id, copy, copy.next!) };
    if (since !== null) return { due: since + wait, since, save: set(copy) };
    // The server only ever removes things from what's copied, so the copy has more in it than the store if it did.
    return copy.bytes > last.total ? { due: copy.started + COPY_LASTS, since, save: begin } : null;
  }

  #nextFile(store: Store, after: number): Copy["next"] {
    const { stores } = this.#needs.rules;
    return { to: stores.reach(store, after), last: stores.last(store).n };
  }

  async #saveRecord(state: State, record: { id: string; text: string }, proof: string, now: number): Promise<Result> {
    await this.#needs.bucket.put(recordName(record.id, now), this.#needs.secrets.lock(record.text, "backup", record.id));
    return () => ({ ...state, account: proof, tidy: state.account === null ? state.tidy : now });
  }

  async #savePart(state: State, account: string, copy: Copy, { to, last }: NonNullable<Copy["next"]>): Promise<Result> {
    const { stores } = this.#needs.rules;
    const store = stores.current();
    const rows = stores.rows(store, copy.to, to);
    await this.#needs.bucket.put(partName(account, copy, copy.to, to, last), rows.join("\n") || "[]");
    const bytes = copy.bytes + rows.reduce((sum, { length }) => sum + length, 0);
    return () => {
      // A copy is of no use before it has caught up, so it does that without waiting.
      const next = to < last ? this.#nextFile(store, to) : null;
      const complete = copy.complete || next === null;
      // From then on, older copies are only kept for a while.
      const tidy = complete && !copy.complete ? Math.min(state.tidy ?? Infinity, copy.started + KEPT) : state.tidy;
      return { ...state, copy: { ...copy, to, bytes, complete, next }, tidy };
    };
  }

  async #tidy(state: State, now: number): Promise<Result> {
    const account = this.#needs.rules.record()!.id;
    const { files, next } = unneeded(await this.#files(account), now);
    await this.#delete(files);
    return () => ({ ...state, tidy: next });
  }

  // Putting one back

  async #restoreStep(state: State, restore: Restore, now: number): Promise<Result> {
    const { rules, bucket } = this.#needs;
    const going = (into: Restore["into"]): State => ({ ...state, restore: { ...restore, into } });
    const over = (outcome: string): State => ({ ...state, restore: { ...restore, into: null, outcome }, tidy: rules.exists() ? now : null });
    if (!rules.exists()) return this.#revive(state, restore, over, now);

    if (!restore.into) {
      // What was there when it was asked for is saved first, so that a restore can be undone by another one. What comes later is still on the device
      // that sent it, and waiting for that too could take for ever.
      const unsaved = this.#unsaved(state);
      if (unsaved && unsaved.since !== null && unsaved.since <= restore.asked) return unsaved.save(now);
      const backup = choose(await this.#files(restore.account), restore.moment);
      if (!backup) return () => over("there's no backup from then");
      return () => going({ store: rules.stores.prepare(backup.key, now).id, files: backup.files });
    }

    const store = rules.stores.prepared(restore.into.store);
    // It's gone if a device replaced the store meanwhile, or after a day.
    if (!store) return () => going(null);
    const [name, ...files] = restore.into.files;
    if (name === undefined) return () => {
      rules.stores.switchTo(store, now);
      return over(RESTORED);
    };
    const uploads = readUploads((await (await bucket.get(name))?.text()) ?? "");
    if (!uploads) return () => {
      rules.stores.drop(store);
      return over("a file of the backup is missing or damaged");
    };
    return () => {
      const have = rules.stores.last(store).n;
      for (const row of uploads) rules.stores.append(store, row.filter(({ n, at }) => n > have && at <= restore.moment));
      return going({ store: store.id, files });
    };
  }

  /** Makes a lost account again. After that its store is restored like any other. */
  async #revive(state: State, restore: Restore, over: (outcome: string) => State, now: number): Promise<Result> {
    const { rules, secrets, bucket, claim } = this.#needs;
    const names = await this.#files(restore.account);
    const name = newestRecord(names);
    const locked = name && (await (await bucket.get(name))?.text());
    if (!locked) return () => over("there's no backup of the account");
    const text = unlocked(() => secrets.unlock(locked, "backup", restore.account));
    if (text === null) return () => over("the backup of the account is damaged, or was made with another server secret");
    if (!(await claim(rules.addressIn(text), restore.account))) return () => over("its address belongs to another account now");
    return () => {
      // Its new store has to be newer than all that it had.
      rules.revive(text, Math.max(now, ...names.map((name) => (partOf(name)?.made ?? 0) + 1)));
      if (!names.some(partOf)) return over(RESTORED); // It never stored anything.
      return { ...state, account: secrets.mac("backups", text) };
    };
  }

  // The bucket

  async #files(account: string): Promise<string[]> {
    const names: string[] = [];
    for (let cursor: string | undefined; ; ) {
      const page = await this.#needs.bucket.list({ prefix: folder(account), ...(cursor && { cursor }) });
      names.push(...page.objects.map(({ key }) => key));
      if (!page.truncated) return names;
      cursor = page.cursor;
    }
  }

  async #delete(names: string[]): Promise<void> {
    for (let from = 0; from < names.length; from += MOST_AT_ONCE) await this.#needs.bucket.delete(names.slice(from, from + MOST_AT_ONCE));
  }

  // What's known about it here

  #text(): string {
    const { db } = this.#needs;
    return (db.has("backup") && db.all<{ state: string }>("SELECT state FROM backup")[0]?.state) || "";
  }

  #read = (text: string): State => (text ? (JSON.parse(text) as State) : NOTHING);

  #save(state: State): void {
    const { db } = this.#needs;
    if (!db.has("backup")) db.run("CREATE TABLE backup (one INTEGER PRIMARY KEY, state TEXT NOT NULL)");
    db.run("INSERT INTO backup VALUES (1, ?) ON CONFLICT (one) DO UPDATE SET state = excluded.state", JSON.stringify(state));
  }
}
