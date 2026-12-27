// Section 9.3 on real Durable Objects, with a bucket and the workflow that operators use. backup.test.ts has the random histories.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { after, before, beforeEach, test } from "node:test";
import { setTimeout as pause } from "node:timers/promises";
import type { Order, Outcome } from "../src/restore.ts";
import { Client, DAY, bytes, fails, newDevice, newPassword, ok, openSocket, record, type Account } from "./client.ts";
import { startServer, type TestServer } from "./server.ts";

const MINUTE = 60_000;
const secret = randomBytes(32).toString("hex");
let server: TestServer;
let client: Client;
before(async () => {
  server = await startServer({ secret });
  client = new Client(server);
});
beforeEach(async () => {
  await server.hook("clock", { ahead: 0 });
  await server.hook("break-bucket", { broken: false });
  await server.hook("break-mail", { code: null });
  await server.hook("crash", { in: 0 });
});
after(() => server.stop());

const inspect = (account: Account) => server.hook("inspect", { account: account.id });
const runAlarm = (account: Account) => server.hook("alarm", { account: account.id });
const bucket = (of = server) => of.miniflare!.getR2Bucket("BACKUPS", "server");
const files = async (account: Account) => (await (await bucket()).list({ prefix: `${account.id}/` })).objects.map(({ key }) => key.slice(account.id.length + 1));
const contents = async (account: Account) => {
  const texts = (await files(account)).map(async (name) => name + (await (await (await bucket()).get(`${account.id}/${name}`))!.text()));
  return (await Promise.all(texts)).join("\n");
};

/** What an operator does with `cf workflows instances create --params`, which passes on the text as it is. */
async function restore(order: Order | string, on = server): Promise<{ status: string; output: Outcome; error: { message: string } }> {
  const id = await on.hook("start-restore", { params: typeof order === "string" ? order : JSON.stringify(order) });
  for (const end = Date.now() + 60_000; Date.now() < end; await pause(200)) {
    const status = await on.hook("restore-status", { id });
    if (["complete", "errored", "terminated"].includes(status.status)) return status;
  }
  assert.fail("the workflow doesn't end");
}

/** An account from three days ago with two devices, whose uploads are in the bucket. `moment` is right after that. */
async function backedUp(uploads = 5, size?: number): Promise<{ account: Account; phone: ReturnType<typeof newDevice>; stored: any[]; moment: string }> {
  await server.hook("clock", { ahead: -3 * DAY });
  const account = await client.signUp();
  const phone = await account.addDevice();
  for (let n = 0; n < uploads; n++) ok(await account.upload(n, size ? [record(size), record(size), record(size)] : [record(), record()]));
  const stored = await everything(account);
  assert.equal(stored.length, uploads);
  await server.hook("clock", { ahead: -1.9 * DAY });
  await runAlarm(account);
  await server.hook("clock", { ahead: 0 });
  return { account, phone, stored, moment: new Date(Date.now() - 1.8 * DAY).toISOString() };
}

async function everything(account: Account, device = account.device): Promise<any[]> {
  const uploads: any[] = [];
  for (let more = true; more; ) {
    const answer = ok(await account.download(uploads.at(-1)?.n ?? 0, { device }));
    uploads.push(...answer.uploads);
    more = answer.more;
  }
  return uploads;
}

test("uploads are written once a day, and an idle account does nothing at all", async () => {
  const account = await client.signUp();
  await runAlarm(account);
  assert.deepEqual((await files(account)).map((name) => name.split("/")[0]), ["account"]);
  const writeIn = async (days: number) => {
    await server.hook("clock", { ahead: days * DAY });
    await runAlarm(account);
    return (await files(account)).filter((name) => name.startsWith("store/")).map((name) => name.split("/").at(-1));
  };
  ok(await account.upload(0, [record()]));
  ok(await account.upload(1, [record()]));
  assert.deepEqual(await writeIn(0.9), []);
  assert.deepEqual(await writeIn(1.01), ["0-2-2"]);
  ok(await account.upload(2, [record()]));
  assert.ok(Math.abs((await inspect(account)).alarm - Date.now() - DAY) < 5000, "an upload sets the alarm for its backup");
  assert.deepEqual(await writeIn(1.9), ["0-2-2"]);
  assert.deepEqual(await writeIn(2.1), ["0-2-2", "2-3-3"]);
  for (const days of [40, 80, 120]) await writeIn(days);
  assert.equal((await inspect(account)).alarm, null);
});

test("a damaged store comes back, and nothing else changes", async () => {
  const { account, phone, stored, moment } = await backedUp();
  const sockets = await Promise.all([openSocket(account), openSocket(account, phone)]);
  await server.hook("damage", { account: account.id, after: 2 });
  assert.equal((await everything(account)).length, 2);
  const { facts } = await inspect(account);
  const { status, output } = await restore({ accounts: [account.id], moment });
  assert.deepEqual([status, output], ["complete", { restored: 1, failed: {}, unfinished: [] }]);
  assert.deepEqual(await Promise.all(sockets.map(({ closed }) => closed())), [4002, 4002]);
  for (const device of [account.device, phone]) assert.deepEqual(await everything(account, device), stored);
  assert.deepEqual((await inspect(account)).facts, facts);
  const { store } = ok(await account.download());
  assert.notEqual(store, account.store);
  ok(await account.upload(stored.length, [record()], { store }));
});

test("a big store is written and restored in parts", async () => {
  const { account, stored, moment } = await backedUp(20, 250 * 1024);
  const parts = (await files(account)).filter((name) => name.startsWith("store/"));
  assert.ok(parts.length >= 3, parts.join(" "));
  await server.hook("damage", { account: account.id, after: 0 });
  assert.equal((await restore({ accounts: [account.id], moment })).output.restored, 1);
  assert.deepEqual(await everything(account), stored);
});

test("a lost account comes back, with every device signed out", async () => {
  const { account, phone, stored, moment } = await backedUp();
  const { facts } = await inspect(account);
  await server.hook("lose", { account: account.id });
  await server.hook("lose-address", { email: account.email });
  fails(await account.signIn(account.device, { password: account.password.login }), "wrong_proof");
  assert.deepEqual((await restore({ accounts: [account.id], moment })).output, { restored: 1, failed: {}, unfinished: [] });
  for (const device of [account.device, phone]) fails(await account.as(device, "GET", "/v1/account"), "signed_out");
  // Nobody is known here, so the password alone isn't enough.
  fails(await account.signIn(account.device, { password: account.password.login }), "code_needed");
  const code = await client.lastCode(account.email);
  const { key, lock } = ok(await account.signIn(account.device, { password: account.password.login, code }));
  assert.deepEqual([key, lock], [1, account.password.lock]);
  assert.deepEqual(await everything(account), stored);
  const { devices, ...same } = (await inspect(account)).facts;
  assert.equal(devices.length, 1);
  for (const name of ["id", "email", "password", "recovery"]) assert.deepEqual(same[name], facts[name], name);
});

test("an address that someone else has by now stays theirs", async () => {
  const { account, moment } = await backedUp();
  await server.hook("lose", { account: account.id });
  await server.hook("lose-address", { email: account.email });
  const other = await client.signUp(account.email);
  const { output } = await restore({ accounts: [account.id], moment });
  assert.match(output.failed[account.id]!, /another account/);
  assert.equal((await other.overview()).email, account.email);
  assert.deepEqual((await inspect(account)).tables.filter((name: string) => name === "account"), []);
});

test("a bucket that can't be reached stops nothing else, and is tried again", async () => {
  await server.hook("break-bucket", { broken: true });
  await server.hook("break-mail", { code: "E_DAILY_LIMIT_EXCEEDED" });
  const account = await client.signUp().catch(() => null);
  assert.equal(account, null, "a code can't be sent either");
  await server.hook("break-mail", { code: null });
  const ada = await client.signUp();
  ok(await ada.upload(0, [record()]));
  const password = newPassword();
  ok(await ada.as(ada.device, "POST", "/v1/account/password", { proofs: { password: ada.password.login }, password, key_proof: ada.keyProof }));
  await runAlarm(ada);
  assert.equal((await client.letters(ada.email)).at(-1)!.subject, "Your password was changed");
  assert.deepEqual(await files(ada), []);
  const { alarm } = await inspect(ada);
  assert.ok(Math.abs(alarm - Date.now() - 5 * MINUTE) < 5000);
  await server.hook("break-bucket", { broken: false });
  await server.hook("clock", { ahead: 1.1 * DAY });
  await runAlarm(ada);
  assert.deepEqual((await files(ada)).map((name) => name.split("/")[0]), ["account", "store"]);
});

test("erasing an account erases its backups, also if the bucket can't be reached at first", async () => {
  const { account } = await backedUp();
  const neighbour = await backedUp();
  ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
  await server.hook("break-bucket", { broken: true });
  await server.hook("clock", { ahead: 7.01 * DAY });
  await runAlarm(account);
  assert.ok((await files(account)).length > 1);
  assert.ok((await inspect(account)).tables.includes("account"), "the account goes last");
  await server.hook("break-bucket", { broken: false });
  await runAlarm(account);
  assert.deepEqual(await files(account), []);
  assert.deepEqual((await inspect(account)).tables, []);
  assert.ok((await files(neighbour.account)).length > 1);
  assert.match((await restore({ accounts: [account.id] })).output.failed[account.id]!, /no backup/);
});

test("a crash at any moment of a backup or a restore changes nothing about the result", async () => {
  const tolerant = (name: string, input: object) => server.hook(name, input).then((value) => ({ value }), () => null);
  let crashes = 0;
  for (const lost of [false, true]) {
    for (let at = 1; at <= 14; at++) {
      await server.hook("clock", { ahead: -3 * DAY });
      const account = await client.signUp();
      for (let n = 0; n < 3; n++) ok(await account.upload(n, [record()]));
      const stored = await everything(account);
      await server.hook("clock", { ahead: -1.9 * DAY });
      await server.hook("crash", { in: at });
      if (!(await tolerant("alarm", { account: account.id }))) crashes++;
      await server.hook("crash", { in: 0 });
      await runAlarm(account);
      await server.hook("clock", { ahead: 0 });
      if (lost) {
        await server.hook("lose", { account: account.id });
        await server.hook("lose-address", { email: account.email });
      } else await server.hook("damage", { account: account.id, after: 1 });

      const ask = { account: account.id, run: bytes(8), moment: Date.now() - 1.8 * DAY };
      await server.hook("crash", { in: at });
      let outcome: string | null = null;
      for (let tries = 0; outcome === null && tries < 30; tries++) {
        const answer = await tolerant("ask-restore", ask);
        outcome = answer?.value ?? null;
        if (!answer) crashes++;
        if (outcome === null && !(await tolerant("alarm", { account: account.id }))) crashes++;
      }
      await server.hook("crash", { in: 0 });
      assert.equal(outcome, "restored");
      if (lost) ok(await account.signIn(account.device, { password: account.password.login, recovery: account.recovery.login }));
      assert.deepEqual(await everything(account), stored, `crash ${at}`);
    }
  }
  // One for each of the 28 moments. There are usually 36, but now and then timing takes one away.
  assert.ok(crashes >= 28, `only ${crashes} crashes`);
});

test("everyone comes back on an empty server that has the same secret", async () => {
  const people = [await backedUp(1), await backedUp(3), await backedUp(0)];
  const second = await startServer({ secret, closed: true });
  try {
    const [from, to] = [await bucket(), await bucket(second)];
    const ids = people.map(({ account }) => account.id);
    for (const { key } of (await from.list()).objects) if (ids.includes(key.split("/")[0]!)) await to.put(key, await (await from.get(key))!.text());
    // Until it's done nobody gets in, so that nobody can take an address that's coming back.
    const there = new Client(second);
    for (const path of ["/v1/codes", "/v1/sign-in", "/v1/accounts"]) {
      const { status, body } = await there.post(path, {});
      assert.deepEqual([status, body.error], [503, "unavailable"]);
    }
    const { output } = await restore({ accounts: "all" }, second);
    assert.deepEqual(output, { restored: people.length, failed: {}, unfinished: [] });
    await second.hook("close", { closed: false });
    for (const { account, stored } of people) {
      account.client = there;
      ok(await account.signIn(account.device, { password: account.password.login, recovery: account.recovery.login }));
      assert.deepEqual(await everything(account), stored);
      fails(await there.post("/v1/accounts", {
        email: account.email, code: await there.code(account.email, "sign-up"), account: bytes(16), password: newPassword(),
        recovery: { login: bytes(32), lock: bytes(60) }, key_proof: bytes(32), device: newDevice(),
      }), "taken");
    }
  } finally {
    await second.stop();
  }
});

test("with another secret an account isn't made from a backup", async () => {
  const { account } = await backedUp();
  const second = await startServer({});
  try {
    const [from, to] = [await bucket(), await bucket(second)];
    for (const { key } of (await from.list({ prefix: account.id })).objects) await to.put(key, await (await from.get(key))!.text());
    assert.match((await restore({ accounts: [account.id] }, second)).output.failed[account.id]!, /another server secret/);
  } finally {
    await second.stop();
  }
});

test("an order that makes no sense does nothing", async () => {
  const { account } = await backedUp();
  for (const order of [
    { accounts: [] }, { accounts: ["nobody"] }, { accounts: "everyone" }, {}, { accounts: [account.id], moment: "yesterday" },
    { accounts: [account.id], moment: new Date(Date.now() + DAY).toISOString() }, "", "null", "everyone", account.id,
  ]) assert.equal((await restore(order as Order | string)).status, "errored", JSON.stringify(order));
  const { output } = await restore({ accounts: [bytes(16), account.id], moment: "2020-01-01T00:00:00Z" });
  assert.deepEqual([output.restored, Object.values(output.failed)], [0, ["there's no backup of the account", "there's no backup from then"]]);
  assert.equal(ok(await account.download()).store, account.store);
});

test("the bucket has nothing in it that opens an account or says whose it is", async () => {
  const { account } = await backedUp();
  const there = await contents(account);
  assert.ok(there.length > 2000);
  const secrets = [
    account.email, account.email.split("@")[0]!, account.password.login, account.password.lock, account.password.salt, account.recovery.login,
    account.recovery.lock, account.keyProof, account.device.token, account.device.name, account.device.id,
  ];
  for (const each of secrets) assert.ok(!there.includes(each));
  const logs = server.logs.join("\n");
  for (const each of [...secrets, account.id]) assert.ok(!logs.includes(each));
});
