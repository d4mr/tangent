// The uploads of an account: sections 7.3, 7.4 and 9.2. It knows nothing about passwords or devices.
import { DAY, HOUR, MIB, WEEK, type Db } from "./db.ts";
import { badRequest, behind, full, slowDown, storeChanged, type SyncRecord } from "./wire.ts";
import { randomId } from "./secrets.ts";
import type { Hour } from "./summary.ts";

export interface Upload { n: number; at: number; records: SyncRecord[] }

export interface Store {
  /** Its rows in `upload` have the numbers `slot * SPAN + n`. */
  slot: number;
  id: string;
  /** The number of the master key its records are sealed with. */
  key: number;
  state: "current" | "new" | "gone";
  /** For a new store, the device that may write to it. */
  device: string | null;
  /** For the current store: when it became that. Nothing from before can be rebuilt. */
  made: number;
  /** Up to this upload, only the newest record of each ID is left. */
  merged: number;
  /** While merging: rows after `merge_from` still have to be looked at, up to `merge_to`. */
  merge_from: number;
  merge_to: number;
}

/** How far replaced records with `days` are gone from a store, the work on that, and how big everything up to `done` was then. */
interface Thinned { store: string; done: number; total: number; from: number; to: number }

interface Row { n: number; at: number; bytes: number }

/** Room for the uploads of one store. SQLite's row numbers are exact in JavaScript up to 8,191 stores at a time. */
const SPAN = 2 ** 40;
const ROWS_PER_STEP = 4096;
const MAX_NEW_STORES = 4;
/** An unused new store is removed after this. */
const NEW_STORE_LASTS = DAY;
/** Every moment of this long ago can be rebuilt. */
export const HISTORY = 30 * DAY;
/** Old uploads are merged about once a week, and records past their days removed about once a day. */
const MERGE_AFTER = HISTORY + WEEK;
const EXPIRE_AFTER = DAY;
const THINNED = "CREATE TABLE IF NOT EXISTS thinned (one INTEGER PRIMARY KEY, job TEXT NOT NULL)";

export const TABLES = [
  `CREATE TABLE store (slot INTEGER PRIMARY KEY, id TEXT NOT NULL, key INTEGER NOT NULL, state TEXT NOT NULL, device TEXT,
    made INTEGER NOT NULL, merged INTEGER NOT NULL, merge_from INTEGER NOT NULL, merge_to INTEGER NOT NULL)`,
  // One row per upload, or per pack of merged uploads. `id` ends with the number of the last upload in it. `at` is when that one was
  // stored, `expires` when the first record in it is past its days. `total` is the size of the whole store, and right only
  // in its last row. `body` is a list of uploads in JSON, and comes last so that the rest can be read without it.
  `CREATE TABLE upload (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, expires INTEGER, bytes INTEGER NOT NULL, total INTEGER NOT NULL,
    body TEXT NOT NULL)`,
  THINNED,
];

const expiry = (record: SyncRecord, at: number) => (record.days === 0 ? Infinity : at + record.days * DAY);
const firstExpiry = (uploads: Upload[]) =>
  uploads.reduce((first, { at, records }) => records.reduce((min, record) => Math.min(min, expiry(record, at)), first), Infinity);

/**
 * Removes the records that `keep` doesn't want, and uploads without any. The last upload of the store stays, even if it's empty, because
 * it holds the store's number.
 */
function filter(uploads: Upload[], last: number, keep: (record: SyncRecord, upload: Upload) => boolean): Upload[] {
  return uploads
    .map((upload) => ({ ...upload, records: upload.records.filter((record) => keep(record, upload)) }))
    .filter(({ n, records }) => records.length > 0 || n === last);
}

/**
 * In bytes. `step` is what one step of the alarm job reads at most, so that it never holds up the devices for long. Replaced records with `days` have no
 * history (section 9.2) and go when the store has grown by `growth`, so that a new device downloads few of them.
 */
const SIZES = { answer: MIB, row: MIB, step: 8 * MIB, growth: 8 * MIB };

export class Stores {
  #db: Db;
  /** How much a store can hold. */
  readonly limit: number;
  #sizes: typeof SIZES;

  constructor(db: Db, limit: number, sizes = SIZES) {
    this.#db = db;
    this.limit = limit;
    this.#sizes = sizes;
  }

  // Finding stores

  current(): Store {
    return this.#db.all<Store>("SELECT * FROM store WHERE state = 'current'")[0]!;
  }

  /** The store with this ID if the device may use it: the current one, or a new one it made itself. */
  find(id: string, device: string, now: number): Store {
    const [store] = this.#db.all<Store>("SELECT * FROM store WHERE id = ?", id);
    const usable = store?.state === "current" || (store?.state === "new" && store.device === device && store.made + NEW_STORE_LASTS > now);
    if (!usable) throw storeChanged();
    return store!;
  }

  // Reading and writing

  /** The last upload of a store and the store's size. */
  last(store: Store): { n: number; at: number; total: number } {
    const [row] = this.#db.all<{ id: number; at: number; total: number }>(
      "SELECT id, at, total FROM upload WHERE id > ? AND id < ? ORDER BY id DESC LIMIT 1", store.slot * SPAN, (store.slot + 1) * SPAN);
    return row ? { n: row.id - store.slot * SPAN, at: row.at, total: row.total } : { n: 0, at: 0, total: 0 };
  }

  upload(store: Store, after: number, records: SyncRecord[], now: number): Upload {
    const last = this.last(store);
    if (after !== last.n) throw behind(last.n);
    // Times never go back, so that "up to that moment" and "up to that number" are the same.
    const upload = { n: last.n + 1, at: Math.max(now, last.at), records };
    const body = JSON.stringify([upload]);
    if (last.total + body.length > this.limit) throw full("The account has reached its limit.");
    this.#insert(store, [upload], body, last.total + body.length);
    return upload;
  }

  download(store: Store, after: number): { last: number; more: boolean; uploads: Upload[] } {
    const last = this.last(store).n;
    if (after > last) throw storeChanged();
    const rows = this.#rows(store, after, last, this.#sizes.answer);
    const end = rows.at(-1)?.n ?? last;
    return { last, more: end < last, uploads: this.#read(store, after, end).filter(({ n }) => n > after) };
  }

  /** What came in each of the last 24 hours, by the clock and oldest first. `bytes` counts each upload as the row that it was stored in. */
  hours(store: Store, now: number): Hour[] {
    const [base, first] = [store.slot * SPAN, now - (now % HOUR) - 23 * HOUR];
    // Times never go back, so everything after the last older row is newer. A row can have several uploads, if it's from a backup.
    const rows = this.#db.all<Hour>(
      `SELECT (one.value ->> 'at') / ${HOUR} * ${HOUR} AS hour, count(*) AS uploads, sum(length(one.value) + 2) AS bytes,
          sum(json_array_length(one.value, '$.records')) AS records
        FROM upload, json_each(upload.body) AS one
        WHERE upload.id > coalesce((SELECT id FROM upload WHERE id > ? AND id < ? AND at < ? ORDER BY id DESC LIMIT 1), ?) AND upload.id < ?
        GROUP BY hour`,
      base, base + SPAN, first, base, base + SPAN);
    const found = new Map(rows.map((row) => [row.hour, row]));
    return Array.from({ length: 24 }, (_, i) => first + i * HOUR).map((hour) => ({ hour, uploads: 0, bytes: 0, records: 0, ...found.get(hour) }));
  }

  // Replacing the store (section 7.4)

  /** Makes a store that only this device can write. It replaces an earlier one of the same device. */
  make(key: number, device: string, now: number): Store {
    this.#db.run("UPDATE store SET state = 'gone' WHERE state = 'new' AND (device = ? OR made <= ?)", device, now - NEW_STORE_LASTS);
    const others = this.#db.all<{ made: number }>("SELECT made FROM store WHERE state = 'new' ORDER BY made");
    if (others.length >= MAX_NEW_STORES) throw slowDown(Math.ceil((others[0]!.made + NEW_STORE_LASTS - now) / 1000));
    return this.#add(key, "new", device, now);
  }

  /** Checks a switch from the current store to one that this device made, and returns that one. */
  checkSwitch(from: string, after: number, to: string, last: number, device: string, now: number): Store {
    const current = this.current();
    if (current.id !== from || to === from) throw storeChanged();
    const store = this.find(to, device, now);
    const end = this.last(current).n;
    if (after !== end) throw behind(end);
    if (this.last(store).n !== last) throw badRequest("The new store isn't complete.");
    if (last === 0 && !this.#isEmpty(current, now)) throw badRequest("The new store is empty, and the current one isn't.");
    return store;
  }

  #isEmpty(store: Store, now: number): boolean {
    for (let from = 0; ; ) {
      const to = this.#rows(store, from, SPAN - 1, this.#sizes.step).at(-1)?.n;
      if (to === undefined) return true;
      if (this.#read(store, from, to).some(({ at, records }) => records.some((record) => expiry(record, at) > now))) return false;
      from = to;
    }
  }

  /** Makes a checked new store the current one. All others are removed. It's always newer than the one before, because backups are told apart by that. */
  switchTo(store: Store, now: number): void {
    const made = Math.max(now, this.current().made + 1);
    this.#db.run("UPDATE store SET state = 'gone', device = NULL");
    this.#db.run("UPDATE store SET state = 'current', made = ? WHERE slot = ?", made, store.slot);
  }

  create(key: number, now: number): Store {
    return this.#add(key, "current", null, now);
  }

  #add(key: number, state: Store["state"], device: string | null, now: number): Store {
    const used = new Set(this.#db.all<{ slot: number }>("SELECT slot FROM store").map(({ slot }) => slot));
    let slot = 0;
    while (used.has(slot)) slot += 1;
    const id = randomId();
    this.#db.run("INSERT INTO store VALUES (?, ?, ?, ?, ?, ?, 0, 0, 0)", slot, id, key, state, device, now);
    return { slot, id, key, state, device, made: now, merged: 0, merge_from: 0, merge_to: 0 };
  }

  // Backups (section 9.3)

  /** When the first upload after this one was stored. */
  firstAfter(store: Store, after: number): number | null {
    const base = store.slot * SPAN;
    const [row] = this.#db.all<{ at: number }>("SELECT at FROM upload WHERE id > ? AND id < ? ORDER BY id LIMIT 1", base + after, base + SPAN);
    return row?.at ?? null;
  }

  /** The last upload that one step can read after this one. */
  reach(store: Store, after: number): number {
    return this.#rows(store, after, SPAN - 1, this.#sizes.step).at(-1)?.n ?? after;
  }

  /** The rows with the uploads after one up to another, as they're stored. There can be other uploads in the first and the last one. */
  rows(store: Store, after: number, to: number): string[] {
    if (to === after) return [];
    const base = store.slot * SPAN;
    return this.#db
      .all<{ body: string }>(
        "SELECT body FROM upload WHERE id > ? AND id <= (SELECT min(id) FROM upload WHERE id >= ? AND id < ?) ORDER BY id",
        base + after, base + to, base + SPAN)
      .map(({ body }) => body);
  }

  /** An empty store to write a backup to. No device can use it before it's switched to, and like other new ones it's gone after a day. */
  prepare(key: number, now: number): Store {
    return this.#add(key, "new", null, now);
  }

  prepared(id: string): Store | undefined {
    return this.#db.all<Store>("SELECT * FROM store WHERE id = ? AND state = 'new' AND device IS NULL", id)[0];
  }

  /** Adds uploads from a backup as one row, with their own numbers and times. */
  append(store: Store, uploads: Upload[]): void {
    if (uploads.length === 0) return;
    const body = JSON.stringify(uploads);
    this.#insert(store, uploads, body, this.last(store).total + body.length);
  }

  drop(store: Store): void {
    this.#db.run("UPDATE store SET state = 'gone' WHERE slot = ?", store.slot);
  }

  // Rows

  /** The rows after upload `from` up to `to`: as many as fit in `room`, but at least one. */
  #rows(store: Store, from: number, to: number, room: number, expired = Infinity): Row[] {
    const base = store.slot * SPAN;
    const rows = this.#db.all<Row>(
      `SELECT id - ? AS n, at, bytes FROM upload WHERE id > ? AND id <= ? ${expired < Infinity ? "AND expires <= ?" : ""}
        ORDER BY id LIMIT ${ROWS_PER_STEP}`,
      base, base + from, base + to, ...(expired < Infinity ? [expired] : []));
    let sum = 0;
    const fitting = rows.findIndex(({ bytes }, index) => (sum += bytes) > room && index > 0);
    return fitting < 0 ? rows : rows.slice(0, fitting);
  }

  #read(store: Store, from: number, to: number): Upload[] {
    const base = store.slot * SPAN;
    return this.#db
      .all<{ body: string }>("SELECT body FROM upload WHERE id > ? AND id <= ? ORDER BY id", base + from, base + to)
      .flatMap(({ body }) => JSON.parse(body) as Upload[]);
  }

  #insert(store: Store, uploads: Upload[], body: string, total: number): void {
    const last = uploads.at(-1)!;
    const expires = firstExpiry(uploads);
    this.#db.run("INSERT INTO upload VALUES (?, ?, ?, ?, ?, ?)",
      store.slot * SPAN + last.n, last.at, expires === Infinity ? null : expires, body.length, total, body);
  }

  /** Replaces the rows after `from` up to `to` with one that has these uploads, or with none. Keeps the store's size right. */
  #replace(store: Store, from: number, to: number, uploads: Upload[], bytesBefore: number): void {
    const base = store.slot * SPAN;
    const last = this.last(store);
    const body = JSON.stringify(uploads);
    const total = last.total - bytesBefore + (uploads.length > 0 ? body.length : 0);
    this.#db.run("DELETE FROM upload WHERE id > ? AND id <= ?", base + from, base + to);
    if (uploads.length > 0) this.#insert(store, uploads, body, total);
    this.#db.run("UPDATE upload SET total = ? WHERE id = ?", total, base + last.n);
  }

  // The alarm job

  /** When the job should run next. A time that has passed means there's work now. */
  due(now: number): number | null {
    const times: number[] = [];
    for (const store of this.#db.all<Store>("SELECT * FROM store")) {
      if (store.state === "gone") times.push(now);
      if (store.state === "new") times.push(store.made + NEW_STORE_LASTS);
      if (store.state !== "current") continue;
      const range = [store.slot * SPAN, (store.slot + 1) * SPAN];
      const [first] = this.#db.all<{ at: number }>(
        "SELECT at FROM upload WHERE id > ? AND id < ? ORDER BY id LIMIT 1", range[0]! + store.merged, range[1]!);
      const [{ expires } = { expires: null }] = this.#db.all<{ expires: number | null }>(
        "SELECT min(expires) AS expires FROM upload WHERE id > ? AND id < ?", ...(range as [number, number]));
      if (store.merge_to > 0 || this.#isGrown(store)) times.push(now);
      if (first) times.push(first.at + MERGE_AFTER);
      if (expires !== null) times.push(expires + EXPIRE_AFTER);
    }
    return times.length > 0 ? Math.min(...times) : null;
  }

  /** When the job has to look at this upload at the latest. */
  dueFor = ({ at, records }: Upload) => Math.min(at + MERGE_AFTER, firstExpiry([{ n: 0, at, records }]) + EXPIRE_AFTER);

  /** One step of the job. Each one leaves a correct store, so it doesn't matter if the next never comes. */
  tidy(now: number): void {
    // The alarm also runs for other reasons, and merging costs less when there's a week of uploads to merge.
    if ((this.due(now) ?? Infinity) > now) return;
    this.#db.run("UPDATE store SET state = 'gone' WHERE state = 'new' AND made <= ?", now - NEW_STORE_LASTS);
    const [gone] = this.#db.all<Store>("SELECT * FROM store WHERE state = 'gone' LIMIT 1");
    if (gone) this.#remove(gone);
    else if (!this.expire(now) && !this.thin()) this.merge(now);
  }

  #remove(store: Store): void {
    const rows = this.#rows(store, 0, SPAN - 1, this.#sizes.step);
    if (rows.length > 0) this.#db.run("DELETE FROM upload WHERE id > ? AND id <= ?", store.slot * SPAN, store.slot * SPAN + rows.at(-1)!.n);
    else this.#db.run("DELETE FROM store WHERE slot = ?", store.slot);
  }

  /**
   * Removes records past their days. Returns whether there were any. All records of an ID have the same `days`, so an older one can't
   * come back this way.
   */
  expire(now: number): boolean {
    const store = this.current();
    const last = this.last(store).n;
    const rows = this.#rows(store, 0, last, this.#sizes.step, now);
    for (const { n, bytes } of rows) {
      const uploads = filter(this.#read(store, n - 1, n), last, (record, { at }) => expiry(record, at) > now);
      this.#replace(store, n - 1, n, uploads, bytes);
    }
    return rows.length > 0;
  }

  /**
   * One step of merging uploads that are older than the history (section 9.2). It takes a batch of old uploads that haven't been merged,
   * removes what they replace from everything before them, and packs small rows together. Returns whether there was anything to do.
   */
  merge(now: number): boolean {
    const store = this.current();
    if (store.merge_to === 0) {
      const old = this.#rows(store, store.merged, this.last(store).n, this.#sizes.step).filter(({ at }) => at <= now - HISTORY);
      if (old.length === 0) return false;
      store.merge_from = 0;
      store.merge_to = old.at(-1)!.n;
    }
    const isNewest = this.#newest(store, store.merged, store.merge_to);
    const next = this.#pack(store, store.merge_from, store.merge_to, isNewest);
    if (next !== null) store.merge_from = next;
    else Object.assign(store, { merged: store.merge_to, merge_from: 0, merge_to: 0 });
    this.#db.run("UPDATE store SET merged = ?, merge_from = ?, merge_to = ? WHERE slot = ?",
      store.merged, store.merge_from, store.merge_to, store.slot);
    return true;
  }

  /** The same for records with `days`, however new they are. Those of a cookie are most of what an account ever uploads. */
  thin(): boolean {
    const store = this.current();
    if (store.merge_to > 0) return false; // it could pack the row that the merge is to end with into a later one
    const job = this.#thinned(store);
    if (job.to === 0) {
      if (!this.#isGrown(store)) return false;
      job.to = this.#rows(store, job.done, this.last(store).n, this.#sizes.step).at(-1)?.n ?? job.done;
    }
    const isNewest = this.#newest(store, job.done, job.to);
    const next = this.#pack(store, job.from, job.to, (record, upload) => record.days === 0 || isNewest(record, upload));
    if (next !== null) job.from = next;
    else {
      const [{ later }] = this.#db.all<{ later: number }>("SELECT coalesce(sum(bytes), 0) AS later FROM upload WHERE id > ? AND id < ?",
        store.slot * SPAN + job.to, (store.slot + 1) * SPAN) as [{ later: number }];
      Object.assign(job, { done: job.to, total: this.last(store).total - later, from: 0, to: 0 });
    }
    this.#db.run(THINNED); // accounts from before this don't have it
    this.#db.run("INSERT OR REPLACE INTO thinned VALUES (1, ?)", JSON.stringify(job));
    return true;
  }

  /** A store that replaced another one begins anew. */
  #thinned({ id }: Store): Thinned {
    const [row] = this.#db.has("thinned") ? this.#db.all<{ job: string }>("SELECT job FROM thinned") : [];
    const job = row && (JSON.parse(row.job) as Thinned);
    return job?.store === id ? job : { store: id, done: 0, total: 0, from: 0, to: 0 };
  }

  #isGrown(store: Store): boolean {
    const { total, to } = this.#thinned(store);
    return to > 0 || this.last(store).total - total > this.#sizes.growth;
  }

  /** Whether none of the uploads after `from` up to `to` replaces a record. */
  #newest(store: Store, from: number, to: number) {
    const newest = new Map<string, number>();
    for (const { n, records } of this.#read(store, from, to)) for (const { id } of records) newest.set(id, n);
    return ({ id }: SyncRecord, { n }: Upload) => (newest.get(id) ?? 0) <= n;
  }

  /**
   * Looks at the next rows of a merge and writes those that changed, or that fit into one row together. Returns where to go on, or null at the end.
   * The row that the merge was to end with may be gone by now, because its records were past their days.
   */
  #pack(store: Store, from: number, to: number, keep: (record: SyncRecord, upload: Upload) => boolean): number | null {
    const last = this.last(store).n;
    const rows = this.#rows(store, from, to, this.#sizes.step);
    let pack = this.#rowBefore(store, from);
    const write = () => {
      if (pack?.changed) this.#replace(store, pack.from, pack.to, pack.uploads, pack.bytesBefore);
    };
    for (const { n, bytes } of rows) {
      const uploads = filter(this.#read(store, n - 1, n), last, keep);
      const size = JSON.stringify(uploads).length;
      if (pack && pack.bytes + size <= this.#sizes.row) {
        pack.to = n;
        pack.uploads.push(...uploads);
        pack.bytes += size;
        pack.bytesBefore += bytes;
        pack.changed = true;
      } else {
        write();
        pack = { from: n - 1, to: n, uploads, bytes: size, bytesBefore: bytes, changed: size !== bytes };
      }
    }
    write();
    const end = rows.at(-1)?.n ?? to;
    return end < to ? end : null;
  }

  #rowBefore(store: Store, n: number): Pack | null {
    const base = store.slot * SPAN;
    const [row] = this.#db.all<Row>(
      "SELECT id - ? AS n, at, bytes FROM upload WHERE id > ? AND id <= ? ORDER BY id DESC LIMIT 1", base, base, base + n);
    return row
      ? { from: row.n - 1, to: row.n, uploads: this.#read(store, row.n - 1, row.n), bytes: row.bytes, bytesBefore: row.bytes, changed: false }
      : null;
  }
}

/** Rows after `from` up to `to` that are to become one. */
interface Pack { from: number; to: number; uploads: Upload[]; bytes: number; bytesBefore: number; changed: boolean }
