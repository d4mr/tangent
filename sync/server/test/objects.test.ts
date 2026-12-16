// What needs real Durable Objects, or a server of its own: crashes, races for an address, hibernation, alarms, limits, restoring, and what's
// stored and logged.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, before, beforeEach, describe, test } from "node:test";
import { network } from "../src/http.ts";
import { Secrets } from "../src/secrets.ts";
import { Account, Client, DAY, bytes, fails, newDevice, newEmail, newKey, newPassword, newRecovery, ok, openSocket, otherCode, record, type Device } from "./client.ts";
import { startServer, type Options, type TestServer } from "./server.ts";

let server: TestServer;
let client: Client;
before(async () => {
  server = await startServer({});
  client = new Client(server);
});
beforeEach(async () => {
  await server.hook("clock", { ahead: 0 });
  await server.hook("break-mail", { code: null });
});
after(() => server.stop());

const pause = (time: number) => new Promise((done) => setTimeout(done, time));
const inspect = (account: Account) => server.hook("inspect", { account: account.id });
const inspectAddress = (email: string) => server.hook("inspect-address", { email });
const until = async (test: () => Promise<boolean>, limit = 5000) => {
  for (const end = Date.now() + limit; Date.now() < end; await pause(50)) if (await test()) return;
  assert.fail("it didn't happen");
};
const signUpBody = async (email = newEmail()) => ({
  email, code: await client.code(email, "sign-up"), account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32),
  device: newDevice(),
});
const accountOf = (body: Awaited<ReturnType<typeof signUpBody>>, store: string) =>
  new Account(client, { ...body, id: body.account, keyProof: body.key_proof, store });

describe("a crash", () => {
  const crash = (at: number) => server.hook("crash", { in: at });
  const other = () => ({ account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice() });

  test("between claiming the address and making the account is repaired by trying again", async () => {
    const body = await signUpBody();
    await crash(1);
    const { status, body: answer } = await client.post("/v1/accounts", body);
    assert.deepEqual([status, answer.error], [503, "unavailable"]);
    assert.equal((await inspectAddress(body.email)).facts.account, body.account);
    const { store } = ok(await client.post("/v1/accounts", body));
    await accountOf(body, store).overview();
    ok(await client.post("/v1/sign-in", { email: body.email, device: body.device, proofs: { password: body.password.login } }));
  });

  test("there doesn't keep the address from someone else, or from the same person starting over", async () => {
    const body = await signUpBody();
    await crash(1);
    assert.equal((await client.post("/v1/accounts", body)).status, 503);
    // Until then it looks like an address without an account.
    fails(await client.post("/v1/sign-in", { email: body.email, device: body.device, proofs: { password: body.password.login } }), "wrong_proof");
    const next = { ...other(), email: body.email, code: await client.code(body.email, "sign-up") };
    ok(await client.post("/v1/accounts", next));
    assert.equal((await inspectAddress(body.email)).facts.account, next.account);
    // The first one comes too late now.
    fails(await client.post("/v1/accounts", body), "wrong_proof");
    fails(await client.post("/v1/accounts", { ...body, code: await client.code(body.email, "sign-up") }), "taken");
    assert.deepEqual((await server.hook("inspect", { account: body.account })).tables, []);
  });

  test("between claiming a new address and changing it is repaired in the same way", async () => {
    for (const startOver of [false, true]) {
      await server.hook("clock", { ahead: 0 });
      const account = await client.signUp();
      await server.hook("clock", { ahead: 8 * DAY });
      const email = newEmail();
      const change = async (new_code: string) => account.as(account.device, "POST", "/v1/account/email", {
        proofs: { password: account.password.login, recovery: account.recovery.login }, email, new_code,
      });
      const code = await client.code(email, "new-address");
      await crash(2);
      assert.equal((await change(code)).status, 503);
      assert.equal((await account.overview()).email, account.email);
      assert.equal((await inspectAddress(email)).facts.account, account.id);
      if (startOver) {
        ok(await client.post("/v1/accounts", { ...other(), email, code: await client.code(email, "sign-up") }));
        fails(await change(await client.code(email, "new-address")), "taken");
        assert.equal((await account.overview()).email, account.email);
      } else {
        ok(await change(code));
        assert.equal((await account.overview()).email, email);
      }
    }
  });

  test("at any other moment leaves either everything or nothing", async () => {
    const changes: [string, (account: Account) => Promise<{ status: number }>, (account: Account) => Promise<unknown>][] = [
      ["uploading", (account) => account.upload(0, [record()]), async (account) => ok(await account.download()).last],
      ["changing the password", (account) => account.as(account.device, "POST", "/v1/account/password", {
        proofs: { password: account.password.login }, password: newPassword(), key_proof: account.keyProof,
      }), async (account) => (await inspect(account)).facts.previous !== null],
    ];
    for (const [name, change, changed] of changes) {
      const seen = new Set<string>();
      for (let at = 1; at <= 4; at++) {
        const account = await client.signUp();
        const before = await changed(account);
        await crash(at);
        const { status } = await change(account);
        await crash(0);
        const after = await changed(account);
        if (status === 200) assert.notEqual(after, before, name);
        seen.add(`${status} ${after !== before}`);
      }
      assert.ok(seen.has("503 false") && seen.has("200 true"), `${name}: ${[...seen]}`);
    }
  });
});

test("an alarm that erases an account late leaves the address to whoever has it by then", async () => {
  const account = await client.signUp();
  ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
  await server.hook("clock", { ahead: 7.01 * DAY });
  const next = await client.signUp(account.email);
  await server.hook("alarm", { account: account.id });
  assert.equal((await inspectAddress(account.email)).facts.account, next.id);
  assert.deepEqual((await inspect(account)).tables, []);
});

test("people who want the same address at once all get an answer, and one gets it", async () => {
  for (let round = 0; round < 5; round++) {
    const [first, second] = [await client.signUp(), await client.signUp()];
    await server.hook("clock", { ahead: 8 * DAY });
    const email = newEmail();
    const [signUpCode, newCode] = [await client.code(email, "sign-up"), await client.code(email, "new-address")];
    const body = { email, code: signUpCode, account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice() };
    const change = (account: Account) => account.as(account.device, "POST", "/v1/account/email", {
      proofs: { password: account.password.login, recovery: account.recovery.login }, email, new_code: newCode,
    });
    const answers = await Promise.all([client.post("/v1/accounts", body), change(first), change(second)]);
    assert.equal(answers.filter(({ status }) => status === 200).length, 1, JSON.stringify(answers.map(({ body }) => body)));
    for (const { status, body } of answers) if (status !== 200) assert.ok(["taken", "wrong_proof"].includes(body.error), body.error);
    const emails = [(await first.overview()).email, (await second.overview()).email];
    assert.equal(emails.filter((each) => each === email).length, answers[0]!.status === 200 ? 0 : 1);
    await server.hook("clock", { ahead: 0 });
  }
});

describe("an idle object", { concurrency: true }, () => {
  const restart = (account: Account) =>
    server.miniflare!.unsafeEvictDurableObject("server", "AccountObject", { name: account.id, webSockets: "hibernate" });

  test("wakes up with its sockets", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const [mac, mobile] = [await openSocket(account), await openSocket(account, phone)];
    const { instance, sockets } = await inspect(account);
    assert.equal(sockets, 2);
    await restart(account);
    ok(await account.upload(0, [record()]));
    assert.notEqual((await inspect(account)).instance, instance);
    assert.equal(JSON.parse((await mobile.received(1))[0]!).upload.n, 1);
    assert.equal(mac.messages.length, 0);
    await restart(account);
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
    assert.equal(await mobile.closed(), 4001);
    assert.equal((await inspect(account)).sockets, 1);
    mac.socket.close();
  });

  test("goes to sleep although a device stays connected and sends pings", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const { socket, messages, received } = await openSocket(account, phone);
    const { instance } = await inspect(account);
    for (let pings = 1; pings <= 13; pings++) {
      await pause(1000);
      socket.send("ping");
      assert.equal((await received(pings)).at(-1), "pong");
    }
    assert.notEqual((await inspect(account)).instance, instance);
    assert.equal(socket.readyState, WebSocket.OPEN);
    ok(await account.upload(0, [record()]));
    assert.equal(JSON.parse((await received(14))[13]!).upload.n, 1);
    assert.equal(messages.length, 14);
    socket.close();
  });
});

describe("the alarm", () => {
  test("comes back after it failed, because Cloudflare would give up", async () => {
    const account = await client.signUp();
    await server.hook("fail", { failing: true });
    await server.hook("alarm", { account: account.id });
    await server.hook("fail", { failing: false });
    const { alarm } = await inspect(account);
    assert.ok(Math.abs(alarm - Date.now() - 3_600_000) < 5000);
  });

  test("runs by itself, merges old uploads and is set for the next time", async () => {
    const account = await client.signUp();
    const same = bytes(16);
    const at = Date.now() - 37 * DAY + 1500;
    const uploads = [1, 2, 3].map((n) => ({ n, at: at + n, records: [record(156, { id: same }), record()] }));
    const recent = { n: 4, at: Date.now() - DAY, records: [record(156, { id: same })] };
    await server.hook("restore", { account: account.id, key: 1, uploads: [...uploads, recent] });
    assert.equal((await inspect(account)).uploads.length, 4);
    await until(async () => (await inspect(account)).uploads.length === 2);
    const { uploads: left } = ok(await account.download());
    assert.deepEqual(left.map(({ n, records }: any) => [n, records.length]), [[1, 1], [2, 1], [3, 2], [4, 1]]);
    // Next is the last upload's turn. Until then there's only the backup of the new store, a day after it was made.
    const { alarm } = await inspect(account);
    assert.ok(alarm > Date.now() + 0.99 * DAY && alarm < recent.at + 37 * DAY);
  });

  test("is set once and not for every upload, which each write one row", async () => {
    const account = await client.signUp();
    await server.hook("alarm", { account: account.id }); // The account itself is in the bucket then.
    const upload = (after: number) => server.hook("rows-written", {
      account: account.id,
      input: { who: { id: account.device.id, token: account.device.token }, store: account.store, key: 1, after, records: [record(), record()] },
    });
    for (let after = 0; after < 3; after++) {
      const { reply, written } = await upload(after);
      assert.equal(reply.status, 200);
      assert.equal(written, 1);
    }
    const { alarm } = await inspect(account);
    assert.ok(Math.abs(alarm - Date.now() - DAY) < 5000);
    await upload(3);
    assert.equal((await inspect(account)).alarm, alarm);
  });

  test("sends emails again that weren't accepted", async () => {
    const account = await client.signUp();
    await server.hook("break-mail", { code: "E_DAILY_LIMIT_EXCEEDED" });
    const password = newPassword();
    ok(await account.as(account.device, "POST", "/v1/account/password", {
      proofs: { password: account.password.login }, password, key_proof: account.keyProof,
    }));
    await server.hook("alarm", { account: account.id });
    const { mail, alarm } = await inspect(account);
    assert.equal(mail.length, 1);
    assert.ok(!JSON.stringify(mail).includes(account.email.split("@")[0]!));
    assert.ok(alarm > Date.now() && alarm < Date.now() + 5 * 60_000 + 1000);
    // Someone who asks for a code must hear that it wasn't sent.
    assert.equal((await client.post("/v1/codes", { email: newEmail(), for: "sign-up" })).status, 503);
    assert.equal((await client.post("/v1/codes", { email: account.email, for: "account" })).status, 503);
    await server.hook("break-mail", { code: null });
    assert.equal((await client.letters(account.email)).length, 1);
    await server.hook("clock", { ahead: 5 * 60_000 });
    await server.hook("alarm", { account: account.id });
    assert.equal((await client.letters(account.email)).at(-1)!.subject, "Your password was changed");
    assert.equal((await inspect(account)).mail.length, 0);
  });

  test("says when an address doesn't accept emails", async () => {
    const account = await client.signUp();
    const post = (path: string, body: object) => client.post(path, body);
    const signIn = { email: account.email, device: newDevice(), proofs: { password: account.password.login } };
    await server.hook("break-mail", { code: "E_RECIPIENT_SUPPRESSED" });
    fails(await post("/v1/codes", { email: newEmail(), for: "sign-up" }), "undeliverable");
    // The same with and without an account.
    fails(await post("/v1/codes", { email: account.email, for: "recover" }), "undeliverable");
    fails(await post("/v1/codes", { email: newEmail(), for: "recover" }), "undeliverable");
    fails(await account.as(account.device, "POST", "/v1/codes", { email: account.email, for: "account" }), "undeliverable");
    fails(await post("/v1/sign-in", signIn), "undeliverable");
    fails(await post("/v1/sign-in", { ...signIn, proofs: { password: bytes(32) } }), "wrong_proof");
    // There's no use in trying again, and the change itself still counts.
    const password = newPassword();
    ok(await account.as(account.device, "POST", "/v1/account/password", { proofs: { password: account.password.login }, password, key_proof: account.keyProof }));
    assert.equal((await inspect(account)).mail.length, 0);
    await server.hook("break-mail", { code: null });
    fails(await post("/v1/sign-in", { ...signIn, proofs: { password: password.login } }), "code_needed");
  });

  test("closes the sockets of an erased account", async () => {
    const account = await client.signUp();
    const { closed } = await openSocket(account);
    ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
    await server.hook("clock", { ahead: 7.01 * DAY });
    await server.hook("alarm", { account: account.id });
    assert.equal(await closed(), 4001);
  });

  test("leaves nothing behind for addresses that were only tried", async () => {
    const email = newEmail();
    ok(await client.post("/v1/codes", { email, for: "sign-up" }));
    fails(await client.post("/v1/sign-in", { email, device: newDevice(), proofs: {} }), "wrong_proof");
    const { tables, alarm } = await inspectAddress(email);
    assert.deepEqual(tables, ["address"]);
    assert.ok(alarm > Date.now());
    await server.hook("address-alarm", { email });
    assert.deepEqual((await inspectAddress(email)).tables, ["address"]);
    await server.hook("clock", { ahead: 1.1 * DAY });
    await server.hook("address-alarm", { email });
    assert.deepEqual(await inspectAddress(email), { tables: [], alarm: null, facts: null });
    const { email: kept } = await client.signUp();
    await server.hook("clock", { ahead: 5 * DAY });
    await server.hook("address-alarm", { email: kept });
    assert.notEqual((await inspectAddress(kept)).facts.account, null);
  });
});

describe("a restored store", () => {
  test("has a new ID, and changes nothing about the account", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    ok(await account.upload(0, [record()]));
    const before = ok(await account.download());
    const { uploads } = before;
    ok(await account.upload(1, [record()]));
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
    const { closed } = await openSocket(account);
    const { facts } = await inspect(account);
    await server.hook("restore", { account: account.id, key: 1, uploads });
    assert.equal(await closed(), 4002);
    assert.deepEqual((await inspect(account)).facts, facts);
    const restored = ok(await account.download());
    assert.notEqual(restored.store, account.store);
    // Nobody can go back to before this, because the numbers and times are those of another store.
    assert.ok(restored.since > before.since && restored.since >= uploads.at(-1).at);
    assert.deepEqual([restored.last, restored.uploads], [1, uploads]);
    fails(await account.download(0, { store: account.store }), "store_changed");
    fails(await account.upload(2, [record()]), "store_changed");
    ok(await account.upload(1, [record()], { store: restored.store }));
  });

  test("under an earlier key takes no uploads until it's replaced", async () => {
    const account = await client.signUp();
    ok(await account.upload(0, [record()]));
    const { uploads } = ok(await account.download());
    await server.hook("clock", { ahead: 8 * DAY });
    const makeStore = async (key: number) => ok(await account.as(account.device, "POST", "/v1/stores", { key })).store as string;
    const second = await makeStore(2);
    const { password, old_keys, ...more } = newKey(account);
    ok(await account.upload(0, [record()], { store: second, key: 2 }));
    ok(await account.as(account.device, "POST", "/v1/stores/switch", { from: account.store, after: 1, to: second, last: 1, password, old_keys, ...more }));

    await server.hook("restore", { account: account.id, key: 1, uploads });
    const { store, key, last } = ok(await account.download());
    assert.deepEqual([key, last], [1, 1]);
    assert.equal((await account.overview()).key, 2);
    for (const key of [1, 2]) fails(await account.upload(1, [record()], { store, key }), "store_changed");
    // Someone who signs in now gets the old key to read it with.
    assert.deepEqual(ok(await account.signIn(account.device, { password: password.login })).old_keys, old_keys);

    // What replaces it is under the current key, and has something in it.
    for (const key of [1, 3]) fails(await account.as(account.device, "POST", "/v1/stores", { key }), "bad_request");
    const replaced = await makeStore(2);
    const doSwitch = (last: number) => account.as(account.device, "POST", "/v1/stores/switch", { from: store, after: 1, to: replaced, last });
    fails(await doSwitch(0), "bad_request");
    ok(await account.upload(0, [record()], { store: replaced, key: 2 }));
    ok(await doSwitch(1));
    ok(await account.upload(1, [record()], { store: replaced, key: 2 }));
    assert.equal((await account.overview()).key, 2);
  });
});

describe("a server of its own", { concurrency: true }, () => {
  const using = async (options: Options, work: (client: Client, server: TestServer) => Promise<void>) => {
    const own = await startServer(options);
    try {
      await work(new Client(own), own);
    } finally {
      await own.stop();
    }
  };

  test("with a small limit is full at some point, and can still be read", () =>
    using({ storeLimit: 1 }, async (client, server) => {
      const account = await client.signUp();
      let after = 0;
      for (; after < 10; after++) {
        const answer = await account.upload(after, [record(200_000)]);
        if (answer.status !== 200) {
          fails(answer, "full");
          break;
        }
      }
      assert.equal(after, 3);
      assert.equal(ok(await account.download()).last, 3);
      // Replacing the store with a smaller one makes room.
      await server.hook("clock", { ahead: 8 * DAY });
      const { store } = ok(await account.as(account.device, "POST", "/v1/stores", { key: 2 }));
      ok(await account.upload(0, [record()], { store, key: 2 }));
      ok(await account.as(account.device, "POST", "/v1/stores/switch", { from: account.store, after: 3, to: store, last: 1, ...newKey(account) }));
      ok(await account.upload(1, [record(200_000)], { store, key: 2 }));
    }));

  test("takes an IPv6 network of 64 bits for one person", () => {
    for (const address of ["2001:db8:1:2::1", "2001:db8:1:2:3:4:5:6", "2001:db8:1:2::"]) assert.equal(network(address), "2001:db8:1:2");
    assert.equal(network("2001:db8::1"), "2001:db8:0:0");
    assert.equal(network("::1"), "0:0:0:0");
    assert.equal(network("192.0.2.7"), "192.0.2.7");
  });

  test("slows down a network, but not devices it knows", () =>
    using({ networkLimit: 6 }, async (client) => {
      const account = await client.signUp(); // two calls
      const stranger = () => account.signIn(newDevice(), { password: bytes(32) });
      for (let tries = 0; tries < 4; tries++) fails(await stranger(), "wrong_proof");
      fails(await stranger(), "slow_down");
      fails(await client.post("/v1/codes", { email: newEmail(), for: "sign-up" }), "slow_down");
      fails(await client.post("/v1/salts", { email: newEmail() }), "slow_down");
      fails(await client.post("/v1/account/erase", { email: account.email, proofs: { code: "123456" } }), "slow_down");
      ok(await account.signIn(account.device, { password: account.password.login }));
      ok(await account.upload(0, [record()]));
      const ask = (device: Device) => account.as(device, "POST", "/v1/codes", { email: account.email, for: "account" });
      ok(await ask(account.device));
      fails(await ask(newDevice()), "slow_down");
    }));

  test("answers about addresses after the same time", () =>
    using({ evenAnswer: 400 }, async (client) => {
      const account = await client.signUp();
      for (const email of [account.email, newEmail()])
        for (const [path, body] of [
          ["/v1/salts", { email }], ["/v1/codes", { email, for: "recover" }], ["/v1/sign-in", { email, proofs: {}, device: newDevice() }],
          ["/v1/recover", { email, proofs: { code: "123456" }, device: newDevice() }],
          ["/v1/account/erase", { email, proofs: { code: "123456" } }], ["/v1/devices/sign-out", { email, devices: "all", proofs: { code: "123456" } }],
        ] as const) {
          const start = performance.now();
          await client.post(path, body);
          const time = performance.now() - start;
          assert.ok(time >= 395 && time < 700, `${path} took ${time} ms`);
        }
    }));

  test("as it would be deployed has no hooks, and sends with Cloudflare's email service", () =>
    using({ real: true }, async (client, { url, logs }) => {
      for (const hook of ["mail", "clock", "inspect"]) assert.equal((await fetch(`${url}/test/${hook}`, { method: "POST", body: "{}" })).status, 404);
      const email = newEmail();
      ok(await client.post("/v1/codes", { email, for: "sign-up" }));
      await until(async () => logs.some((line) => line.includes("send_email")));
      const letter = logs.find((line) => line.includes("send_email"))!;
      assert.match(letter, /From: "Tangent Sync" <sync@example.com>/);
      assert.ok(letter.includes(`To: ${email}`));
      const code = readFileSync(/Text: (.+)$/m.exec(letter)![1]!, "utf8").match(/^\d{6}$/m)![0];
      ok(await client.post("/v1/accounts", {
        email, code, account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice(),
      }));
    }));

  test("can stop a version of an app, which then only manages the account", () =>
    using({ stopped: [{ app: "Tangent", from: "1.2.0", before: "1.10.1" }, { app: "Other", before: "0.0.2" }] }, async (client) => {
      const account = await client.signUp();
      const call = (app: string, method: string, path: string, body?: object) =>
        client.send(method, path, body, { ...account.headers(), "sync-app": app });
      const read = (app: string) => call(app, "GET", "/v1/records?after=0");
      for (const app of ["Tangent/1.2.0", "Tangent/1.3.7", "Tangent/1.9.99", "Tangent/1.10.0", "tangent/1.3.0", "Other/0.0.1"]) fails(await read(app), "update_needed");
      for (const app of ["Tangent/1.1.99", "Tangent/1.10.1", "Tangent/1.11.0", "Tangent/2.0.0", "Tangents/1.3.0", "Other/0.0.2", "New/1.3.0"]) ok(await read(app));
      for (const app of ["", "Tangent", "Tangent/1.2", "Tangent/1.2.0 beta", "Tangent/one"]) fails(await read(app), "bad_request");

      const old = "Tangent/1.3.0";
      const upload = { store: account.store, key: 1, after: 0, records: [record()] };
      const rotate = { from: account.store, to: bytes(16), after: 0, last: 0 };
      for (const [path, body] of [["/v1/records", upload], ["/v1/stores", { key: 1 }], ["/v1/stores/switch", rotate]] as const)
        fails(await call(old, "POST", path, body), "update_needed");
      assert.deepEqual(ok(await read("Tangent/2.0.0")).uploads, []);

      const phone = newDevice();
      const proofs = { password: account.password.login, recovery: account.recovery.login };
      ok(await call(old, "GET", "/v1/account"));
      ok(await call(old, "POST", "/v1/sign-in", { email: account.email, proofs, device: phone }));
      ok(await call(old, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: proofs.password } }));
      ok(await call(old, "POST", "/v1/account/erase", { proofs }));
    }));

  test("with a wrong entry about versions doesn't look as if it worked", () =>
    using({ stopped: [{ app: "Tangent", before: "1,2,0" as "1.2.0" }] }, async (client) => {
      const account = await client.signUp();
      assert.equal((await client.send("GET", "/v1/records?after=0", undefined, { ...account.headers(), "sync-app": "Tangent/1.0.0" })).status, 503);
    }));

  for (const [what, options] of Object.entries({
    "without a proper secret": { secret: "too short" },
    "with another secret than the configuration says": { secretCheck: new Secrets("the secret that the accounts were made with").check() },
    "if the configuration doesn't say which secret": { secretCheck: "" },
  }))
    test(`${what} does nothing`, () =>
      using(options, async (client) => {
        for (const path of ["/v1/codes", "/v1/salts"]) {
          const { status, body } = await client.post(path, { email: newEmail(), for: "sign-up" });
          assert.deepEqual([status, body.error], [503, "unavailable"]);
        }
        const authorization = `Bearer ${[bytes(16), bytes(16), bytes(32)].join(".")}`;
        assert.equal((await client.send("GET", "/v1/account", undefined, { authorization })).status, 503);
      }));
});

test("nothing secret is stored in the clear or logged", async () => {
  const body = await signUpBody();
  const { store } = ok(await client.post("/v1/accounts", body));
  const account = accountOf(body, store);
  const proofs = { password: account.password.login };
  fails(await account.signIn(newDevice(), proofs), "code_needed");
  fails(await account.signIn(newDevice(), { ...proofs, code: otherCode(await client.lastCode(account.email)) }), "wrong_proof");
  const codes = [body.code, await client.lastCode(account.email)];
  const ticket = ok(await client.post("/v1/recover", { email: account.email, device: account.device, proofs: { recovery: account.recovery.login } })).ticket;
  const sent = record();
  ok(await account.upload(0, [sent]));
  await client.send("GET", "/v1/records?after=0&store=nonsense", undefined, account.headers());
  await server.hook("break-mail", { code: "E_DAILY_LIMIT_EXCEEDED" });
  for (const headers of [undefined, account.headers()])
    assert.equal((await client.post("/v1/codes", { email: account.email, for: "account" }, headers)).status, 503);
  ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs }));
  await server.hook("break-mail", { code: null });

  const secrets = [
    account.password.login, account.password.lock, account.recovery.login, account.recovery.lock, account.keyProof, account.device.token, ticket.split(".")[1]!,
  ];
  const stored = JSON.stringify([await inspect(account), await inspectAddress(account.email)]);
  for (const secret of secrets) assert.ok(!stored.includes(secret));
  for (const code of codes) assert.ok(!stored.includes(`"${code}"`));

  await until(async () => server.logs.some((line) => line.includes("sending an email failed")));
  const logs = server.logs.join("\n");
  assert.match(logs, /POST \/v1\/codes failed: Error/);
  for (const secret of [...secrets, ...codes, account.email, account.id, account.device.id, account.device.name, sent.sealed, sent.id, "no mail today"])
    assert.ok(!logs.includes(secret), `${secret} was logged`);
});
