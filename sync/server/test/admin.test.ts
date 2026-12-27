// The dashboard: the row that each account writes about itself, what an account tells about itself, and who gets to see any of it.
import assert from "node:assert/strict";
import { createHmac, generateKeyPairSync, sign, type KeyObject } from "node:crypto";
import { after, before, beforeEach, describe, test } from "node:test";
import type { D1Database } from "@cloudflare/workers-types";
import { AccountRules } from "../src/account.ts";
import { checkAccess, closed } from "../src/admin/access.ts";
import { HOUR, MIB, MINUTE } from "../src/db.ts";
import { Secrets } from "../src/secrets.ts";
import type { Upload } from "../src/store.ts";
import type { Hour } from "../src/summary.ts";
import { Client, DAY, bytes, fails, newDevice, newEmail, newPassword, newRecovery, ok, openSocket, record, type Account } from "./client.ts";
import { startServer, type TestServer } from "./server.ts";
import { openDb } from "./sqlite.ts";

// Cloudflare Access, as far as the dashboard sees it

const TEAM = "example.cloudflareaccess.com";
const AUDIENCE = "a".repeat(64);
const pair = () => generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = (kid: string, key: KeyObject) => ({ ...key.export({ format: "jwk" }), kid, alg: "RS256", use: "sig" });
const [ours, theirs] = [pair(), pair()];
const certs = () => ({ keys: [jwk("one", ours.publicKey)] });

const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
const claims = (now = Date.now()) => {
  const time = Math.floor(now / 1000);
  return { iss: `https://${TEAM}`, aud: [AUDIENCE], iat: time, nbf: time, exp: time + 600, type: "app" };
};
function token(change: object = {}, { header = {}, key = ours.privateKey }: { header?: object; key?: KeyObject } = {}): string {
  const text = `${part({ alg: "RS256", kid: "one", typ: "JWT", ...header })}.${part({ ...claims(), ...change })}`;
  return `${text}.${sign("sha256", Buffer.from(text), key).toString("base64url")}`;
}
const seconds = (from: number) => Math.floor(Date.now() / 1000) + from;
/** Each is wrong in one way only. */
const BAD: Record<string, () => string> = {
  "that isn't one": () => "nonsense",
  "with parts that aren't JSON": () => "a.b.c",
  "with a part too many": () => `${token()}.x`,
  "without a signature": () => `${token().split(".").slice(0, 2).join(".")}.`,
  "that says it needs no signature": () => `${part({ alg: "none", kid: "one" })}.${part(claims())}.`,
  "signed with the public key as if it were a password": () => {
    const text = `${part({ alg: "HS256", kid: "one" })}.${part(claims())}`;
    return `${text}.${createHmac("sha256", ours.publicKey.export({ type: "spki", format: "pem" })).update(text).digest("base64url")}`;
  },
  "signed by someone else": () => token({}, { key: theirs.privateKey }),
  "with a key that Access doesn't have": () => token({}, { header: { kid: "two" }, key: theirs.privateKey }),
  "that was changed": () => {
    const [head, , signature] = token({ exp: seconds(-600) }).split(".");
    return [head, part(claims()), signature].join(".");
  },
  "for another application": () => token({ aud: ["b".repeat(64)] }),
  "for no application": () => token({ aud: undefined }),
  "from another team": () => token({ iss: "https://other.cloudflareaccess.com" }),
  "that has expired": () => token({ exp: seconds(-60) }),
  "that never expires": () => token({ exp: undefined }),
  "that isn't valid yet": () => token({ nbf: seconds(300) }),
};

describe("Cloudflare Access", () => {
  const env = { ACCESS_TEAM_DOMAIN: TEAM, ACCESS_AUD: AUDIENCE };
  const request = (jwt?: string) => new Request("https://admin.example.com/", { headers: jwt ? { "cf-access-jwt-assertion": jwt } : {} });
  /** Runs with these keys at Access, and returns how often they were fetched. */
  async function having(answer: () => Response, work: () => Promise<void>): Promise<number> {
    const { fetch } = globalThis;
    let calls = 0;
    globalThis.fetch = (async (url: string) => {
      assert.equal(String(url), `https://${TEAM}/cdn-cgi/access/certs`);
      calls += 1;
      return answer();
    }) as typeof fetch;
    try {
      await work();
    } finally {
      globalThis.fetch = fetch;
    }
    return calls;
  }

  test("keeps the keys for a while, and looks again for a new one", async () => {
    // Each part starts long after the one before, so that nothing is remembered from it.
    let now = Date.now() + DAY;
    let keys = [jwk("one", ours.publicKey)];
    const check = (jwt: string) => checkAccess(request(jwt), env, now);
    const at = (kid: string, key = ours) => token({ nbf: 0, exp: seconds(30 * 86_400) }, { header: { kid }, key: key.privateKey });
    assert.equal(await having(() => Response.json({ keys }), async () => {
      for (let tries = 0; tries < 5; tries++) await check(at("one"));
    }), 1);
    keys = [jwk("two", theirs.publicKey)];
    assert.equal(await having(() => Response.json({ keys }), async () => {
      // Nobody can make it ask Access all the time.
      for (let tries = 0; tries < 5; tries++) await assert.rejects(check(at("two", theirs)), /denied/);
      now += 61_000;
      await check(at("two", theirs));
      await assert.rejects(check(at("one")), /denied/);
    }), 1);
    now += 11 * MINUTE;
    await having(() => new Response(null, { status: 500 }), () => assert.rejects(check(at("two", theirs))));
    await having(() => new Response(null, { status: 302, headers: { location: "https://example.com" } }), () => assert.rejects(check(at("two", theirs))));
  });

  test("lets nobody in if it isn't set up", async () => {
    const reported: unknown[] = [];
    const check = closed((...input) => checkAccess(...input), (error) => reported.push(error));
    const wrong = [{}, { ACCESS_AUD: AUDIENCE }, { ACCESS_TEAM_DOMAIN: TEAM }, { ACCESS_TEAM_DOMAIN: "", ACCESS_AUD: "" },
      { ...env, ACCESS_TEAM_DOMAIN: "evil.example.com" }, { ...env, ACCESS_TEAM_DOMAIN: `evil.example.com/${TEAM}` }];
    const calls = await having(() => Response.json(certs()), async () => {
      for (const env of wrong) {
        await assert.rejects(check(request(token()), env), /denied/);
        await assert.rejects(check(request(), env), /denied/);
      }
    });
    assert.deepEqual([calls, reported.length], [0, 2 * wrong.length]);
  });
});

test("an hour's uploads are counted from the store itself, also in rows with several", () => {
  const db = openDb();
  const secrets = new Secrets("0123456789abcdef0123456789abcdef");
  const rules = new AccountRules(db, secrets, 500 * MIB);
  const now = Date.UTC(2026, 11, 23, 10, 40);
  const email = "ada@example.com";
  const device = newDevice();
  const made = now - 40 * DAY;
  assert.equal(rules.stats(now), null);
  rules.create({ account: bytes(16), email, password: newPassword(), recovery: newRecovery(), keyProof: bytes(32), device }, made);
  const store = rules.stores.current();
  const hour = now - 40 * MINUTE;
  const upload = (n: number, at: number, records: number): Upload => ({ n, at, records: Array.from({ length: records }, () => record()) });
  const size = (upload: Upload) => JSON.stringify([upload]).length;
  const uploads = [
    upload(1, now - 3 * DAY, 4), upload(2, hour - 23 * HOUR - 1, 1), upload(3, hour - 23 * HOUR, 2), upload(4, hour - 1, 3), upload(5, hour, 1), upload(6, now, 5),
  ];
  // Two rows with several uploads each, the way a backup puts them back. The first one began before these 24 hours.
  rules.stores.append(store, uploads.slice(0, 3));
  rules.stores.append(store, uploads.slice(3, 5));
  rules.stores.append(store, uploads.slice(5));
  const { hours, ...stats } = rules.stats(now)!;
  assert.deepEqual(hours.map(({ hour }) => hour), Array.from({ length: 24 }, (_, i) => hour - (23 - i) * HOUR));
  const [, , third, fourth, fifth, sixth] = uploads;
  assert.deepEqual(hours.filter(({ uploads }) => uploads > 0), [
    { hour: hour - 23 * HOUR, uploads: 1, bytes: size(third!), records: 2 },
    { hour: hour - HOUR, uploads: 1, bytes: size(fourth!), records: 3 },
    { hour, uploads: 2, bytes: size(fifth!) + size(sixth!), records: 6 },
  ]);
  assert.deepEqual([stats.uploadCount, stats.lastUploadAt, stats.createdAt, stats.storeLimitBytes], [6, now, made, 500 * MIB]);

  // An account from before that was noted.
  db.run("UPDATE account SET facts = json_remove(facts, '$.created')");
  assert.equal(rules.summary(now)!.createdAt, made);
});

describe("with a dashboard", () => {
  let server: TestServer;
  let client: Client;
  let db: D1Database;
  before(async () => {
    server = await startServer({ admin: { team: TEAM, audience: AUDIENCE, certs } });
    client = new Client(server);
    db = await server.miniflare!.getD1Database("ADMIN_DB", "server") as unknown as D1Database;
  });
  beforeEach(async () => {
    await server.hook("clock", { ahead: 0 });
    await server.hook("index", { broken: false, slow: 0 });
  });
  after(() => server.stop());

  const pause = (time: number) => new Promise((done) => setTimeout(done, time));
  const inspect = (account: Account) => server.hook("inspect", { account: account.id });
  const unload = (account: Account) => server.miniflare!.unsafeEvictDurableObject("server", "AccountObject", { name: account.id, webSockets: "hibernate" });
  const row = (account: Account) => db.prepare("SELECT * FROM accounts_summary WHERE account_id = ?").bind(account.id).first<any>();
  /** The row once these are in it. Nothing waits for it to be written. */
  async function rowWith(account: Account, wanted: object): Promise<any> {
    let found: any;
    for (const end = Date.now() + 5000; Date.now() < end; await pause(20)) {
      found = await row(account);
      if (found && Object.entries(wanted).every(([name, value]) => found[name] === value)) return found;
    }
    assert.fail(`${JSON.stringify(wanted)} isn't in the row: ${JSON.stringify(found)}`);
  }
  /** Long enough for a write to arrive that shouldn't be there. */
  const settled = async (account: Account) => (await pause(150), row(account));
  const close = (time: number, expected: number) => assert.ok(Math.abs(time - expected) < 10_000, `${time - expected} ms off`);

  const ask = async (path: string, { jwt = token(), ...init }: RequestInit & { jwt?: string } = {}) => {
    const worker = await server.miniflare!.getWorker("admin");
    const headers = { ...(jwt && { "cf-access-jwt-assertion": jwt }), ...(init.headers as Record<string, string>) };
    const response = await worker.fetch(`https://admin.example.com${path}`, { ...init, headers } as object);
    return { status: response.status, headers: response.headers, text: await response.text() };
  };
  const get = async (path: string) => {
    const { status, text } = await ask(path);
    assert.equal(status, 200, text);
    return JSON.parse(text);
  };
  const post = (ids: unknown, headers = { "content-type": "application/json" }) => ask("/api/backfill", { method: "POST", body: JSON.stringify({ ids }), headers });

  describe("an account's row", () => {
    test("follows it from signing up to erasing", async () => {
      const account = await client.signUp();
      const made = Date.now();
      const first = await rowWith(account, { email: account.email, device_count: 1, store_bytes: 0, upload_count: 0, last_upload_at: null });
      for (const time of [first.created_at, first.last_active_at, first.updated_at]) close(time, made);
      assert.deepEqual(Object.keys(first).sort(), [
        "account_id", "created_at", "device_count", "email", "last_active_at", "last_upload_at", "store_bytes", "updated_at", "upload_count",
      ]);

      const phone = await account.addDevice();
      await rowWith(account, { device_count: 2 });
      ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
      await rowWith(account, { device_count: 1 });

      await server.hook("clock", { ahead: 8 * DAY });
      const email = newEmail();
      ok(await account.as(account.device, "POST", "/v1/account/email", {
        proofs: { password: account.password.login, recovery: account.recovery.login }, email, new_code: await client.code(email, "new-address"),
      }));
      const changed = await rowWith(account, { email });
      assert.equal(changed.created_at, first.created_at);
      close(changed.last_active_at, made + 8 * DAY);

      ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
      assert.notEqual(await settled(account), null); // It can still be kept for a week.
      await server.hook("clock", { ahead: 15.01 * DAY });
      await server.hook("alarm", { account: account.id });
      assert.deepEqual((await inspect(account)).tables, []);
      assert.equal(await settled(account), null);
    });

    test("gets a new address when a week has passed since it was asked for", async () => {
      const account = await client.signUp();
      await server.hook("clock", { ahead: 8 * DAY });
      const email = newEmail();
      ok(await account.as(account.device, "POST", "/v1/account/email", {
        proofs: { password: account.password.login }, email, new_code: await client.code(email, "new-address"),
      }));
      assert.equal((await settled(account)).email, account.email);
      await server.hook("clock", { ahead: 15.01 * DAY });
      await server.hook("alarm", { account: account.id });
      await rowWith(account, { email });
    });

    test("is written every 15 minutes at most while a device syncs, and has everything after the alarm", async () => {
      const account = await client.signUp();
      const { updated_at } = await rowWith(account, { upload_count: 0 });
      let last = 0;
      const upload = async () => { ({ n: last } = ok(await account.upload(last, [record()]))); };
      await upload();
      ok(await account.download());
      assert.equal((await settled(account)).updated_at, updated_at);

      await server.hook("clock", { ahead: 16 * MINUTE });
      await upload();
      const { uploads } = await inspect(account);
      const second = await rowWith(account, { upload_count: 2, store_bytes: uploads.at(-1).total });
      close(second.last_upload_at, Date.now() + 16 * MINUTE);
      for (let more = 0; more < 5; more++) await upload();
      assert.deepEqual(await settled(account), second);

      // Reading is using it too, but someone who isn't signed in doesn't use it.
      await server.hook("clock", { ahead: 40 * MINUTE });
      fails(await account.download(0, { device: newDevice() }), "signed_out");
      ok(await client.post("/v1/salts", { email: account.email }));
      assert.deepEqual(await settled(account), second);
      ok(await account.download());
      const third = await rowWith(account, { upload_count: 7 });
      close(third.last_active_at, Date.now() + 40 * MINUTE);
      await server.hook("clock", { ahead: 60 * MINUTE });
      const { socket } = await openSocket(account);
      close((await settled(account)).last_active_at, Date.now() + 60 * MINUTE);
      socket.close();

      await upload();
      assert.equal((await settled(account)).upload_count, 7);
      await server.hook("clock", { ahead: 25 * HOUR + 60 * MINUTE });
      await server.hook("alarm", { account: account.id });
      const final = await rowWith(account, { upload_count: 8 });
      close(final.last_active_at, Date.now() + 60 * MINUTE); // The alarm isn't a device.
    });

    test("is written no more often when the object is unloaded between calls", async () => {
      const account = await client.signUp();
      const first = await rowWith(account, { upload_count: 0 });
      ok(await account.upload(0, [record()]));
      await unload(account);
      await server.hook("clock", { ahead: 14 * MINUTE });
      ok(await account.upload(1, [record()]));
      assert.deepEqual(await settled(account), first);
      // The object stays loaded, and what counts is how old the row is, not when it was looked at.
      await server.hook("clock", { ahead: 16 * MINUTE });
      ok(await account.download());
      close((await rowWith(account, { upload_count: 2 })).updated_at, Date.now() + 16 * MINUTE);

      await unload(account);
      await account.addDevice();
      await rowWith(account, { device_count: 2 });
      await unload(account);
      await server.hook("clock", { ahead: 32 * MINUTE });
      ok(await account.upload(2, [record()]));
      close((await rowWith(account, { upload_count: 3 })).updated_at, Date.now() + 32 * MINUTE);

      await unload(account);
      await db.prepare("DELETE FROM accounts_summary WHERE account_id = ?").bind(account.id).run();
      ok(await account.download());
      await rowWith(account, { upload_count: 3, device_count: 2 });
    });

    test("doesn't miss a change of the account behind a device that syncs", async () => {
      const account = await client.signUp();
      await rowWith(account, { device_count: 1 });
      // The upload's write waits for the first sign-in's, and the second sign-in needs it to happen.
      await server.hook("index", { broken: false, slow: 300 });
      await account.addDevice();
      ok(await account.upload(0, [record()]));
      await account.addDevice();
      await rowWith(account, { device_count: 3, upload_count: 1 });

      for (const [left, between] of [[2, async () => {}], [1, () => unload(account)]] as const) {
        await server.hook("index", { broken: true, slow: 0 });
        const { devices } = (await inspect(account)).facts;
        const { id } = devices.find((device: any) => device.out === null && device.id !== account.device.id);
        ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [id], proofs: { password: account.password.login } }));
        assert.equal((await settled(account)).device_count, left + 1);
        await between();
        await server.hook("index", { broken: false, slow: 0 });
        ok(await account.download());
        await rowWith(account, { device_count: left });
      }
    });

    test("holds nobody up, and nothing breaks without its database", async () => {
      const account = await client.signUp();
      await rowWith(account, { upload_count: 0 });
      await server.hook("clock", { ahead: 20 * MINUTE });
      await server.hook("index", { broken: false, slow: 1500 });
      const start = performance.now();
      ok(await account.upload(0, [record()]));
      const phone = await account.addDevice();
      ok(await account.as(phone, "GET", "/v1/account"));
      assert.ok(performance.now() - start < 1000);
      assert.equal((await row(account)).upload_count, 0);
      await rowWith(account, { upload_count: 1, device_count: 2 });

      await server.hook("index", { broken: true, slow: 0 });
      const other = await client.signUp();
      await server.hook("clock", { ahead: 40 * MINUTE });
      ok(await other.upload(0, [record()]));
      const mac = await other.addDevice("Ada's iMac");
      ok(await other.as(other.device, "POST", "/v1/devices/sign-out", { devices: [mac.id], proofs: { password: other.password.login } }));
      await server.hook("clock", { ahead: 26 * HOUR });
      await server.hook("alarm", { account: other.id });
      assert.equal(ok(await other.download()).uploads.length, 1);
      assert.equal(await settled(other), null);
      const logs = server.logs.join("\n");
      assert.match(logs, /indexing failed: Error/);
      for (const text of [other.email, other.id, "no database today"]) assert.ok(!logs.includes(text));

      // The dashboard can still ask the account itself, and that makes up for it.
      assert.equal((await get(`/api/accounts/${other.id}`)).uploadCount, 1);
      await server.hook("index", { broken: false, slow: 0 });
      await get(`/api/accounts/${other.id}`);
      await rowWith(other, { upload_count: 1, device_count: 1 });
    });

    test("is erased with the account, whatever happens", async () => {
      const account = await client.signUp();
      ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
      await rowWith(account, { device_count: 1 });
      await server.hook("clock", { ahead: 7.01 * DAY });
      await server.hook("index", { broken: true, slow: 0 });
      await server.hook("alarm", { account: account.id });
      // Nobody else would remember that there's a row, so the account isn't gone before it is.
      assert.ok((await inspect(account)).tables.includes("account"));
      await server.hook("index", { broken: false, slow: 0 });
      await server.hook("alarm", { account: account.id });
      assert.deepEqual([(await inspect(account)).tables, await settled(account)], [[], null]);

      // A write that began before and arrives late doesn't bring it back.
      await server.hook("clock", { ahead: 0 });
      const late = await client.signUp();
      await rowWith(late, { device_count: 1 });
      await server.hook("index", { broken: false, slow: 700 });
      ok(await late.as(late.device, "POST", "/v1/account/erase", { proofs: { password: late.password.login } }));
      await server.hook("clock", { ahead: 7.01 * DAY });
      await server.hook("alarm", { account: late.id });
      await pause(1000);
      assert.deepEqual([(await inspect(late)).tables, await row(late)], [[], null]);
    });

    test("is erased when the time comes while the alarm looks", async () => {
      const account = await client.signUp();
      await rowWith(account, { device_count: 1 });
      await server.hook("index", { broken: false, slow: 300 });
      ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
      await server.hook("clock-once-read", { ahead: 7.01 * DAY });
      await server.hook("alarm", { account: account.id });
      await pause(500);
      assert.deepEqual([(await inspect(account)).tables, await row(account)], [[], null]);
    });
  });

  test("an account tells what it holds, and nothing that opens it", async () => {
    const start = Date.now();
    await server.hook("clock", { ahead: -3 * HOUR });
    const account = await client.signUp();
    ok(await account.upload(0, [record(), record()]));
    ok(await account.upload(1, [record()]));
    await server.hook("clock", { ahead: -HOUR });
    ok(await account.upload(2, [record(5000)]));
    await server.hook("clock", { ahead: 0 });
    const phone = await account.addDevice("<b>Ada's phone</b>");
    const tablet = await account.addDevice("Ada's tablet");
    await server.hook("clock", { ahead: 8 * DAY });
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [tablet.id], proofs: { password: account.password.login } }));
    await server.hook("clock", { ahead: 0 });

    const stats = await get(`/api/accounts/${account.id}`);
    const { uploads } = await inspect(account);
    assert.deepEqual(
      { ...stats, createdAt: 0, lastUploadAt: 0, lastActiveAt: 0, now: 0, devices: [], hours: [] },
      {
        accountId: account.id, email: account.email, createdAt: 0, deviceCount: 2, storeBytes: uploads.at(-1).total, storeLimitBytes: 500 * MIB,
        uploadCount: 3, lastUploadAt: 0, lastActiveAt: 0, now: 0, devices: [], hours: [],
      });
    close(stats.createdAt, start - 3 * HOUR);
    close(stats.lastUploadAt, start - HOUR);
    close(stats.lastActiveAt, start + 8 * DAY); // From the row, as the account's own clock was turned back.
    assert.deepEqual(stats.devices.map(({ name, out }: any) => [name, out !== null]), [["Ada's MacBook", false], ["<b>Ada's phone</b>", false], ["Ada's tablet", true]]);
    for (const device of stats.devices) assert.deepEqual(Object.keys(device).sort(), ["first", "name", "out"]);

    const hours: Hour[] = stats.hours;
    assert.equal(hours.length, 24);
    assert.deepEqual(hours.filter(({ uploads }) => uploads > 0).map(({ uploads, records }) => [uploads, records]), [[2, 3], [1, 1]]);
    assert.equal(hours.reduce((sum, { bytes }) => sum + bytes, 0), stats.storeBytes);

    const text = JSON.stringify(stats);
    const { facts } = await inspect(account);
    const secret = [
      account.password.login, account.password.lock, account.recovery.login, account.keyProof, account.store, facts.keyProof, facts.password.login, facts.recovery.lock,
      ...[account.device, phone, tablet].flatMap(({ id, token }) => [id, token]), ...facts.devices.map(({ token }: any) => token),
    ];
    for (const value of secret) assert.ok(!text.includes(value));
  });

  test("the server that apps talk to has none of this", async () => {
    const account = await client.signUp();
    for (const path of ["/", "/stats", "/v1/stats", "/v1/account/stats", `/v1/accounts/${account.id}`, "/v1/index", "/admin", "/api/accounts", `/api/accounts/${account.id}`, "/api/backfill"])
      for (const method of ["GET", "POST"])
        assert.equal((await client.send(method, path, method === "POST" ? { ids: [] } : undefined, { ...account.headers(), "cf-access-jwt-assertion": token() })).status, 404, path);
  });

  describe("the dashboard", () => {
    const calls = (account: string): [string, RequestInit][] => [
      ["/", {}], ["/api/accounts", {}], [`/api/accounts/${account}`, {}], ["/nothing", {}],
      ["/api/backfill", { method: "POST", body: JSON.stringify({ ids: [] }), headers: { "content-type": "application/json" } }],
    ];

    test("answers nothing without a valid token", async () => {
      const account = await client.signUp();
      await rowWith(account, { device_count: 1 });
      const refused = async (jwt: string, status: number, what: string) => {
        for (const [path, init] of calls(account.id)) {
          const answer = await ask(path, { ...init, jwt });
          assert.equal(answer.status, status, `${path} ${what}: ${answer.text}`);
          assert.deepEqual(Object.keys(JSON.parse(answer.text)), ["error", "message"]);
        }
      };
      await refused("", 401, "without a token");
      for (const [what, bad] of Object.entries(BAD)) await refused(bad(), 403, `with a token ${what}`);
      // A cookie isn't enough either.
      assert.equal((await ask("/", { jwt: "", headers: { cookie: `CF_Authorization=${token()}` } })).status, 401);
    });

    test("is closed if Access isn't set up", async () => {
      for (const admin of [{ team: "", audience: AUDIENCE }, { team: TEAM, audience: "" }, { team: TEAM, audience: AUDIENCE, certs: () => null }]) {
        const own = await startServer({ admin: { certs, ...admin } });
        try {
          const worker = await own.miniflare!.getWorker("admin");
          for (const headers of [{}, { "cf-access-jwt-assertion": token() }]) {
            const response = await worker.fetch("https://admin.example.com/api/accounts", { headers } as object);
            assert.ok([401, 403].includes(response.status));
            assert.ok(!(await response.text()).includes("accounts"));
          }
        } finally {
          await own.stop();
        }
      }
    });

    test("is a page that loads nothing from elsewhere", async () => {
      for (const jwt of [token(), token({ aud: AUDIENCE })]) {
        const { status, headers, text } = await ask("/", { jwt });
        assert.equal(status, 200);
        assert.match(headers.get("content-type")!, /^text\/html/);
        assert.equal(headers.get("cache-control"), "no-store");
        const nonce = /script-src 'nonce-([\w-]+)'/.exec(headers.get("content-security-policy")!)![1]!;
        assert.match(headers.get("content-security-policy")!, /default-src 'none'.*frame-ancestors 'none'/);
        assert.ok(text.includes(`<script nonce="${nonce}">`) && text.includes(`<style nonce="${nonce}">`) && !text.includes("%NONCE%"));
        // React's own script names addresses that it never loads, and the policy above blocks them anyway.
        const [, script] = /<script[^>]*>([^]*?)<\/script>/.exec(text)!;
        assert.ok(script!.length > 10_000);
        assert.ok(!/https?:|url\(|@import|\ssrc=|\shref="(?!data:)|\sstyle=/.test(text.replace(script!, "")));
      }
      assert.notEqual((await ask("/")).headers.get("content-security-policy"), (await ask("/")).headers.get("content-security-policy"));
      assert.equal((await ask("/nothing")).status, 404);
    });

    test("lists, finds and sorts accounts", async () => {
      const mark = bytes(6).replace(/[^a-z0-9]/gi, "x").toLowerCase();
      const accounts = [];
      for (const [name, size, uploads] of [["a", 100, 3], ["B", 3000, 1], ["c", 1000, 2]] as const) {
        const account = await client.signUp(`${name}.${mark}%_@example.com`);
        for (let n = 0; n < uploads; n++) ok(await account.upload(n, [record(size)]));
        await get(`/api/accounts/${account.id}`);
        accounts.push(account);
      }
      const names = async (query: string) => (await get(`/api/accounts?search=${mark}&${query}`)).accounts.map(({ email }: any) => email[0]).join("");
      assert.equal(await names("sort=email&order=asc"), "aBc");
      assert.equal(await names("sort=storage"), "Bca");
      assert.equal(await names("sort=uploads&order=asc"), "Bca");
      assert.equal(await names("sort=created"), "cBa");
      assert.equal(await names(""), "cBa");
      assert.equal(await names("offset=2&sort=storage"), "a");
      assert.equal((await get(`/api/accounts?search=${encodeURIComponent(`B.${mark.toUpperCase()}%_`)}`)).matching, 1);
      assert.equal((await get(`/api/accounts?search=${encodeURIComponent("%")}${mark}`)).matching, 0);

      const { totals, matching, storeLimitBytes, accounts: all } = await get("/api/accounts");
      const { results } = await db.prepare("SELECT * FROM accounts_summary").all<any>();
      assert.deepEqual([totals.accounts, matching, all.length, storeLimitBytes], [results.length, results.length, results.length, 500 * MIB]);
      assert.equal(totals.storeBytes, results.reduce((sum, { store_bytes }) => sum + store_bytes, 0));
      assert.equal(totals.overHalf, 0);
      const set = (account: Account, column: string, value: number) => db.prepare(`UPDATE accounts_summary SET ${column} = ? WHERE account_id = ?`).bind(value, account.id).run();
      const before = totals;
      await set(accounts[0]!, "last_active_at", Date.now() - 2 * DAY);
      await set(accounts[1]!, "last_active_at", Date.now() - 8 * DAY);
      await set(accounts[2]!, "store_bytes", 251 * MIB);
      const { totals: now } = await get("/api/accounts");
      assert.deepEqual([now.activeDay - before.activeDay, now.activeWeek - before.activeWeek, now.overHalf], [-2, -1, 1]);

      for (const query of ["sort=email;DROP TABLE accounts_summary", "sort=constructor", "order=up", "offset=-1", "offset=x", `search=${"x".repeat(255)}`])
        assert.equal((await ask(`/api/accounts?${query}`)).status, 400, query);
    });

    test("says that an account is gone, and forgets it", async () => {
      const gone = bytes(16);
      await db.prepare("INSERT INTO accounts_summary VALUES (?, 'gone@example.com', 1, 1, 1, 1, 1, 1, 1)").bind(gone).run();
      const { status, text } = await ask(`/api/accounts/${gone}`);
      assert.deepEqual([status, JSON.parse(text).error], [404, "no_account"]);
      assert.equal(await db.prepare("SELECT 1 FROM accounts_summary WHERE account_id = ?").bind(gone).first(), null);
      assert.deepEqual((await server.hook("inspect", { account: gone })).tables, []);
      for (const id of ["x", bytes(15), "a".repeat(64)]) assert.equal((await ask(`/api/accounts/${id}`)).status, 400);
    });

    test("adds accounts by the IDs of their objects, and keeps what it knew of them", async () => {
      const accounts = [await client.signUp(), await client.signUp()] as const;
      ok(await accounts[0].upload(0, [record()]));
      for (const account of accounts) await rowWith(account, { device_count: 1 });
      const objects = await server.miniflare!.getDurableObjectNamespace("ACCOUNTS", "server");
      const objectId = (name: string) => objects.idFromName(name).toString();
      await db.prepare("DELETE FROM accounts_summary WHERE account_id = ?").bind(accounts[0].id).run();
      const later = Date.now() + HOUR;
      await db.prepare("UPDATE accounts_summary SET email = 'old@example.com', created_at = 5, last_active_at = ? WHERE account_id = ?").bind(later, accounts[1].id).run();

      const ids = [...accounts.map(({ id }) => objectId(id)), objectId(accounts[0].id), objectId(bytes(16)), "0".repeat(64)];
      const { status, text } = await post(ids);
      assert.deepEqual([status, JSON.parse(text)], [200, { indexed: 2, empty: 1, failed: 1 }]);
      const [first, second] = [await row(accounts[0]), await row(accounts[1])];
      assert.deepEqual([first.email, first.upload_count, first.device_count], [accounts[0].email, 1, 1]);
      assert.deepEqual([second.email, second.created_at, second.last_active_at], [accounts[1].email, 5, later]);

      for (const wrong of [undefined, "x", ["x"], [5], Array(201).fill("0".repeat(64))]) assert.equal((await post(wrong)).status, 400);
      assert.equal((await post(ids, { "content-type": "text/plain" })).status, 415);
      await server.hook("index", { broken: true, slow: 0 });
      assert.deepEqual(JSON.parse((await post(ids.slice(0, 1))).text), { indexed: 0, empty: 0, failed: 1 });
    });
  });
});
