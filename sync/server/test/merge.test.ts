// Section 9.2: random histories, merged by the real rules, compared with a model that never forgets anything.
import assert from "node:assert/strict";
import { test } from "node:test";
import { HISTORY, Stores, TABLES, type Upload } from "../src/store.ts";
import { DAY, MIB } from "../src/db.ts";
import type { SyncRecord } from "../src/wire.ts";
import { openDb } from "./sqlite.ts";

/** Mulberry32, so that a failure can be repeated. */
function random(seed: number) {
  const next = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
  const below = (limit: number) => Math.floor(next() * limit);
  return { next, below, pick: <T>(list: T[]) => list[below(list.length)]! };
}

const DAYS = [0, 0, 0, 0, 5, 30, 90, 400];
const expired = (record: SyncRecord, at: number, now: number) => record.days > 0 && at + record.days * DAY <= now;

/** What a device has after processing everything up to a moment, without what's past its days by now. */
function stateAt(uploads: Upload[], moment: number, now: number): Map<string, string> {
  const state = new Map<string, { record: SyncRecord; at: number }>();
  for (const { at, records } of uploads) if (at <= moment) for (const record of records) state.set(record.id, { record, at });
  return new Map([...state].filter(([, { record, at }]) => !expired(record, at, now)).map(([id, { record }]) => [id, record.sealed]));
}

function setUp(sizes?: { answer: number; row: number; step: number }, limit = 1e9) {
  const db = openDb();
  for (const table of TABLES) db.run(table);
  const stores = new Stores(db, limit, sizes);
  const downloadAll = () => {
    const uploads: Upload[] = [];
    for (let after = 0, more = true; more; after = uploads.at(-1)?.n ?? 0) {
      const answer = stores.download(stores.current(), after);
      assert.ok(!answer.more || answer.uploads.length > 0, "a part that says there's more must get the device further");
      uploads.push(...answer.uploads);
      more = answer.more;
    }
    return uploads;
  };
  const rows = () => db.all<{ id: number; at: number; bytes: number; total: number; expires: number | null; body: string }>(
    "SELECT * FROM upload ORDER BY id");
  return { db, stores, downloadAll, rows };
}

function check(history: Upload[], { stores, downloadAll, rows }: ReturnType<typeof setUp>, now: number, moments: number[]) {
  const served = downloadAll();
  assert.equal(stores.last(stores.current()).n, history.length);
  for (const [index, { n, at, records }] of served.entries()) {
    const original = history[n - 1]!;
    assert.equal(at, original.at, "a record keeps its time");
    assert.ok(index === 0 || served[index - 1]!.n < n, "numbers go up");
    for (const record of records) assert.deepEqual(record, original.records.find(({ id }) => id === record.id), "a record keeps its number");
  }
  for (const moment of moments) assert.deepEqual(stateAt(served, moment, now), stateAt(history, moment, now), `the state ${(now - moment) / DAY} days ago`);
  const all = rows();
  assert.equal(all.at(-1)?.total ?? 0, all.reduce((sum, { bytes }) => sum + bytes, 0), "the size of the store");
  for (const { bytes, body } of all) assert.equal(bytes, body.length);
  return served;
}

test("any moment of the last 30 days can be rebuilt, however the history was merged", (t) => {
  let steps = 0;
  let dropped = 0;
  let sliced = 0;
  const rounds = Number(process.env.MERGE_ROUNDS ?? 400);
  const firstSeed = Number(process.env.MERGE_SEED ?? 1);
  for (let seed = firstSeed; seed < firstSeed + rounds; seed++) {
    const { next, below, pick } = random(seed);
    const sizes = { answer: 1500, row: 1000, step: pick([500, 2000, 8000]) };
    const context = setUp(sizes);
    const { db, stores } = context;
    const forEver = seed % 3 === 0;
    const ids = Array.from({ length: 4 + below(20) }, (_, index) => ({ id: `id${index}`, days: forEver ? 0 : pick(DAYS) }));
    const history: Upload[] = [];
    let now = 1_765_843_200_000;
    stores.create(now);
    try {
      for (let event = 0; event < 60; event++) {
        const kind = next();
        if (kind < 0.55) {
          const chosen = ids.filter(() => next() < 0.2);
          const records = (chosen.length > 0 ? chosen : [pick(ids)])
            .map((each) => ({ ...each, format: 1, sealed: `${history.length + 1} ${"x".repeat(below(60))}` }));
          history.push(db.transaction(() => stores.upload(stores.current(), history.length, records, now)));
        } else if (kind < 0.8) {
          now += Math.floor(next() * pick([0.01, 2, 12, 45]) * DAY);
        } else if (kind < 0.93) {
          db.transaction(() => stores.tidy(now)); // a single step, with more to do afterwards
          if (stores.current().merge_to > 0) sliced++;
        } else {
          // As the alarm does it
          for (let left = 2000; (stores.due(now) ?? Infinity) <= now; left--) {
            assert.ok(left > 0, "the job never ends");
            db.transaction(() => stores.tidy(now));
            steps++;
          }
          for (const { at, records } of context.downloadAll())
            for (const record of records) assert.ok(!expired(record, at, now - DAY), "a record is removed at most a day after its days");
        }
        const start = now - HISTORY;
        const recent = history.map(({ at }) => at).filter((at) => at >= start);
        const moments = [now, start, start + 1, start + next() * HISTORY, ...recent.slice(0, 3), ...(recent.length > 0 ? [pick(recent), pick(recent) - 1] : [])];
        check(history, context, now, moments.filter((moment) => moment >= start));
      }
      // Merged completely, every ID is there once among the old uploads.
      while (db.transaction(() => stores.expire(now) || stores.merge(now)));
      const old = check(history, context, now, [now, now - HISTORY]).filter(({ at }) => at <= now - HISTORY);
      const left = old.flatMap(({ records }) => records.map(({ id }) => id));
      assert.equal(new Set(left).size, left.length);
      dropped += history.filter(({ at }) => at <= now - HISTORY).flatMap(({ records }) => records).length - left.length;
      assert.equal(stores.merge(now), false);
      // And small rows were packed together. Removing records past their days can make rows small again until the next merge,
      // and the job counts 2 bytes for an upload that became empty.
      const merged = context.rows().filter(({ id }) => id <= stores.current().merged);
      for (const [index, { bytes }] of merged.entries()) {
        assert.ok(bytes <= sizes.row || (JSON.parse(merged[index]!.body) as Upload[]).length === 1);
        if (index > 0 && forEver) assert.ok(merged[index - 1]!.bytes + bytes > sizes.row - 2 * history.length, "two small rows next to each other");
      }
    } catch (error) {
      throw new Error(`seed ${seed}`, { cause: error });
    }
  }
  t.diagnostic(`${rounds} histories, ${steps} steps of the job, ${dropped} old records dropped, ${sliced} times looked at in the middle of a merge`);
  if (rounds >= 400) for (const each of [steps, dropped, sliced]) assert.ok(each > 100);
});

test("at real sizes: rows of at most 1 MiB, in steps that read a bounded amount", (t) => {
  const context = setUp();
  const { db, stores } = context;
  const start = 1_765_843_200_000;
  stores.create(start);
  const history: Upload[] = [];
  const { below } = random(7);
  for (let n = 0; n < 1200; n++) {
    const records = Array.from({ length: 1 + below(5) }, () => ({ id: `id${below(3000)}`, days: 0, format: 1, sealed: "x".repeat(100 + below(30_000)) }));
    const unique = [...new Map(records.map((record) => [record.id, record])).values()];
    history.push(stores.upload(stores.current(), n, unique, start + n * 0.04 * DAY));
  }
  const now = start + 48 * DAY;
  const before = context.rows().reduce((sum, { bytes }) => sum + bytes, 0);
  let steps = 0;
  while (db.transaction(() => stores.merge(now))) steps++;
  check(history, context, now, [now, now - HISTORY, now - 10 * DAY]);
  const rows = context.rows();
  const size = rows.reduce((sum, { bytes }) => sum + bytes, 0);
  assert.ok(steps > 2 && size < before);
  for (const { bytes } of rows) assert.ok(bytes <= MIB);
  t.diagnostic(`${history.length} uploads, ${(before / MIB).toFixed(1)} MiB in, ${rows.length} rows with ${(size / MIB).toFixed(1)} MiB left, ${steps} steps`);
});

test("a merge ends although the upload it was to end with is gone", () => {
  const { db, stores, rows } = setUp({ answer: 1500, row: 1000, step: 500 });
  const start = 1_765_843_200_000;
  const store = stores.create(start);
  const upload = (size: number, days: number, at = start) =>
    stores.upload(store, stores.last(store).n, [{ id: `id${stores.last(store).n}`, days, format: 1, sealed: "x".repeat(size) }], at);
  for (let n = 0; n < 3; n++) upload(800, 0);
  while (stores.merge(start + 30 * DAY));
  upload(10, 31, start + 1);
  upload(10, 0, start + 25 * DAY);
  stores.merge(start + 30 * DAY + 1);
  const { merge_from, merge_to } = stores.current();
  assert.deepEqual([merge_from, merge_to], [1, 4]);

  const now = start + 32.5 * DAY;
  let steps = 0;
  for (; (stores.due(now) ?? Infinity) <= now; steps++) {
    assert.ok(steps < 20, "the job never ends");
    db.transaction(() => stores.tidy(now));
  }
  assert.deepEqual(rows().map(({ id }) => id), [1, 2, 3, 5]);
});

test("removed and unused stores go away in steps", () => {
  const { db, stores, rows } = setUp({ answer: 1500, row: 1000, step: 500 });
  const now = 1_765_843_200_000;
  const first = stores.create(now);
  const fill = (store = first) => {
    for (let n = 0; n < 30; n++) stores.upload(store, n, [{ id: `id${n}`, days: 0, format: 1, sealed: "x".repeat(100) }], now);
  };
  fill();
  const unused = stores.make(1, "phone", now);
  fill(unused);
  const next = stores.make(1, "mac", now);
  fill(next);
  assert.equal(stores.due(now), now + DAY);
  stores.switchTo(stores.checkSwitch(first.id, 30, next.id, 30, "mac", now), now);
  let steps = 0;
  for (; (stores.due(now) ?? Infinity) <= now; steps++) db.transaction(() => stores.tidy(now));
  assert.ok(steps > 10);
  assert.equal(rows().length, 30);
  assert.equal(db.all("SELECT * FROM store").length, 1);

  const late = stores.make(1, "mac", now);
  stores.upload(late, 0, [{ id: "id", days: 0, format: 1, sealed: "x" }], now);
  assert.throws(() => stores.find(late.id, "mac", now + DAY), /store_changed/);
  while ((stores.due(now + DAY) ?? Infinity) <= now + DAY) stores.tidy(now + DAY);
  assert.equal(db.all("SELECT * FROM store").length, 1);
  assert.equal(rows().length, 30);
});

test("the limit counts what is stored, and merging makes room", () => {
  const { stores } = setUp(undefined, 3000);
  const now = 1_765_843_200_000;
  stores.create(now);
  const upload = (n: number, at: number) => stores.upload(stores.current(), n, [{ id: "same", days: 0, format: 1, sealed: "x".repeat(800) }], at);
  for (let n = 0; n < 3; n++) upload(n, now);
  assert.throws(() => upload(3, now), /full/);
  while (stores.merge(now + 31 * DAY));
  upload(3, now + 31 * DAY);
});
