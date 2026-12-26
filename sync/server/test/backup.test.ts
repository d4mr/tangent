// Section 9.3: random histories of one account with its backups, on the real rules and a bucket in memory. Writing fails and stops anywhere, stores are
// replaced, the database gets lost, and backups are put back. A model that never forgets anything says what must come back.
import assert from "node:assert/strict";
import { test } from "node:test";
import { AccountRules } from "../src/account.ts";
import { Backups, RESTORED, choose, type Bucket } from "../src/backup.ts";
import { DAY, HOUR, MINUTE } from "../src/db.ts";
import { Secrets } from "../src/secrets.ts";
import { HISTORY, Stores, type Upload } from "../src/store.ts";
import { Refusal, type SyncRecord } from "../src/wire.ts";
import { bytes, newDevice, newPassword, newRecovery } from "./client.ts";
import { DAYS, expired, lasting, random, stateAt } from "./histories.ts";
import { openDb } from "./sqlite.ts";

const START = 1_765_843_200_000;
const WAIT = DAY;
const RETRY = 5 * MINUTE;
const SECRETS = new Secrets("a secret that is only used by this test");
const ACCOUNT = bytes(16);
const EMAIL = "ada@example.com";

class Stopped extends Error {}

/** `saved` is the last upload in a complete copy, and -1 without one. */
interface Known { made: number; uploads: Upload[]; saved: number }

class World {
  files = new Map<string, string>();
  calls = { put: 0, get: 0, list: 0, delete: 0 };
  now = START;
  stores = new Map<string, Known>();
  db!: ReturnType<typeof openDb>;
  rules!: AccountRules;
  backups!: Backups;
  /** Decides what goes wrong: before or after the effect of a call to the bucket, or instead of a transaction. */
  trouble: () => "before" | "after" | null = () => null;
  outage = false;
  /** What devices do while a call to the bucket is on its way. */
  meanwhile: () => void = () => {};
  device = newDevice();
  /** What opens the account now, and what opened it when its newest record was written. */
  opens = { password: newPassword(), recovery: newRecovery(), keyProof: bytes(32), key: 1 };
  recorded: World["opens"] | null = null;
  addressTaken = false;
  sizes: { answer: number; row: number; step: number; growth: number };
  /** The least names in one answer of the bucket. Mostly there are three answers. */
  page = 3;
  alarms = 0;

  constructor(sizes = { answer: 1500, row: 1000, step: 8000, growth: 1e9 }) {
    this.sizes = sizes;
    this.#open();
    const { store } = this.rules.create(
      { ...this.opens, account: ACCOUNT, email: EMAIL, device: this.device }, this.now,
    ) as { store: string };
    this.stores.set(store, { made: this.now, uploads: [], saved: -1 });
  }

  #open() {
    this.db = openDb();
    this.rules = new AccountRules(this.db, SECRETS, 1e9);
    this.rules.stores = new Stores(this.db, 1e9, this.sizes);
    this.backups = new Backups({
      db: this.db, rules: this.rules, secrets: SECRETS, bucket: this.#bucket(), wait: WAIT,
      transaction: (work) => {
        if (this.trouble()) throw new Stopped("stopped");
        return this.db.transaction(work);
      },
      claim: async (email) => (assert.equal(email, EMAIL), !this.addressTaken),
    });
  }

  #bucket(): Bucket {
    const call = async <T>(kind: keyof World["calls"], work: () => T, first = true): Promise<T> => {
      this.calls[kind] += 1;
      const trouble = this.outage ? "before" : this.trouble();
      if (trouble === "before") throw new Stopped("stopped");
      const result = work();
      // Nobody is signed in to an account that only just came back, so nothing can happen there.
      if (first && this.rules.exists() && this.current) this.meanwhile();
      if (trouble) throw new Stopped("stopped");
      return result;
    };
    return {
      put: (name, text) => call("put", () => {
        this.files.set(name, text);
        if (name.includes("/account/")) this.recorded = this.opens;
        const [, made, from, to, last] = /\/store\/([^/]+)\/.*\/(\d+)-(\d+)-(\d+)$/.exec(name) ?? [];
        if (from === to) assert.ok(to === undefined || text === "[]", "a file has more in it than its name says");
        if (to !== undefined && to === last) {
          const known = [...this.stores.values()].findLast((store) => store.made === Date.parse(made!));
          // Files are made of whole rows, so there can be a few uploads more.
          const last = (text.split("\n").flatMap((row) => JSON.parse(row)) as Upload[]).at(-1)?.n ?? 0;
          if (known) known.saved = Math.max(known.saved, Number(to), last);
        }
      }),
      get: (name) => call("get", () => (this.files.has(name) ? { text: async () => this.files.get(name)! } : null)),
      list: ({ prefix, cursor }) => call("list", () => {
        const names = [...this.files.keys()].filter((name) => name.startsWith(prefix) && name > (cursor ?? "")).sort();
        const size = Math.max(this.page, Math.ceil(this.files.size / 3));
        const page = names.slice(0, size);
        const truncated = names.length > size;
        return { objects: page.map((key) => ({ key })), truncated, ...(truncated && { cursor: page.at(-1)! }) };
      }, !cursor),
      delete: (names) => call("delete", () => names.forEach((name) => this.files.delete(name))),
    };
  }

  get current() {
    return this.stores.get(this.rules.stores.current().id)!;
  }

  upload(records: SyncRecord[]) {
    const { stores } = this.rules;
    const store = stores.current();
    this.current.uploads.push(this.db.transaction(() => stores.upload(store, stores.last(store).n, records, this.now)));
  }

  /** As the account object does it. Returns false if it has to be tried again later. */
  async alarm(): Promise<boolean> {
    this.alarms += 1;
    this.db.transaction(() => this.rules.tidy(this.now));
    for (const { id } of this.rules.letters(this.now)) this.rules.letterSent(id);
    try {
      await this.backups.step(this.now);
      return true;
    } catch (error) {
      if (!(error instanceof Stopped)) throw error;
      return false;
    }
  }

  due = () => Math.min(this.rules.due(this.now) ?? Infinity, this.backups.due(this.now) ?? Infinity);

  /** Lets time pass, with every alarm on the way. */
  async pass(time: number) {
    const end = this.now + time;
    for (let steps = 0; ; steps++) {
      assert.ok(steps < 20_000, "the alarm never ends");
      const due = Math.max(this.due(), this.now);
      if (due > end) break;
      this.now = due;
      if (!(await this.alarm())) this.now += RETRY;
    }
    this.now = Math.max(this.now, end);
  }

  async restore(moment: number): Promise<string> {
    const run = bytes(8);
    for (let steps = 0; steps < 5000; steps++) {
      const outcome = this.db.transaction(() => this.backups.restore(run, ACCOUNT, moment, this.now));
      if (outcome !== null) return outcome;
      if (!(await this.alarm())) this.now += RETRY;
    }
    assert.fail("the restore never ends");
  }

  downloadAll(): Upload[] {
    const uploads: Upload[] = [];
    const { stores } = this.rules;
    for (let after = 0, more = true; more; after = uploads.at(-1)?.n ?? 0) {
      const answer = stores.download(stores.current(), after);
      uploads.push(...answer.uploads);
      more = answer.more;
    }
    return uploads;
  }

  /** What must come back for a moment: from the last store that was there by then and has a copy, everything that was copied. */
  expected(moment: number): Upload[] | null {
    const store = [...this.stores.values()].filter(({ made, saved }) => made <= moment && saved >= 0).at(-1);
    return store ? store.uploads.filter(({ n, at }) => n <= store.saved && at <= moment) : null;
  }

  /** Puts a moment back, and checks what's there and that nothing else changed. */
  async checkRestore(moment: number) {
    const before = this.rules.exists() ? this.#facts() : null;
    const { opens } = this;
    const { id } = before ? this.rules.stores.current() : { id: null };
    const outcome = await this.restore(moment);
    const expected = this.expected(moment);
    if (before && this.opens === opens) assert.deepEqual(this.#facts(), before, "the account stays as it is");
    // An account that comes back without having stored anything is complete too.
    if (!expected) return assert.ok(outcome !== RESTORED || (!before && this.downloadAll().length === 0));
    assert.equal(outcome, RESTORED);
    const store = this.rules.stores.current();
    assert.notEqual(store.id, id);
    assert.ok(store.key <= this.opens.key, "nobody has a later key");
    assert.deepEqual(stateAt(lasting(this.downloadAll()), moment, this.now), stateAt(lasting(expected), moment, this.now), `the state ${(this.now - moment) / DAY} days ago`);
    const rows = this.db.all<{ bytes: number; total: number; id: number }>("SELECT * FROM upload WHERE id > ? AND id < ? ORDER BY id", store.slot * 2 ** 40, (store.slot + 1) * 2 ** 40);
    assert.equal(rows.at(-1)?.total ?? 0, rows.reduce((sum, { bytes }) => sum + bytes, 0));
    this.stores.set(store.id, { made: store.made, uploads: expected, saved: -1 });
  }

  #facts() {
    const { previous, ...facts } = JSON.parse(this.db.all<{ facts: string }>("SELECT facts FROM account")[0]!.facts);
    return facts;
  }

  lose() {
    this.#open();
    if (this.recorded) this.opens = this.recorded;
  }

  /** Signs in as after a loss: no device is known, so the password isn't enough. */
  signInAgain() {
    const signIn = (proofs: object) =>
      this.db.transaction(() => this.rules.signIn({ email: EMAIL, proofs, device: this.device, wait: 0 }, this.now)) as { key: number; lock: string };
    assert.throws(() => this.rules.currentStore({ who: this.device }, this.now), (error: Refusal) => error.reply.body.error === "signed_out");
    const { password, recovery, key: current } = this.opens;
    assert.throws(() => signIn({ password: password.login }), (error: Refusal) => error.reply.body.error === "code_needed");
    const { key, lock } = signIn({ password: password.login, recovery: recovery.login });
    assert.deepEqual([key, lock], [current, password.lock]);
  }

  /** Replaces the master key as a device does it, with everything that's in the store. Returns false if it isn't allowed yet. */
  replaceKey(): boolean {
    const who = this.device;
    const { stores } = this.rules;
    const state = [...stateAt(this.downloadAll(), Infinity, this.now)];
    const days = new Map(this.downloadAll().flatMap(({ records }) => records.map((record) => [record.id, record.days] as const)));
    const old = this.opens;
    const { password, recovery, keyProof, key } = { password: newPassword(), recovery: newRecovery(), keyProof: bytes(32), key: old.key + 1 };
    try {
      this.db.transaction(() => {
        const from = stores.current();
        const { store: to } = this.rules.makeStore({ who, key }, this.now) as { store: string };
        const uploads = state.length === 0 ? [] : [stores.upload(stores.find(to, who.id, this.now), 0, state.map(([id, sealed]) => ({ id, sealed, days: days.get(id)! })), this.now)];
        this.rules.switchStore({
          who, from: from.id, after: stores.last(from).n, to, last: uploads.length,
          newKey: {
            proofs: { password: old.password.login, recovery: old.recovery.login }, password, recovery, keyProof, oldKeyProof: old.keyProof,
            oldKeys: Array.from({ length: old.key }, (_, index) => ({ key: index + 1, sealed: bytes(60) })),
          },
        }, this.now);
        this.stores.set(to, { made: stores.current().made, uploads, saved: -1 });
      });
    } catch (error) {
      if (error instanceof Refusal) return false;
      throw error;
    }
    this.opens = { password, recovery, keyProof, key };
    return true;
  }
}

/** The values in everything that's stored under a name or in the database. */
const values = (uploads: Upload[]) => uploads.flatMap(({ records }) => records.map(({ id, sealed }) => `${id} ${sealed}`));
const inBucket = (world: World) =>
  new Set([...world.files].filter(([name]) => name.includes("/store/")).flatMap(([, text]) => text.split("\n").flatMap((row) => values(JSON.parse(row)))));
const inDatabase = (world: World) =>
  new Set(world.db.all<{ body: string }>("SELECT body FROM upload").flatMap(({ body }) => values(JSON.parse(body))));

test("what was stored comes back as it was at any moment of the last 30 days", async (t) => {
  const count = { restores: 0, losses: 0, keys: 0, stopped: 0, meanwhile: 0, parts: 0, deleted: 0 };
  const rounds = Number(process.env.BACKUP_ROUNDS ?? 300);
  const firstSeed = Number(process.env.BACKUP_SEED ?? 1);
  for (let seed = firstSeed; seed < firstSeed + rounds; seed++) {
    const { next, below, pick } = random(seed);
    const world = new World({ answer: 1500, row: 1000, step: pick([300, 1000, 8000]), growth: pick([500, 5000, 1e9]) });
    const risk = pick([0, 0, 0.02, 0.2]);
    world.trouble = () => (next() < risk ? (count.stopped++, pick(["before", "after"] as const)) : null);
    const ids = Array.from({ length: 4 + below(15) }, (_, index) => ({ id: `id${index}`, days: pick(DAYS) }));
    const gone = new Map<string, number>();
    let written = 0;
    const upload = () => {
      const chosen = ids.filter(() => next() < 0.2);
      world.upload((chosen.length > 0 ? chosen : [pick(ids)]).map((each) => ({ ...each, sealed: `${++written} ${"x".repeat(below(60))}` })));
    };
    const replaceKey = () => void (world.replaceKey() && count.keys++);
    const busy = pick([0, 0, 0.05, 0.3]);
    world.meanwhile = () => {
      if (next() >= busy) return;
      count.meanwhile++;
      world.now += 1;
      if (next() < 0.7) upload();
      else replaceKey();
    };
    try {
      for (let event = 0; event < 50; event++) {
        world.now += 1; // Stores are told apart by when they were made.
        const kind = next();
        if (kind < 0.5) {
          upload();
        } else if (kind < 0.8) {
          await world.pass(Math.floor(next() * pick([0.01, 1, 5, 40]) * DAY));
        } else if (kind < 0.84) {
          // The bucket can't be reached for a while. What's waiting is only late.
          world.outage = true;
          await world.pass(Math.floor(next() * 3 * DAY));
          world.outage = false;
          await world.pass(RETRY * 2);
        } else if (kind < 0.89) {
          replaceKey();
        } else {
          const start = Math.max(world.now - HISTORY, START);
          const recent = world.current.uploads.map(({ at }) => at).filter((at) => at >= start);
          const moment = pick([world.now, start, start + Math.floor(next() * (world.now - start)), ...recent.slice(-3), ...recent.slice(0, 1).map((at) => at - 1)]);
          const lost = kind > 0.95;
          if (lost) {
            const { meanwhile } = world;
            world.meanwhile = () => {};
            await world.pass(0);
            world.meanwhile = meanwhile;
            if (world.recorded === null) continue; // It's lost before anything was ever written.
            const { uploads, saved, made } = world.current;
            // What's past its days can be gone before it's copied.
            const late = uploads.filter(({ n, at, records }) =>
              n > saved && Math.max(at, made) <= world.now - WAIT && !records.every((record) => expired(record, at, world.now)));
            if (risk === 0) assert.deepEqual([late, world.recorded], [[], world.opens], "an upload waits for a day at most, and the account not at all");
            count.losses++;
            world.lose();
          }
          await world.checkRestore(Math.max(moment, lost ? start : 0));
          if (lost) {
            // Without a store from then, there's still the account, with an empty one.
            const { id, made } = world.rules.stores.current();
            if (!world.stores.has(id)) world.stores.set(id, { made, uploads: [], saved: -1 });
            world.signInAgain();
          }
          count.restores++;
        }
        // Nothing stays much longer in the bucket than on the server.
        const there = inDatabase(world);
        const copied = inBucket(world);
        for (const value of there) gone.delete(value);
        for (const value of copied) if (!there.has(value) && !gone.has(value)) gone.set(value, world.now);
        if (risk === 0) for (const value of copied) assert.ok((gone.get(value) ?? Infinity) > world.now - 65 * DAY, "it's in a backup long after it was removed");
        count.parts = Math.max(count.parts, [...world.files.keys()].filter((name) => name.includes("/store/")).length);
      }
      // Once nothing happens any more, one copy of what's there is left, and nothing wakes the account.
      world.trouble = () => null;
      world.meanwhile = () => {};
      await world.pass(500 * DAY);
      assert.equal(world.backups.due(world.now), null);
      const calls = { ...world.calls };
      await world.pass(500 * DAY);
      assert.deepEqual(world.calls, calls, "an idle account costs nothing");
      assert.deepEqual(inBucket(world), inDatabase(world));
      assert.equal(new Set([...world.files.keys()].filter((name) => name.includes("/store/")).map((name) => name.split("/").slice(0, 5).join("/"))).size, 1);
      assert.equal([...world.files.keys()].filter((name) => name.includes("/account/")).length, 1);
      count.deleted += world.calls.delete;
      const other = `${ACCOUNT}x/account/1`;
      world.files.set(other, "");
      await world.backups.erase(ACCOUNT);
      assert.deepEqual([...world.files.keys()], [other]);
    } catch (error) {
      throw new Error(`seed ${seed}`, { cause: error });
    }
  }
  t.diagnostic(`${rounds} histories, ${count.restores} restores, ${count.losses} of them after losing everything, ${count.keys} new master keys, stopped ${count.stopped} times, something else happened ${count.meanwhile} times, up to ${count.parts} files at a time`);
  if (rounds >= 300) for (const each of Object.values(count)) assert.ok(each > 20);
});

test("what it costs", async (t) => {
  const { below } = random(5);
  const world = new World({ answer: 2 ** 20, row: 2 ** 20, step: 8 * 2 ** 20, growth: 8 * 2 ** 20 });
  world.page = 1000;
  const day = async () => {
    for (let n = 0; n < 40; n++) {
      world.upload(Array.from({ length: 5 }, () => ({ id: `id${below(5000)}`, days: 0, sealed: "x".repeat(300 + below(400)) })));
      await world.pass(DAY / 40);
    }
  };
  for (let n = 0; n < 90; n++) await day();
  const { calls } = world;
  const before = { ...calls };
  const { alarms } = world;
  for (let n = 0; n < 30; n++) await day();
  const month = { put: calls.put - before.put, list: calls.list - before.list, delete: calls.delete - before.delete, get: calls.get - before.get };
  const runs = world.alarms - alarms;
  const size = [...world.files.values()].reduce((sum, text) => sum + text.length, 0) / world.rules.stores.last(world.rules.stores.current()).total;
  t.diagnostic(`an account used every day: ${JSON.stringify(month)} calls and ${runs} alarms a month, and ${size.toFixed(1)} times the size of its store`);
  assert.ok(month.put + month.list <= 40 && runs <= 130 && month.get === 0 && size < 4);
});

test("a file that's missing or damaged ends the restore, and the store stays as it is", async () => {
  for (const damage of ["missing", "cut off"]) {
    const world = new World({ answer: 1500, row: 1000, step: 300, growth: 1e9 });
    for (let n = 0; n < 12; n++) world.upload([{ id: `id${n}`, days: 0, sealed: "x".repeat(100) }]);
    await world.pass(2 * DAY);
    const names = [...world.files.keys()].filter((name) => name.includes("/store/"));
    assert.ok(names.length > 2);
    const { id } = world.rules.stores.current();
    const name = names.at(-2)!;
    const get = world.files.get(name)!;
    const real = world.files.get.bind(world.files);
    // It's still listed, as if R2 had lost only what's in it.
    world.files.get = (asked) => (asked === name ? (damage === "missing" ? undefined : get.slice(0, -5)) : real(asked));
    if (damage === "missing") world.files.has = (asked) => asked !== name;
    assert.match(await world.restore(world.now), /missing or damaged/);
    assert.equal(world.rules.stores.current().id, id);
    await world.pass(2 * DAY);
    assert.equal(world.db.all("SELECT * FROM store").length, 1, "what was written is removed");
  }
});

test("uploads that the server lost come back, also after the damaged store was copied", async () => {
  const world = new World();
  const upload = (n: number) => world.upload([{ id: `id${n}`, days: 0, sealed: `${n}` }]);
  for (let n = 0; n < 10; n++) upload(n);
  await world.pass(2 * DAY);
  const before = world.now;
  await world.pass(MINUTE);
  world.db.run("DELETE FROM upload WHERE id > 4");
  await world.pass(20 * DAY);
  assert.equal(new Set([...world.files.keys()].map((name) => name.split("/")[3])).size, 3, "one name of the account, and two copies");
  assert.equal(await world.restore(before), RESTORED);
  assert.deepEqual(values(world.downloadAll()), Array.from({ length: 10 }, (_, n) => `id${n} ${n}`));
});

test("asking again in the same run tells how it's going, and a new run starts over", async () => {
  const world = new World({ answer: 1500, row: 1000, step: 300, growth: 1e9 });
  for (let n = 0; n < 12; n++) world.upload([{ id: `id${n}`, days: 0, sealed: "x".repeat(100) }]);
  await world.pass(HOUR);
  const ask = (run: string) => world.backups.restore(run, ACCOUNT, world.now, world.now);
  const { id } = world.rules.stores.current();
  assert.equal(ask("one"), null);
  for (let n = 0; n < 6; n++) await world.alarm();
  assert.equal(ask("one"), null);
  assert.equal(ask("two"), null);
  assert.equal(world.rules.stores.current().id, id);
  for (let n = 0; n < 60; n++) await world.alarm();
  const restored = world.rules.stores.current().id;
  assert.notEqual(restored, id);
  assert.equal(ask("two"), RESTORED);
  await world.pass(HOUR);
  assert.equal(world.rules.stores.current().id, restored, "a finished run doesn't start again");
});

test("a restore that's asked for during a step isn't forgotten", async () => {
  const world = new World();
  world.upload([{ id: "id", days: 0, sealed: "x" }]);
  await world.pass(HOUR);
  const { id } = world.rules.stores.current();
  world.now += DAY;
  world.meanwhile = () => {
    world.meanwhile = () => {};
    assert.equal(world.backups.restore("late", ACCOUNT, world.now, world.now), null);
  };
  await world.pass(HOUR);
  assert.notEqual(world.rules.stores.current().id, id);
  assert.equal(world.backups.restore("late", ACCOUNT, world.now, world.now), RESTORED);
});

test("the file of an empty store stays empty when the first upload comes before it's written", async () => {
  const world = new World();
  await world.pass(HOUR);
  world.outage = true;
  await world.pass(DAY);
  world.upload([{ id: "id", days: 0, sealed: "x" }]);
  world.outage = false;
  await world.pass(2 * DAY);
  const files = [...world.files].filter(([name]) => name.includes("/store/")).map(([name, text]) => [name.split("/").at(-1), JSON.parse(text).length]);
  assert.deepEqual(files, [["0-0-0", 0], ["0-1-1", 1]]);
});

test("a restore ends although devices never stop uploading", async () => {
  const world = new World();
  const upload = () => world.upload([{ id: "id", days: 0, sealed: "x" }]);
  upload();
  await world.pass(2 * DAY);
  const before = world.downloadAll();
  const moment = world.now;
  world.meanwhile = () => {
    world.now += 1;
    upload();
  };
  world.meanwhile();
  assert.equal(await world.restore(moment), RESTORED);
  assert.deepEqual(world.downloadAll(), before);
});

test("stores are told apart if they're made in the same millisecond, or the clock went back", async () => {
  const world = new World();
  const upload = (sealed: string) => {
    const { stores } = world.rules;
    stores.upload(stores.current(), stores.last(stores.current()).n, [{ id: "id", days: 0, sealed }], world.now);
  };
  const restored = async (moment: number) => {
    assert.equal(await world.restore(moment), RESTORED);
    return stateAt(world.downloadAll(), Infinity, world.now).get("id");
  };
  upload("first");
  await world.pass(20 * DAY); // a new device may not replace the master key
  const before = world.now;
  world.now += HOUR;
  assert.ok(world.replaceKey());
  upload("second");
  assert.equal(await restored(before), "first");
  await world.pass(HOUR);
  upload("third");
  await world.pass(2 * DAY);
  assert.equal(await restored(before + 3 * HOUR), "third");

  // An account that was lost only knows from the bucket how old its stores were.
  const moment = world.now;
  world.lose();
  world.now -= 10 * DAY;
  assert.equal(await restored(moment), "third");
  upload("fourth");
  await world.pass(20 * DAY);
  assert.equal(await restored(world.now), "fourth");
});

test("an account whose address is someone else's by now doesn't come back", async () => {
  const world = new World();
  world.upload([{ id: "id", days: 0, sealed: "x" }]);
  await world.pass(2 * DAY);
  const { size } = world.files;
  world.lose();
  world.addressTaken = true;
  assert.match(await world.restore(world.now), /address/);
  assert.equal(world.rules.exists(), false);
  assert.equal(world.backups.due(world.now), null);
  assert.equal(world.files.size, size);
});

test("a part without those before it is never used, and one more part never makes it worse", () => {
  const at = new Date(START).toISOString();
  const { below, pick } = random(9);
  const name = (from: number, to: number, last: number) => `a/store/${at}/${at}/1/${from}-${to}-${last}`;
  const parts = (files: string[]) => files.map((file) => file.split("/").at(-1)!.split("-").map(Number) as [number, number, number]);
  const reach = (names: string[]) => choose(names, START)?.files ?? [];
  assert.deepEqual(reach([name(5, 9, 10), name(5, 8, 8), name(0, 5, 5)]), [name(0, 5, 5), name(5, 8, 8)]);
  assert.deepEqual(reach([name(9, 10, 10), name(5, 8, 8), name(0, 5, 5)]), [name(0, 5, 5), name(5, 8, 8)]);
  for (let round = 0; round < 3000; round++) {
    const names: string[] = [];
    let before = 0;
    for (let n = 0; n < 12; n++) {
      const from = pick([0, before, below(10)]);
      const to = from + 1 + below(4);
      names.splice(below(names.length + 1), 0, name(from, to, to + pick([0, 0, 1, 3])));
      const chosen = parts(reach(names));
      assert.ok(chosen.every(([from], index) => from === (chosen[index - 1]?.[1] ?? 0)), "there's a gap");
      const [, until, last] = chosen.at(-1) ?? [0, 0, 0];
      assert.ok(until === last && until >= before, "it knew more before");
      before = until;
    }
  }
});
