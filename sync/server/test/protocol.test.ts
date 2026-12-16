// Section 7: every call and every error, over HTTP. With SYNC_SERVER these run against any server whose emails can be read through SYNC_HOOKS
// (see README.md). Some tests also need the hook for the clock, and are skipped without it.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { after, before, describe, test } from "node:test";
import { Account, Client, DAY, bytes, fails, newDevice, newEmail, newKey, newPassword, newRecovery, ok, openSocket, otherCode, record } from "./client.ts";
import { findServer, type TestServer } from "./server.ts";

let server: TestServer;
let client: Client;
before(async () => {
  server = await findServer();
  client = new Client(server);
});
after(() => server.stop());

const signUpBody = async (email = newEmail()) => ({
  email, code: await client.code(email, "sign-up"), account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32),
  device: newDevice(),
});

describe("codes", () => {
  test("a code works once, and only for what it was requested for", async () => {
    const email = newEmail();
    const body = await signUpBody(email);
    const other = await client.code(email, "new-address");
    fails(await client.post("/v1/accounts", { ...body, code: body.code === other ? otherCode(other) : other }), "wrong_proof");
    ok(await client.post("/v1/accounts", body));
    // Used by this account, so no other account can have it.
    fails(await client.post("/v1/accounts", { ...body, account: bytes(16) }), "wrong_proof");
  });

  test("a code allows five tries", async () => {
    const body = await signUpBody();
    for (let tries = 0; tries < 5; tries++) fails(await client.post("/v1/accounts", { ...body, code: otherCode(body.code) }), "wrong_proof");
    fails(await client.post("/v1/accounts", body), "wrong_proof");
    const other = await signUpBody();
    for (let tries = 0; tries < 4; tries++) fails(await client.post("/v1/accounts", { ...other, code: otherCode(other.code) }), "wrong_proof");
    ok(await client.post("/v1/accounts", other));
  });

  test("a new code replaces the one before", async () => {
    const body = await signUpBody();
    const second = await client.code(body.email, "sign-up");
    if (second !== body.code) fails(await client.post("/v1/accounts", body), "wrong_proof");
    ok(await client.post("/v1/accounts", { ...body, code: second }));
  });

  test("too many codes for one address slow down, with and without an account", async () => {
    const account = await client.signUp();
    for (const [email, already] of [[account.email, 1], [newEmail(), 0]] as const) {
      for (let sent: number = already; sent < 5; sent++) ok(await client.post("/v1/codes", { email, for: "recover" }));
      fails(await client.post("/v1/codes", { email, for: "recover" }), "slow_down");
      fails(await client.post("/v1/codes", { email: email.toUpperCase(), for: "sign-up" }), "slow_down");
    }
  });
});

describe("codes for a device that the account knows", () => {
  const ask = (account: Account, purpose: string, headers?: Record<string, string>, email = account.email) =>
    client.post("/v1/codes", { email, for: purpose }, headers);
  const use = (account: Account, code: string) => client.post("/v1/recover", { email: account.email, device: account.device, proofs: { code } });

  test("are separate from those that anyone can ask for, and both work once", async () => {
    const account = await client.signUp();
    const own = await client.code(account.email, "recover", account.headers());
    const theirs = await client.code(account.email, "recover");
    ok(await use(account, own));
    fails(await use(account, own), "wrong_proof");
    if (theirs !== own) ok(await use(account, theirs));
    fails(await use(account, theirs), "wrong_proof");
    // Only for what it was requested for, also here.
    const other = await client.code(account.email, "account", account.headers());
    fails(await use(account, other), "wrong_proof");
    const erase = (code: string) => account.as(account.device, "POST", "/v1/account/erase", { proofs: { code } });
    fails(await erase(otherCode(other)), "wrong_proof");
    ok(await erase(other));
  });

  test("are counted separately, for each device", async () => {
    const account = await client.signUp(); // one code for this address
    const phone = await account.addDevice();
    for (let sent = 1; sent < 5; sent++) ok(await ask(account, "account"));
    fails(await ask(account, "account"), "slow_down");
    for (const device of [account.device, phone]) {
      for (let sent = 0; sent < 5; sent++) ok(await ask(account, sent % 2 ? "account" : "recover", account.headers(device)));
      fails(await ask(account, "account", account.headers(device)), "slow_down");
      fails(await ask(account, "recover", account.headers(device)), "slow_down");
    }
    // And they don't count for the address.
    const another = await client.signUp();
    for (let sent = 0; sent < 5; sent++) ok(await ask(another, "account", another.headers()));
    ok(await ask(another, "account"));
  });

  test("need a credential that's right, and a wrong one is the same as none", async () => {
    const other = await client.signUp();
    const credentials: ((account: Account) => string | null)[] = [
      () => null, () => "", () => "nonsense", ({ id, device }) => `Bearer ${id}.${device.id}`, ({ id, device }) => `Bearer ${id}.${device.id}.${bytes(32)}`,
      ({ id, device }) => `Bearer ${id}.${bytes(16)}.${device.token}`, ({ device }) => `Bearer ${bytes(16)}.${device.id}.${device.token}`,
      () => other.headers().authorization,
    ];
    const seen = [];
    for (const credential of credentials) {
      const account = await client.signUp();
      const authorization = credential(account);
      const nobody = newEmail();
      await client.code(nobody, "sign-up"); // both addresses have had one code now
      for (const email of [account.email, nobody]) {
        const answers = [];
        for (let sent = 0; sent < 5; sent++) {
          const { status, body, headers } = await ask(account, "account", authorization === null ? {} : { authorization }, email);
          answers.push({ status, error: body.error, message: body.message, fields: Object.keys(body), headers: [...headers.keys()] });
        }
        assert.deepEqual(answers.map(({ status }) => status), [200, 200, 200, 200, 429], String(authorization));
        seen.push(answers);
      }
    }
    for (const answers of seen) assert.deepEqual(answers, seen[0]);
  });
});

describe("creating an account", () => {
  test("answers with the store and the time", async () => {
    const answer = ok(await client.post("/v1/accounts", await signUpBody()));
    assert.deepEqual(Object.keys(answer).sort(), ["now", "store"]);
    assert.match(answer.store, /^[\w-]{22}$/);
    assert.ok(Number.isSafeInteger(answer.now));
  });

  test("takes the known values of vectors.json", async () => {
    const { master, passwords, recovery, records } = JSON.parse(readFileSync(resolve(import.meta.dirname, "../../../docs/sync-protocol/vectors.json"), "utf8"));
    const { password: _, lock, ...password } = passwords[0];
    const body = {
      ...(await signUpBody()), password: { ...password, lock: lock.sealed }, recovery: { login: recovery.login, lock: recovery.lock.sealed },
      key_proof: master.key_proof,
    };
    const { store } = ok(await client.post("/v1/accounts", body));
    const account = new Account(client, { ...body, id: body.account, keyProof: body.key_proof, store });
    assert.equal(ok(await account.signIn(account.device, { password: password.login })).lock, lock.sealed);
    const sent = records.map(({ record }: any) => record);
    ok(await account.upload(0, sent));
    assert.deepEqual(ok(await account.download()).uploads[0].records, sent);
  });

  test("can be repeated after a lost answer, but not with anything else", async () => {
    const body = await signUpBody();
    const first = ok(await client.post("/v1/accounts", body));
    assert.equal(ok(await client.post("/v1/accounts", body)).store, first.store);
    fails(await client.post("/v1/accounts", { ...body, device: newDevice() }), "bad_request");
    fails(await client.post("/v1/accounts", { ...body, password: newPassword() }), "bad_request");
    fails(await client.post("/v1/accounts", { ...body, email: newEmail() }), "bad_request");
  });

  test("an address has one account, whatever its case", async () => {
    const account = await client.signUp();
    fails(await client.post("/v1/accounts", await signUpBody(account.email)), "taken");
    fails(await client.post("/v1/accounts", await signUpBody(account.email.toUpperCase())), "taken");
    assert.equal((await account.overview()).email, account.email);
  });

  test("two sign-ups with one address at once make one account", async () => {
    for (let round = 0; round < 10; round++) {
      const body = await signUpBody();
      const both = [body, { ...body, account: bytes(16), device: newDevice() }];
      const answers = await Promise.all(both.map((each) => client.post("/v1/accounts", each)));
      const won = answers.findIndex(({ status }) => status === 200);
      assert.notEqual(won, -1);
      assert.ok(["wrong_proof", "taken"].includes(answers[1 - won]!.body.error), JSON.stringify(answers[1 - won]!.body));
      const winner = both[won]!;
      ok(await client.post("/v1/sign-in", { email: body.email, device: winner.device, proofs: { password: winner.password.login } }));
    }
  });
});

describe("before signing in", () => {
  test("salts are the account's, or made up and steady", async () => {
    const account = await client.signUp();
    const real = ok(await client.post("/v1/salts", { email: account.email }));
    const { login: _, lock: __, ...parameters } = account.password;
    assert.deepEqual(real.current, parameters);
    const email = newEmail();
    const madeUp = ok(await client.post("/v1/salts", { email }));
    const again = ok(await client.post("/v1/salts", { email: email.toUpperCase() }));
    assert.deepEqual({ ...madeUp, now: 0 }, { ...again, now: 0 });
    assert.notEqual(madeUp.current.salt, madeUp.previous.salt);
    for (const answer of [real, madeUp])
      for (const each of [answer.current, answer.previous]) {
        assert.deepEqual({ ...each, salt: "" }, { salt: "", memory: 65_536, passes: 3, lanes: 4 });
        assert.equal(Buffer.from(each.salt, "base64url").length, 16);
      }
  });

  test("no answer shows whether an address has an account", async () => {
    const account = await client.signUp();
    const shape = (value: unknown): unknown =>
      value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([key, each]) => [key, shape(each)])) : typeof value;
    const tries = (email: string) => [
      ...["sign-up", "recover", "account", "new-address"].map((purpose) => ["/v1/codes", { email, for: purpose }] as const),
      ["/v1/salts", { email }] as const,
      ...[{}, { password: bytes(32) }, { password: bytes(32), code: "123456" }, { password: bytes(32), recovery: bytes(32) }].map((proofs) =>
        ["/v1/sign-in", { email, proofs, device: newDevice() }] as const),
      ...[{}, { code: "123456" }, { recovery: bytes(32), code: "123456" }, { previous: bytes(32), recovery: bytes(32) }].map((proofs) =>
        ["/v1/recover", { email, proofs, device: newDevice() }] as const),
      ["/v1/account/erase", { email, proofs: { code: "123456" } }] as const,
      ["/v1/devices/sign-out", { email, devices: "all", proofs: { code: "123456" } }] as const,
      ["/v1/accounts", {
        email, code: "123456", account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice(),
      }] as const,
    ];
    const answers = async (email: string) => {
      const all = [];
      for (const [path, body] of tries(email)) {
        const { status, body: answer, headers } = await client.post(path, body);
        all.push({ path, status, error: answer.error, message: answer.message, shape: shape(answer), headers: [...headers.keys()] });
      }
      return all;
    };
    assert.deepEqual(await answers(account.email), await answers(newEmail()));
  });

  test("both kinds of address also run into the same limit", async () => {
    const account = await client.signUp();
    for (const email of [account.email, newEmail()]) {
      for (let tries = 0; tries < 20; tries++) fails(await client.post("/v1/sign-in", { email, proofs: { password: bytes(32) }, device: newDevice() }), "wrong_proof");
      fails(await client.post("/v1/sign-in", { email, proofs: { password: bytes(32) }, device: newDevice() }), "slow_down");
      fails(await client.post("/v1/recover", { email, proofs: { recovery: bytes(32) }, device: newDevice() }), "slow_down");
    }
    // The right password doesn't help a stranger now. A known device isn't affected, and has its own limit.
    const proofs = { password: account.password.login };
    fails(await account.signIn(newDevice(), proofs), "slow_down");
    ok(await account.signIn(account.device, proofs));
    for (let tries = 0; tries < 10; tries++) fails(await account.signIn(account.device, { password: bytes(32) }), "wrong_proof");
    fails(await account.signIn(account.device, proofs), "slow_down");
  });
});

describe("signing in", () => {
  test("on a new device takes the password and an emailed code", async () => {
    const account = await client.signUp();
    const device = newDevice("Ada's phone");
    const proofs = { password: account.password.login };
    fails(await account.signIn(device, proofs), "code_needed");
    const code = await client.lastCode(account.email);
    fails(await account.signIn(device, { ...proofs, code: otherCode(code) }), "wrong_proof");
    const answer = ok(await account.signIn(device, { ...proofs, code }));
    assert.deepEqual({ ...answer, now: 0 }, {
      account: account.id, key: 1, lock: account.password.lock, old_keys: [], store: account.store, now: 0,
    });
    assert.equal((await account.overview(device)).devices.length, 2);
    // A code works once. The device itself can repeat the call if the answer was lost.
    fails(await account.signIn(newDevice(), { ...proofs, code }), "wrong_proof");
    ok(await account.signIn(device, { ...proofs, code }));
    assert.ok((await client.letters(account.email)).some(({ subject, text }) => subject === "A new device is signed in" && text.includes("Ada's phone")));
  });

  test("works with the recovery key instead of a code", async () => {
    const account = await client.signUp();
    ok(await account.signIn(newDevice(), { password: account.password.login, recovery: account.recovery.login }));
    fails(await account.signIn(newDevice(), { password: account.password.login, recovery: bytes(32) }), "wrong_proof");
    fails(await account.signIn(newDevice(), { recovery: account.recovery.login }), "wrong_proof");
  });

  test("needs the device's own token", async () => {
    const account = await client.signUp();
    const stolenId = { ...newDevice(), id: account.device.id };
    fails(await account.signIn(stolenId, { password: account.password.login, recovery: account.recovery.login }), "bad_request");
    fails(await account.as(stolenId, "GET", "/v1/account"), "signed_out");
  });

  test("allows 50 devices", async (t) => {
    if (!server.hasClock) return t.skip("needs the hook for the clock");
    const account = await client.signUp();
    const phones = await Promise.all(Array.from({ length: 19 }, () => account.addDevice()));
    const restOfHour = await server.hook("clock", { ahead: 3_700_000 }).then(() => Promise.all(Array.from({ length: 20 }, () => account.addDevice())));
    await server.hook("clock", { ahead: 2 * 3_700_000 });
    for (let more = phones.length + restOfHour.length + 1; more < 50; more++) await account.addDevice();
    fails(await account.signIn(newDevice(), { password: account.password.login, recovery: account.recovery.login }), "full");
    ok(await account.as(phones[0], "POST", "/v1/devices/sign-out", { devices: [phones[0]!.id] }));
    await account.addDevice();
    await server.hook("clock", { ahead: 0 });
  });

  test("a credential that isn't right is always signed_out", async () => {
    const account = await client.signUp();
    const { id, token } = account.device;
    for (const text of [
      "", "Bearer", `Bearer ${account.id}`, `Bearer ${account.id}.${id}`, `Bearer ${account.id}.${id}.${bytes(32)}`, `Bearer ${bytes(16)}.${id}.${token}`,
      `Bearer ${account.id}.${bytes(16)}.${token}`, `Bearer ${account.id}.${id}.${token}.x`, `Basic ${account.id}.${id}.${token}`,
    ])
      for (const [method, path, body] of [
        ["GET", "/v1/account", undefined], ["GET", "/v1/records", undefined], ["POST", "/v1/account/keep", {}], ["POST", "/v1/stores", { key: 1 }],
        ["POST", "/v1/records", { store: account.store, key: 1, after: 0, records: [record()] }],
      ] as const)
        fails(await client.send(method, path, body, { authorization: text }), "signed_out");
  });
});

describe("recovering", () => {
  test("with the recovery key and a code, on a new device", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const device = newDevice("New laptop");
    const code = await client.code(account.email, "recover");
    const proofs = { recovery: account.recovery.login, code };
    const { ticket, now, ...rest } = ok(await client.post("/v1/recover", { email: account.email, proofs, device }));
    assert.ok(now);
    assert.deepEqual(rest, { account: account.id, key: 1, lock: account.recovery.lock });
    fails(await account.as(device, "GET", "/v1/account"), "signed_out");

    const password = newPassword();
    const finish = { ticket, password, key_proof: account.keyProof };
    fails(await client.post("/v1/recover/finish", { ...finish, key_proof: bytes(32) }), "wrong_proof");
    fails(await client.post("/v1/recover/finish", { ...finish, ticket: `${account.id}.${bytes(32)}` }), "wrong_proof");
    fails(await client.post("/v1/recover/finish", { ...finish, ticket: `${bytes(16)}.${ticket.split(".")[1]}` }), "wrong_proof");
    fails(await client.post("/v1/recover/finish", { ...finish, ticket: "nonsense" }), "wrong_proof");
    const answer = ok(await client.post("/v1/recover/finish", finish));
    assert.deepEqual({ ...answer, now: 0 }, { account: account.id, key: 1, lock: password.lock, old_keys: [], store: account.store, now: 0 });
    fails(await client.post("/v1/recover/finish", finish), "wrong_proof");

    fails(await account.as(account.device, "GET", "/v1/account"), "signed_out");
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    const overview = await account.overview(device);
    assert.deepEqual(overview.devices.map(({ id }: { id: string }) => id), [device.id]);
    assert.equal(overview.reset_wait_until, answer.now + 7 * DAY);
    const salts = ok(await client.post("/v1/salts", { email: account.email }));
    assert.equal(salts.current.salt, password.salt);
    assert.equal(salts.previous.salt, account.password.salt);
  });

  test("a ticket ends when the account changes", async () => {
    const account = await client.signUp();
    const recover = async () => ok(await client.post("/v1/recover", {
      email: account.email, device: account.device, proofs: { recovery: account.recovery.login },
    })).ticket;
    const finish = (ticket: string) => client.post("/v1/recover/finish", { ticket, password: newPassword(), key_proof: account.keyProof });
    const ticket = await recover();
    const password = newPassword();
    ok(await account.as(account.device, "POST", "/v1/account/password", {
      proofs: { password: account.password.login }, password, key_proof: account.keyProof,
    }));
    fails(await finish(ticket), "wrong_proof");
    const older = await recover();
    const newer = await recover();
    fails(await finish(older), "wrong_proof");
    ok(await finish(newer));
  });

  test("the lock belongs to the proof used", async () => {
    const account = await client.signUp();
    ok(await account.as(account.device, "POST", "/v1/account/password", {
      proofs: { password: account.password.login }, password: newPassword(), key_proof: account.keyProof,
    }));
    const recover = async (proofs: object) => ok(await client.post("/v1/recover", { email: account.email, device: account.device, proofs })).lock;
    assert.equal(await recover({ recovery: account.recovery.login }), account.recovery.lock);
    assert.equal(await recover({ code: await client.code(account.email, "recover") }), null);
    const previous = account.password.login;
    assert.equal(await recover({ previous, code: await client.code(account.email, "recover") }), account.password.lock);
    assert.equal(await recover({ previous, recovery: account.recovery.login }), account.recovery.lock);
  });
});

describe("the account", () => {
  test("describes itself", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice("Ada's phone");
    const { now, ...overview } = await account.overview(phone);
    const [first, second] = overview.devices;
    assert.ok(now < overview.established_at && overview.established_at <= now + 7 * DAY);
    assert.deepEqual(overview, {
      email: account.email, key: 1, established_at: second.established_at, reset_wait_until: null, request: null, erase_at: null,
      devices: [
        { id: account.device.id, name: "Ada's MacBook", established_at: first.established_at },
        { id: phone.id, name: "Ada's phone", established_at: second.established_at },
      ],
    });
  });

  test("changing the password keeps or signs out the others", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const change = async (more: object) => {
      const password = newPassword();
      ok(await account.as(account.device, "POST", "/v1/account/password", {
        proofs: { password: account.password.login }, password, key_proof: account.keyProof, ...more,
      }));
      account.password = password;
    };
    await change({});
    await account.overview(phone);
    await change({ sign_out_others: false });
    await account.overview(phone);
    await change({ sign_out_others: true });
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    assert.equal(ok(await account.signIn(account.device, { password: account.password.login })).lock, account.password.lock);
  });

  test("locks can't be replaced without the key proof", async () => {
    const account = await client.signUp();
    const proofs = { password: account.password.login };
    const wrong = { proofs, key_proof: bytes(32) };
    fails(await account.as(account.device, "POST", "/v1/account/password", { ...wrong, password: newPassword() }), "wrong_proof");
    fails(await account.as(account.device, "POST", "/v1/account/recovery-key", { ...wrong, recovery: newRecovery() }), "wrong_proof");
    ok(await account.signIn(account.device, proofs));
  });

  test("a device signs out itself without proof", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    fails(await account.as(phone, "POST", "/v1/devices/sign-out", { devices: "others" }), "wrong_proof");
    fails(await account.as(phone, "POST", "/v1/devices/sign-out", { devices: "all" }), "wrong_proof");
    fails(await account.as(phone, "POST", "/v1/devices/sign-out", { devices: [phone.id, account.device.id] }), "wrong_proof");
    ok(await account.as(phone, "POST", "/v1/devices/sign-out", { devices: [phone.id] }));
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: "all" }));
    fails(await account.as(account.device, "GET", "/v1/account"), "signed_out");
  });

  test("a new address needs a code sent there", async (t) => {
    if (!server.hasClock) return t.skip("needs the hook for the clock");
    const account = await client.signUp();
    const taken = await client.signUp();
    await server.hook("clock", { ahead: 8 * DAY });
    const change = (email: string, newCode: string) => account.as(account.device, "POST", "/v1/account/email", {
      proofs: { password: account.password.login, recovery: account.recovery.login }, email, new_code: newCode,
    });
    const email = newEmail();
    const code = await client.code(email, "new-address");
    fails(await change(email, otherCode(code)), "wrong_proof");
    fails(await change(taken.email, await client.code(taken.email, "new-address")), "taken");
    ok(await change(email, code));
    assert.equal((await account.overview()).email, email);
    assert.ok((await client.letters(account.email)).some(({ subject }) => subject === "Your email address was changed"));
    assert.ok((await client.letters(email)).some(({ subject }) => subject === "Your email address was changed"));

    // The new address signs in, and the old one is free.
    const proofs = { password: account.password.login };
    fails(await client.post("/v1/sign-in", { email: account.email, proofs, device: account.device }), "wrong_proof");
    ok(await client.post("/v1/sign-in", { email, proofs, device: account.device }));
    await client.signUp(account.email);
    await server.hook("clock", { ahead: 0 });
  });
});

describe("records", () => {
  test("come back as they were, with their number and time", async () => {
    const account = await client.signUp();
    const first = [record(), record(300, { days: 90 })];
    const { n, now } = ok(await account.upload(0, first));
    assert.equal(n, 1);
    const second = [{ ...record(), extra: "dropped" }];
    assert.equal(ok(await account.upload(1, second)).n, 2);
    const all = ok(await account.download());
    assert.ok(all.since > 0 && all.since <= now);
    const { extra: _, ...stored } = second[0]!;
    assert.deepEqual({ ...all, now: 0 }, {
      store: account.store, key: 1, since: all.since, last: 2, now: 0, more: false,
      uploads: [{ n: 1, at: now, records: first }, { n: 2, at: all.uploads[1].at, records: [stored] }],
    });
    assert.deepEqual(ok(await account.download(1, { store: account.store })).uploads, [all.uploads[1]]);
    assert.deepEqual(ok(await account.download(2)).uploads, []);
    assert.equal(ok(await account.as(account.device, "GET", "/v1/records")).last, 2);
  });

  test("a device that hasn't seen everything is behind, in both orders", async () => {
    for (const turn of [0, 1]) {
      const account = await client.signUp();
      const phone = await account.addDevice();
      const [first, second] = turn === 0 ? [account.device, phone] : [phone, account.device];
      assert.equal(ok(await account.upload(0, [record()], { device: first })).n, 1);
      assert.equal(fails(await account.upload(0, [record()], { device: second }), "behind").last, 1);
      assert.equal(ok(await account.upload(1, [record()], { device: second })).n, 2);
      fails(await account.upload(5, [record()], { device: first }), "behind");
    }
  });

  test("of two uploads at once, one is stored", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    for (let last = 0; last < 25; last++) {
      const records = [[record()], [record()]];
      const answers = await Promise.all([account.upload(last, records[0]!), account.upload(last, records[1]!, { device: phone })]);
      const won = answers.findIndex(({ status }) => status === 200);
      assert.equal(ok(answers[won]!).n, last + 1);
      assert.equal(fails(answers[1 - won]!, "behind").last, last + 1);
      assert.deepEqual(ok(await account.download(last)).uploads[0].records, records[won]);
    }
  });

  test("an upload repeated after a lost answer isn't stored twice", async () => {
    const account = await client.signUp();
    const records = [record()];
    ok(await account.upload(0, records));
    assert.equal(fails(await account.upload(0, records), "behind").last, 1);
    const { uploads } = ok(await account.download());
    assert.deepEqual(uploads.map(({ records }: any) => records), [records]);
  });

  test("another store, key or a position that can't be is store_changed", async () => {
    const account = await client.signUp();
    ok(await account.upload(0, [record()]));
    fails(await account.upload(1, [record()], { store: bytes(16) }), "store_changed");
    fails(await account.upload(1, [record()], { key: 2 }), "store_changed");
    fails(await account.download(0, { store: bytes(16) }), "store_changed");
    fails(await account.download(2), "store_changed");
    assert.equal(ok(await account.download()).last, 1);
  });

  test("have limits", async () => {
    const account = await client.signUp();
    ok(await account.upload(0, [record(256 * 1024)]));
    fails(await account.upload(1, [record(256 * 1024 + 1)]), "too_large");
    const same = record();
    fails(await account.upload(1, [same, record(), same]), "bad_request");
    const body = (length: number) => {
      const start = JSON.stringify({ store: account.store, key: 1, after: 1, records: [record(200_000), record(200_000), record(200_000)] });
      return start + " ".repeat(length - start.length);
    };
    const post = (text: string) => client.post("/v1/records", text, account.headers());
    fails(await post(body(1024 * 1024 + 1)), "too_large");
    ok(await post(body(1024 * 1024)));
    // Without a length in advance the server has to count.
    const stream = new Blob([body(1024 * 1024 + 1)]).stream();
    const response = await fetch(`${server.url}/v1/records`, { method: "POST", headers: { "sync-app": "Test/1.0.0", ...account.headers() }, body: stream, duplex: "half" } as RequestInit);
    assert.equal(response.status, 413);
    assert.equal(((await response.json()) as any).error, "too_large");
  });

  test("come in parts of about 1 MiB", async () => {
    const account = await client.signUp();
    const sent = [];
    for (let after = 0; after < 14; after++) {
      const records = after === 5 ? [record(240_000), record(240_000), record(240_000)] : [record(150_000)];
      sent.push(records);
      ok(await account.upload(after, records));
    }
    const got = [];
    let parts = 0;
    for (let after = 0, more = true; more; parts++) {
      const answer = ok(await account.download(after, { store: account.store }));
      assert.ok(JSON.stringify(answer).length < 1024 * 1024 + 500);
      assert.equal(answer.last, 14);
      assert.ok(answer.uploads.length > 0);
      got.push(...answer.uploads);
      after = answer.uploads.at(-1).n;
      more = answer.more;
    }
    assert.deepEqual(got.map(({ n }) => n), Array.from({ length: 14 }, (_, index) => index + 1));
    assert.deepEqual(got.map(({ records }) => records), sent);
    assert.ok(parts >= 4);
  });
});

describe("replacing the store", () => {
  let weeks = 0;
  after(() => server.hasClock && server.hook("clock", { ahead: 0 }));
  /** With an account whose first device is established. */
  const replacing = (name: string, work: (account: Account) => Promise<void>) =>
    test(name, async (t) => {
      if (!server.hasClock) return t.skip("needs the hook for the clock");
      const account = await client.signUp();
      await server.hook("clock", { ahead: ++weeks * 8 * DAY });
      await work(account);
    });
  const askForStore = (account: Account, key = 2, device = account.device) => account.as(device, "POST", "/v1/stores", { key });
  const makeStore = async (account: Account, device = account.device) => ok(await askForStore(account, 2, device)).store as string;
  const doSwitch = (account: Account, body: object, device = account.device) =>
    account.as(device, "POST", "/v1/stores/switch", { ...newKey(account), ...body });

  replacing("writes a new one next to it and switches", async (account) => {
    const phone = await account.addDevice();
    const sockets = [await openSocket(account), await openSocket(account, phone)];
    ok(await account.upload(0, [record()]));
    const to = await makeStore(account);
    const records = [record()];
    ok(await account.upload(0, records, { store: to, key: 2 }));
    ok(await account.upload(1, [record()], { store: to, key: 2 }));
    // Only this device sees it before the switch.
    assert.equal(ok(await account.download(0, { store: to })).uploads.length, 2);
    fails(await account.download(0, { store: to, device: phone }), "store_changed");
    fails(await account.upload(2, [record()], { store: to, key: 2, device: phone }), "store_changed");
    assert.equal(ok(await account.download()).store, account.store);

    const from = account.store;
    ok(await doSwitch(account, { from, after: 1, to, last: 2 }));
    const { store, key, uploads } = ok(await account.download());
    assert.deepEqual([store, key, uploads[0].records], [to, 2, records]);
    fails(await account.download(1, { store: from }), "store_changed");
    fails(await account.upload(1, [record()], { store: from }), "store_changed");
    ok(await account.upload(2, [record()], { store: to, key: 2 }));
    // Repeating the call after a lost answer shows that the store isn't the old one any more.
    fails(await doSwitch(account, { from, after: 1, to, last: 2 }), "store_changed");
    assert.deepEqual(await Promise.all(sockets.map(({ closed }) => closed())), [4002, 4001]);
  });

  replacing("an unfinished store is never switched to", async (account) => {
    ok(await account.upload(0, [record()]));
    const to = await makeStore(account);
    ok(await account.upload(0, [record()], { store: to, key: 2 }));
    const body = { from: account.store, after: 1, to };
    for (const last of [0, 2]) fails(await doSwitch(account, { ...body, last }), "bad_request");
    assert.equal(ok(await account.download()).store, account.store);
    ok(await doSwitch(account, { ...body, last: 1 }));
  });

  replacing("an empty store never takes the place of one with something in it", async (account) => {
    const { uploads } = (ok(await account.upload(0, [record()])), ok(await account.download()));
    const to = await makeStore(account);
    fails(await doSwitch(account, { from: account.store, after: 1, to, last: 0 }), "bad_request");
    const { store, key, ...now } = ok(await account.download());
    assert.deepEqual([store, key, now.uploads], [account.store, 1, uploads]);
    assert.equal((await account.overview()).key, 1);
  });

  replacing("but an account without anything in it can have a new key", async (account) => {
    const other = await client.signUp();
    ok(await other.upload(0, [record(156, { days: 1 })]));
    await server.hook("clock", { ahead: ++weeks * 8 * DAY });
    for (const [each, after] of [[account, 0], [other, 1]] as const)
      ok(await doSwitch(each, { from: each.store, after, to: await makeStore(each), last: 0 }));
  });

  replacing("a switch that misses an upload is behind", async (account) => {
    const phone = await account.addDevice();
    const to = await makeStore(account);
    ok(await account.upload(0, [record()], { store: to, key: 2 }));
    ok(await account.upload(0, [record()], { device: phone }));
    const body = { from: account.store, to, last: 1 };
    assert.equal(fails(await doSwitch(account, { ...body, after: 0 }), "behind").last, 1);
    const answers = await Promise.all([doSwitch(account, { ...body, after: 1 }), account.upload(1, [record()], { device: phone })]);
    assert.deepEqual(answers.map(({ body: { error = "ok" } }) => error).sort(), answers[0]!.status === 200 ? ["ok", "signed_out"] : ["behind", "ok"]);
  });

  replacing("only the device that made a store can switch to it", async (account) => {
    const phone = await account.addDevice();
    const to = await makeStore(account);
    fails(await doSwitch(account, { from: account.store, after: 0, to, last: 0 }, phone), "store_changed");
    fails(await doSwitch(account, { from: account.store, after: 0, to: bytes(16), last: 0 }), "store_changed");
    fails(await doSwitch(account, { from: account.store, after: 0, to: account.store, last: 0 }), "store_changed");
    // Another one by the same device replaces it.
    const newer = await makeStore(account);
    fails(await doSwitch(account, { from: account.store, after: 0, to, last: 0 }), "store_changed");
    ok(await doSwitch(account, { from: account.store, after: 0, to: newer, last: 0 }));
  });

  replacing("a healthy store is only replaced with the next master key", async (account) => {
    for (const key of [0, 1, 3]) fails(await askForStore(account, key), "bad_request");
    const to = await makeStore(account);
    fails(await account.upload(0, [record()], { store: to, key: 1 }), "store_changed");
    ok(await account.upload(0, [record()], { store: to, key: 2 }));
    const body = { from: account.store, after: 0, to, last: 1 };
    fails(await account.as(account.device, "POST", "/v1/stores/switch", body), "bad_request");
    ok(await doSwitch(account, body));
    for (const key of [1, 2, 4]) fails(await askForStore(account, key), "bad_request");
  });

  replacing("at most four devices can do it at once", async (account) => {
    const devices = [account.device];
    for (let more = 0; more < 4; more++) devices.push(await account.addDevice());
    for (const device of devices.slice(0, 4)) await makeStore(account, device);
    fails(await askForStore(account, 2, devices[4]), "slow_down");
    await makeStore(account, devices[0]);
  });
});

// At once, because Miniflare takes 10 seconds to end a connection after the last close frame.
describe("the socket", { concurrency: true }, () => {
  test("delivers uploads by other devices, in order", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const [mac, mobile] = [await openSocket(account), await openSocket(account, phone)];
    assert.equal(mac.socket.protocol, "tangent-sync-1");
    const records = [record(), record(200_000)];
    const { now } = ok(await account.upload(0, records));
    ok(await account.upload(1, [record()]));
    ok(await account.upload(2, [record()], { device: phone }));
    const [first, second] = (await mobile.received(2)).map((text) => JSON.parse(text));
    assert.deepEqual(first, { store: account.store, upload: { n: 1, at: now, records } });
    assert.equal(second.upload.n, 2);
    assert.equal(JSON.parse((await mac.received(1))[0]!).upload.n, 3);
    assert.equal(mobile.messages.length, 2);
    // Uploads to a store that isn't current concern nobody else.
    const { store } = ok(await account.as(account.device, "POST", "/v1/stores", { key: 2 }));
    ok(await account.upload(0, [record()], { store, key: 2 }));
    mobile.socket.send("ping");
    assert.equal((await mobile.received(3))[2], "pong");
    mac.socket.close();
    mobile.socket.close();
  });

  test("closes with 4001 when the device is signed out, and only then", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const [mac, mobile] = [await openSocket(account), await openSocket(account, phone)];
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
    assert.equal(await mobile.closed(), 4001);
    mac.socket.send("ping");
    assert.equal((await mac.received(1))[0], "pong");
    ok(await client.post("/v1/devices/sign-out", { email: account.email, devices: "all", proofs: { code: await client.code(account.email, "account") } }));
    assert.equal(await mac.closed(), 4001);
  });

  test("replaces an older one of the same device, and takes only pings", async () => {
    const account = await client.signUp();
    const first = await openSocket(account);
    const second = await openSocket(account);
    assert.equal(await first.closed(), 1000);
    second.socket.send("hello");
    assert.equal(await second.closed(), 1008);
  });

  test("needs a credential and the protocol", async () => {
    const account = await client.signUp();
    await assert.rejects(openSocket(account, newDevice()));
    fails(await client.send("GET", "/v1/socket").then((answer) => ({ ...answer, status: answer.status === 426 ? 400 : answer.status })), "bad_request");
  });
});

describe("anything that isn't right", () => {
  test("is a bad_request and changes nothing", async () => {
    const account = await client.signUp();
    const headers = account.headers();
    const key_proof = account.keyProof;
    const proofs = { password: account.password.login };
    const good = { email: newEmail(), code: "123456", account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof, device: newDevice() };
    const upload = { store: account.store, key: 1, after: 0, records: [record()] };
    const wrong: [string, unknown][] = [
      ["/v1/codes", {}], ["/v1/codes", { email: newEmail() }], ["/v1/codes", { email: newEmail(), for: "fun" }], ["/v1/codes", { email: newEmail(), for: "sign-in" }],
      ...["ada", "ada@", "@example.com", "a b@example.com", "a@b@example.com", 5, "ada@example.com\r\nBcc: eve@example.com", `${"a".repeat(250)}@example.com`]
        .map((email) => ["/v1/salts", { email }] as [string, unknown]),
      ...["nonsense", "[]", "null", "5", '"text"', "{", "{\"a\":"].map((text) => ["/v1/salts", text] as [string, unknown]),
      ["/v1/accounts", { ...good, code: 123456 }], ["/v1/accounts", { ...good, code: "12345" }], ["/v1/accounts", { ...good, code: "１２３４５６" }],
      ["/v1/accounts", { ...good, account: bytes(15) }], ["/v1/accounts", { ...good, account: bytes(17) }], ["/v1/accounts", { ...good, account: `${bytes(16)}==` }],
      ["/v1/accounts", { ...good, account: bytes(16).slice(0, 21) + "B" }], ["/v1/accounts", { ...good, key_proof: undefined }],
      ["/v1/accounts", { ...good, device: { ...newDevice(), name: "" } }], ["/v1/accounts", { ...good, device: { ...newDevice(), name: "a\nb" } }],
      ["/v1/accounts", { ...good, device: { ...newDevice(), name: "a".repeat(101) } }], ["/v1/accounts", { ...good, recovery: { login: bytes(32) } }],
      ...[{ salt: bytes(8) }, { memory: 65_535 }, { memory: 65_537 }, { memory: 131_072 }, { memory: "65536" }, { passes: 2 }, { passes: 4 }, { passes: "3" }, { passes: undefined },
        { lanes: 1 }, { lanes: 8 }, { lock: bytes(59) }, { login: bytes(16) }]
        .map((part) => ["/v1/accounts", { ...good, password: { ...newPassword(), ...part } }] as [string, unknown]),
      ["/v1/sign-in", { email: account.email, proofs, device: {} }], ["/v1/sign-in", { email: account.email, proofs: [], device: newDevice() }],
      ["/v1/sign-in", { email: account.email, proofs: { password: "short" }, device: newDevice() }],
      ["/v1/recover", { email: account.email, proofs: { code: "abcdef" }, device: newDevice() }],
      ["/v1/recover/finish", { ticket: "x", password: newPassword() }],
      ["/v1/account/password", { proofs, key_proof }], ["/v1/account/password", { proofs, key_proof, password: newPassword(), sign_out_others: "yes" }],
      ["/v1/account/recovery-key", { proofs, key_proof }], ["/v1/account/email", { proofs, email: newEmail() }],
      ["/v1/devices/sign-out", { proofs }], ["/v1/devices/sign-out", { proofs, devices: "everyone" }], ["/v1/devices/sign-out", { proofs, devices: ["x"] }],
      ...[
        { store: "x" }, { store: undefined }, { key: 0 }, { key: "1" }, { after: -1 }, { after: 1.5 }, { after: 2 ** 53 }, { records: undefined }, { records: [] }, { records: {} },
        { records: [null] }, { records: [record(27)] }, { records: [record(156, { id: bytes(15) })] }, { records: [record(156, { days: 65_536 })] }, { records: [record(156, { days: -1 })] },
        { records: [record(156, { sealed: "!".repeat(80) })] },
        { records: [record(156, { sealed: 5 })] },
      ].map((part) => ["/v1/records", { ...upload, ...part }] as [string, unknown]),
      ["/v1/stores", {}], ["/v1/stores/switch", {}], ["/v1/stores/switch", { from: account.store, after: 0, to: account.store }],
      ["/v1/stores/switch", {
        from: account.store, after: 0, to: account.store, last: 0, proofs, password: newPassword(), recovery: newRecovery(), key_proof, old_keys: [],
        old_key_proof: bytes(31),
      }],
    ];
    for (const [path, body] of wrong) {
      const { status, body: answer } = await client.post(path, body, headers);
      assert.equal(answer.error, "bad_request", `${path} ${JSON.stringify(body)} answered ${status} ${JSON.stringify(answer)}`);
      assert.equal(status, 400);
    }
    for (const query of ["after=x", "after=-1", "after=1.5", "after=", "store=x", "after=99999999999999999999"])
      fails(await client.send("GET", `/v1/records?${query}`, undefined, headers), "bad_request");
    assert.equal(ok(await account.download()).last, 0);
    assert.equal((await account.overview()).devices.length, 1);
  });

  test("unknown calls are 404", async () => {
    for (const [method, path] of [["GET", "/"], ["GET", "/v1/codes"], ["POST", "/v1/nothing"], ["POST", "/v2/records"], ["POST", "/v1/account"]] as const) {
      const { status, body } = await client.send(method, path, method === "POST" ? {} : undefined);
      assert.equal(status, 404);
      assert.equal(body.error, "bad_request");
    }
  });
});
