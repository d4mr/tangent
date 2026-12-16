// Section 6: the table of proofs for every call and every set of proofs, and the waiting periods. Needs the hooks for mail, the clock and looking
// inside an account.
import assert from "node:assert/strict";
import { after, before, beforeEach, describe, test } from "node:test";
import { Account, Client, DAY, bytes, fails, newDevice, newEmail, newPassword, newRecovery, ok, otherCode, record, type Device } from "./client.ts";
import { findServer, type Answer, type TestServer } from "./server.ts";

let server: TestServer;
let client: Client;
const clock = (days: number) => server.hook("clock", { ahead: days * DAY });
before(async () => {
  server = await findServer();
  client = new Client(server);
});
beforeEach(() => clock(0));
after(() => server.stop());

const facts = async (account: Account) => (await server.hook("inspect", { account: account.id })).facts;
const inParallel = async <T, R>(items: T[], work: (item: T) => Promise<R>): Promise<R[]> => {
  const results: R[] = [];
  let next = 0;
  await Promise.all(Array.from({ length: 12 }, async () => {
    for (let index = next++; index < items.length; index = next++) results[index] = await work(items[index]!);
  }));
  return results;
};

// The table of section 6.2, written down a second time.

type Who = "established" | "new" | "known" | "stranger";
type Typed = "password" | "recovery" | "previous" | "code";
type Shown = { who: Who } & Record<Typed, boolean>;
interface Case extends Shown { call: string; wrong: Typed | null }

const signedIn = ({ who }: Shown) => who === "established" || who === "new";
const count = (...proofs: boolean[]) => proofs.filter(Boolean).length;

const replace = (s: Shown, withoutThird: string) => {
  if (s.who === "known") return "signed_out";
  if (!s.password || (withoutThird === "wrong_proof" && !s.recovery && !s.code)) return "wrong_proof";
  if (s.who === "new") return "must_wait";
  return s.recovery || s.code ? "ok" : withoutThird;
};

const EXPECTED: Record<string, { who: Who[]; purpose: string; expect: (shown: Shown) => string }> = {
  "sign in": {
    who: ["established", "new", "known", "stranger"], purpose: "sign-in",
    expect: (s) =>
      !s.password ? "wrong_proof" : s.who !== "stranger" || s.recovery || s.code ? "ok" : "code_needed",
  },
  "set a password without the current one": {
    who: ["established", "new", "known", "stranger"], purpose: "recover",
    expect: (s) => {
      const reset = count(s.recovery, signedIn(s), s.code) >= 2 || (s.recovery && s.who === "known");
      const undo = s.previous && (s.recovery || (s.code && s.who !== "stranger"));
      return reset || undo ? "ok" : "wrong_proof";
    },
  },
  "change the password": {
    who: ["established", "new", "known"], purpose: "account",
    expect: (s) => (s.who === "known" ? "signed_out" : s.password ? "ok" : "wrong_proof"),
  },
  "replace the recovery key": { who: ["established", "new", "known"], purpose: "account", expect: (s) => replace(s, "later") },
  "replace the address": { who: ["established", "new", "known"], purpose: "account", expect: (s) => replace(s, "later") },
  "replace the master key": { who: ["established", "new", "known"], purpose: "account", expect: (s) => replace(s, "wrong_proof") },
  "sign out other devices": {
    who: ["established", "new", "known", "stranger"], purpose: "account",
    expect: (s) => (s.who === "known" ? "signed_out" : (s.password && signedIn(s)) || s.code ? "ok" : "wrong_proof"),
  },
  "erase the account": {
    who: ["established", "new", "known", "stranger"], purpose: "account",
    expect: (s) => (s.who === "known" ? "signed_out" : (s.password && signedIn(s)) || s.code ? "ok" : "wrong_proof"),
  },
};

interface Everything { account: Account; devices: Record<Who, Device>; previous: string }

/** An account with one device of each kind, a previous password, and a code for the call. */
async function prepare(account: Account, known: Device): Promise<Everything> {
  ok(await account.as(known, "POST", "/v1/devices/sign-out", { devices: [known.id] }));
  const fresh = await account.addDevice("A new phone");
  const previous = account.password.login;
  const password = newPassword();
  ok(await account.as(account.device, "POST", "/v1/account/password", { proofs: { password: previous }, password, key_proof: account.keyProof }));
  account.password = password;
  return { account, previous, devices: { established: account.device, new: fresh, known, stranger: newDevice("A stranger") } };
}

async function attempt({ account, devices, previous }: Everything, { call, who, wrong, ...given }: Case): Promise<Answer> {
  const device = devices[who];
  const { purpose } = EXPECTED[call]!;
  const right: Record<Typed, string> = {
    password: account.password.login, recovery: account.recovery.login, previous,
    code: !given.code ? ""
      : purpose === "sign-in" ? (fails(await account.signIn(newDevice(), { password: account.password.login }), "code_needed"), await client.lastCode(account.email))
      : await client.code(account.email, purpose),
  };
  const proofs = Object.fromEntries((["password", "recovery", "previous", "code"] as const)
    .filter((proof) => given[proof]).map((proof) => [proof, proof !== wrong ? right[proof] : proof === "code" ? otherCode(right.code) : bytes(32)]));
  const { email, keyProof: key_proof } = account;
  const body = who === "stranger" ? { email, proofs } : { proofs };
  const by = who === "stranger" ? undefined : device;
  const newEmailAddress = newEmail();
  const newCode = call === "replace the address" ? await client.code(newEmailAddress, "new-address") : "";
  const before = await facts(account);
  let answer: Answer;
  switch (call) {
    case "sign in": answer = await account.signIn(device, proofs); break;
    case "set a password without the current one": answer = await client.post("/v1/recover", { email, proofs, device }); break;
    case "change the password": answer = await account.as(by, "POST", "/v1/account/password", { proofs, password: newPassword(), key_proof }); break;
    case "replace the recovery key": answer = await account.as(by, "POST", "/v1/account/recovery-key", { proofs, recovery: newRecovery(), key_proof }); break;
    case "replace the address": answer = await account.as(by, "POST", "/v1/account/email", { proofs, email: newEmailAddress, new_code: newCode }); break;
    case "sign out other devices": answer = await account.as(by, "POST", "/v1/devices/sign-out", { ...body, devices: "others" }); break;
    case "erase the account": answer = await account.as(by, "POST", "/v1/account/erase", body); break;
    default: {
      const made = await account.as(by, "POST", "/v1/stores", { key: 2 });
      if (made.status !== 200) return made;
      answer = await account.as(by, "POST", "/v1/stores/switch", {
        from: account.store, after: 0, to: made.body.store, last: 0, proofs, password: newPassword(), recovery: newRecovery(), key_proof: bytes(32),
        old_key_proof: key_proof, old_keys: [],
      });
    }
  }
  if (answer.status !== 200) {
    // A refused call changes nothing except counted attempts and codes.
    const withoutCounts = ({ codes: _, codesSent: __, wrong: ___, ...rest }: any) => rest;
    const counted = (all: any) => withoutCounts({ ...all, devices: all.devices.map(withoutCounts) });
    assert.deepEqual(counted(await facts(account)), counted(before));
  }
  return answer;
}

test("every call with every set of proofs is allowed or refused as the table says", async (t) => {
  const cases: Case[] = [];
  for (const [call, { who: kinds }] of Object.entries(EXPECTED))
    for (const who of kinds)
      for (let bits = 0; bits < 16; bits++) {
        const given = { password: !!(bits & 1), recovery: !!(bits & 2), previous: !!(bits & 4), code: !!(bits & 8) };
        cases.push({ call, who, ...given, wrong: null });
        for (const wrong of ["password", "recovery", "previous", "code"] as const) if (given[wrong]) cases.push({ call, who, ...given, wrong });
      }
  const accounts = await inParallel(cases, async () => {
    const account = await client.signUp();
    return { account, known: await account.addDevice("An old phone") };
  });
  await clock(8);
  const ready = await inParallel(accounts, ({ account, known }) => prepare(account, known));
  const seen: Record<string, number> = {};
  const failures: string[] = [];
  await inParallel(cases.map((each, index) => ({ each, everything: ready[index]! })), async ({ each, everything }) => {
    const { body } = await attempt(everything, each);
    const got = body.error ?? (body.until !== undefined && each.call !== "erase the account" ? "later" : "ok");
    // One wrong proof spoils the call, except that a device that has signed in before shows only the password to sign in.
    const ignored = each.call === "sign in" && each.who !== "stranger" && each.wrong !== "password";
    const loggedOut = each.who === "known" && EXPECTED[each.call]!.expect(each) === "signed_out";
    const expected = each.wrong && !ignored && !loggedOut ? "wrong_proof" : EXPECTED[each.call]!.expect(each);
    if (got !== expected) failures.push(`${JSON.stringify(each)}: ${got} instead of ${expected}`);
    seen[got] = (seen[got] ?? 0) + 1;
  });
  t.diagnostic(`${cases.length} cases: ${JSON.stringify(seen)}`);
  assert.deepEqual(failures, []);
  for (const outcome of ["ok", "later", "must_wait", "wrong_proof", "code_needed", "signed_out"]) assert.ok(seen[outcome]! > 0, outcome);
});

// Calls that the waiting periods are about

const changePassword = async (account: Account, device = account.device) => {
  const password = newPassword();
  ok(await account.as(device, "POST", "/v1/account/password", { proofs: { password: account.password.login }, password, key_proof: account.keyProof }));
  account.password = password;
};
const replaceRecoveryKey = async (account: Account, device: Device, proofs: object = {}) => {
  const recovery = newRecovery();
  const answer = await account.as(device, "POST", "/v1/account/recovery-key", {
    proofs: { password: account.password.login, ...proofs }, recovery, key_proof: account.keyProof,
  });
  return { answer, recovery };
};
const replaceEmail = async (account: Account, device: Device, proofs: object = {}) => {
  const email = newEmail();
  const new_code = await client.code(email, "new-address");
  return { answer: await account.as(device, "POST", "/v1/account/email", { proofs: { password: account.password.login, ...proofs }, email, new_code }), email };
};
const replaceMasterKey = async (account: Account, device: Device, proofs: object = {}, more: object = {}, key = 2) => {
  const { store: from, last: after } = ok(await account.download(0, { device }));
  const { store: to } = ok(await account.as(device, "POST", "/v1/stores", { key }));
  const changed = { password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), old_keys: [{ key: 1, sealed: bytes(60) }] };
  ok(await account.upload(0, [record()], { device, store: to, key }));
  const answer = await account.as(device, "POST", "/v1/stores/switch", {
    from, after, to, last: 1, proofs: { password: account.password.login, ...proofs }, old_key_proof: account.keyProof, ...changed, ...more,
  });
  return { answer, to, ...changed };
};
const recover = (account: Account, device: Device, proofs: object) => client.post("/v1/recover", { email: account.email, device, proofs });
const setPassword = async (account: Account, device: Device, proofs: object) => {
  const { ticket } = ok(await recover(account, device, proofs));
  const password = newPassword();
  ok(await client.post("/v1/recover/finish", { ticket, password, key_proof: account.keyProof }));
  return password;
};
const byRecoveryKey = (account: Account) => ({ recovery: account.recovery.login });
const subjects = async (email: string) => (await client.letters(email)).map(({ subject }) => subject);

describe("waiting periods", () => {
  test("codes and tickets last 10 minutes", async () => {
    const minutes = (count: number) => clock(count / 1440);
    for (const [wait, works] of [[9.9, true], [10.1, false]] as const) {
      await minutes(0);
      const account = await client.signUp();
      const email = newEmail();
      const code = await client.code(email, "sign-up");
      const recoverCode = await client.code(account.email, "recover");
      fails(await account.signIn(newDevice(), { password: account.password.login }), "code_needed");
      const signInCode = await client.lastCode(account.email);
      await minutes(wait);
      const check = (answer: Answer) => (works ? ok(answer) : fails(answer, "wrong_proof"));
      check(await client.post("/v1/accounts", {
        email, code, account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice(),
      }));
      check(await account.signIn(newDevice(), { password: account.password.login, code: signInCode }));
      check(await recover(account, account.device, { code: recoverCode }));
      const { ticket } = ok(await recover(account, account.device, byRecoveryKey(account)));
      await minutes(2 * wait);
      check(await client.post("/v1/recover/finish", { ticket, password: newPassword(), key_proof: account.keyProof }));
    }
  });

  test("a device is established after 7 days", async () => {
    const account = await client.signUp();
    const { established_at } = await account.overview();
    await clock(7 - 0.001);
    for (const { answer } of [
      await replaceRecoveryKey(account, account.device, byRecoveryKey(account)), await replaceEmail(account, account.device, byRecoveryKey(account)),
      await replaceMasterKey(account, account.device, byRecoveryKey(account)), await replaceRecoveryKey(account, account.device),
    ])
      assert.equal(fails(answer, "must_wait").until, established_at);
    await clock(7.001);
    ok((await replaceRecoveryKey(account, account.device, byRecoveryKey(account))).answer);
  });

  test("after a reset nobody can replace anything for 7 days, and undoing ends that", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    await clock(8);
    const mine = account.password;
    const theirs = await setPassword(account, phone, { recovery: account.recovery.login });
    account.password = theirs;
    for (const { answer } of [
      await replaceRecoveryKey(account, phone, byRecoveryKey(account)), await replaceEmail(account, phone, byRecoveryKey(account)),
      await replaceMasterKey(account, phone, byRecoveryKey(account)), await replaceRecoveryKey(account, phone),
    ])
      fails(answer, "must_wait");
    await clock(14.99);
    fails((await replaceRecoveryKey(account, phone, byRecoveryKey(account))).answer, "must_wait");

    account.password = await setPassword(account, account.device, { previous: mine.login, recovery: account.recovery.login });
    assert.equal((await account.overview()).reset_wait_until, null);
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    ok((await replaceRecoveryKey(account, account.device, byRecoveryKey(account))).answer);
    // It's used up.
    fails(await recover(account, account.device, { previous: theirs.login, recovery: account.recovery.login }), "wrong_proof");
    fails(await recover(account, account.device, { previous: mine.login, recovery: account.recovery.login }), "wrong_proof");
  });

  test("without undoing, the wait after a reset ends by itself", async () => {
    const account = await client.signUp();
    await clock(8);
    account.password = await setPassword(account, account.device, byRecoveryKey(account));
    await clock(15.001);
    ok((await replaceRecoveryKey(account, account.device, byRecoveryKey(account))).answer);
  });

  test("the previous password is the one before the first change, for 7 days", async () => {
    const account = await client.signUp();
    const first = account.password.login;
    await changePassword(account);
    const second = account.password.login;
    await clock(3);
    await changePassword(account);
    const previous = (login: string) => recover(account, account.device, { previous: login, recovery: account.recovery.login });
    fails(await previous(second), "wrong_proof");
    ok(await previous(first));
    await clock(6.99);
    ok(await previous(first));
    await clock(7.001);
    fails(await previous(first), "wrong_proof");
    const third = account.password.login;
    await changePassword(account);
    ok(await previous(third));
    // It isn't kept for longer than it can be used.
    await clock(14.1);
    await account.overview();
    assert.equal((await facts(account)).previous, null);
  });

  test("replacing the master key ends the previous password, forgets all other devices and cancels everything", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    const gone = await account.addDevice();
    await clock(8);
    ok(await account.as(gone, "POST", "/v1/devices/sign-out", { devices: [gone.id] }));
    const previous = account.password.login;
    await changePassword(account);
    const codes = [await client.code(account.email, "account"), await client.code(account.email, "account", account.headers())];
    ok((await replaceRecoveryKey(account, phone)).answer);
    ok(await account.as(phone, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
    ok(await account.upload(0, [record()]));

    const { answer, to, password, recovery, key_proof, old_keys } = await replaceMasterKey(account, account.device, byRecoveryKey(account));
    ok(answer);
    const overview = await account.overview();
    assert.deepEqual([overview.key, overview.request, overview.erase_at, overview.devices.length], [2, null, null, 1]);
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    fails(await account.signIn(phone, { password: account.password.login }), "wrong_proof");
    // Established devices that were signed out would need only the password. These are forgotten.
    for (const device of [phone, gone]) fails(await account.signIn(device, { password: password.login }), "code_needed");
    fails(await recover(account, phone, { recovery: recovery.login }), "wrong_proof");
    fails(await recover(account, account.device, { previous, recovery: recovery.login }), "wrong_proof");
    fails(await recover(account, account.device, { recovery: account.recovery.login }), "wrong_proof");
    for (const code of codes) fails(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { code } }), "wrong_proof");
    assert.deepEqual({ ...ok(await account.signIn(phone, { password: password.login, recovery: recovery.login })), now: 0 }, {
      account: account.id, key: 2, lock: password.lock, old_keys, store: to, now: 0,
    });
    // From now on the new proof counts.
    const change = (proof: string) => account.as(account.device, "POST", "/v1/account/password", {
      proofs: { password: password.login }, password: newPassword(), key_proof: proof,
    });
    fails(await change(account.keyProof), "wrong_proof");
    ok(await change(key_proof));
  });

  test("replacing the master key needs the proof of the current one", async () => {
    const account = await client.signUp();
    await clock(8);
    const replace = async (more: object, key = 2) => (await replaceMasterKey(account, account.device, byRecoveryKey(account), more, key)).answer;
    const next = bytes(32);
    const before = await facts(account);
    for (const old_key_proof of [undefined, null, bytes(32), next]) fails(await replace({ key_proof: next, old_key_proof }), "wrong_proof");
    const { wrong } = (await facts(account)).devices[0];
    assert.equal(wrong.n, 4);
    assert.deepEqual({ ...(await facts(account)), devices: [] }, { ...before, devices: [] });
    const [password, recovery] = [newPassword(), newRecovery()];
    ok(await replace({ key_proof: next, password, recovery }));
    Object.assign(account, { password, recovery });
    // The current one is another one now.
    const old_keys = [{ key: 1, sealed: bytes(60) }, { key: 2, sealed: bytes(60) }];
    fails(await replace({ old_keys }, 3), "wrong_proof");
    ok(await replace({ old_keys, old_key_proof: next }, 3));
    assert.equal((await account.overview()).key, 3);
  });

  test("a stranger can't use up the tries of a code, and a device that's signed out still gets its own", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    await clock(8);
    const byEmail = (code: string) => recover(account, newDevice(), { recovery: account.recovery.login, code });
    const byDevice = (code: string) => recover(account, account.device, { code });
    for (const headers of [account.headers(), undefined]) {
      const code = await client.code(account.email, "recover", headers);
      for (let tries = 0; tries < 5; tries++) fails(await byEmail(otherCode(code)), "wrong_proof");
      fails(await byEmail(code), "wrong_proof");
      ok(await byDevice(code));
      fails(await byDevice(code), "wrong_proof");
    }
    // The device has five tries too.
    const code = await client.code(account.email, "recover", account.headers());
    for (let tries = 0; tries < 5; tries++) fails(await byDevice(otherCode(code)), "wrong_proof");
    fails(await byDevice(code), "wrong_proof");

    ok(await account.as(phone, "POST", "/v1/devices/sign-out", { devices: [phone.id] }));
    fails(await account.as(phone, "GET", "/v1/account"), "signed_out");
    for (let sent = 1; sent < 5; sent++) ok(await client.post("/v1/codes", { email: account.email, for: "recover" }));
    fails(await client.post("/v1/codes", { email: account.email, for: "recover" }), "slow_down");
    const last = await client.code(account.email, "recover", account.headers(phone));
    ok(await recover(account, phone, { recovery: account.recovery.login, code: last }));
  });

  test("codes that went to the old address are worth nothing once it's replaced", async () => {
    const account = await client.signUp();
    await clock(8);
    const codes = [await client.code(account.email, "recover"), await client.code(account.email, "recover", account.headers())];
    const email = newEmail();
    ok(await account.as(account.device, "POST", "/v1/account/email", {
      email, new_code: await client.code(email, "new-address"), proofs: { password: account.password.login, recovery: account.recovery.login },
    }));
    account.email = email;
    for (const code of codes) fails(await recover(account, account.device, { code }), "wrong_proof");
    ok(await recover(account, account.device, { code: await client.code(email, "recover", account.headers()) }));
  });

  test("a request is carried out after 7 days", async () => {
    for (const withAlarm of [false, true]) {
      await clock(0);
      const account = await client.signUp();
      const old = { recovery: account.recovery.login, email: account.email };
      const recovery = await (async () => {
        await clock(8);
        const { answer, recovery } = await replaceRecoveryKey(account, account.device);
        const { until, now } = ok(answer);
        assert.equal(until, now + 7 * DAY);
        assert.deepEqual((await account.overview()).request, { what: "recovery-key", device: account.device.id, until });
        return recovery;
      })();
      await clock(14.99);
      ok(await recover(account, account.device, { recovery: old.recovery }));
      await clock(15.001);
      if (withAlarm) await server.hook("alarm", { account: account.id });
      ok(await recover(account, account.device, { recovery: recovery.login }));
      fails(await recover(account, account.device, { recovery: old.recovery }), "wrong_proof");
      assert.equal((await account.overview()).request, null);

      const { answer, email } = await replaceEmail(account, account.device);
      const { until } = ok(answer);
      assert.deepEqual((await account.overview()).request, { what: "email", device: account.device.id, until, email });
      // Nobody else can have the address in the meantime.
      const other = { account: bytes(16), password: newPassword(), recovery: newRecovery(), key_proof: bytes(32), device: newDevice() };
      fails(await client.post("/v1/accounts", { ...other, email, code: await client.code(email, "sign-up") }), "taken");
      await clock(22.01);
      if (withAlarm) await server.hook("alarm", { account: account.id });
      assert.equal((await account.overview()).email, email);
      ok(await client.post("/v1/sign-in", { email, device: account.device, proofs: { password: account.password.login } }));
      fails(await client.post("/v1/sign-in", { email: old.email, device: account.device, proofs: { password: account.password.login } }), "wrong_proof");
    }
  });

  test("any signed-in device cancels a request, and so does signing out the device that asked", async () => {
    const account = await client.signUp();
    const phone = await account.addDevice();
    await clock(8);
    const fresh = await account.addDevice();
    const request = async () => {
      ok((await replaceRecoveryKey(account, phone)).answer);
      assert.ok((await account.overview()).request);
    };
    await request();
    ok(await account.as(fresh, "POST", "/v1/account/keep"));
    assert.equal((await account.overview()).request, null);
    await request();
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [fresh.id], proofs: { password: account.password.login } }));
    assert.ok((await account.overview()).request);
    ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
    assert.equal((await account.overview()).request, null);
    await clock(16);
    ok(await recover(account, account.device, { recovery: account.recovery.login }));
  });

  test("a request waits for the end of a reset, and a replacement at once makes it out of date", async () => {
    const account = await client.signUp();
    await clock(8);
    const asked = (await replaceRecoveryKey(account, account.device)).recovery;
    await clock(12);
    account.password = await setPassword(account, account.device, byRecoveryKey(account));
    const { request, reset_wait_until } = await account.overview();
    assert.equal(request.until, reset_wait_until);
    await clock(15.1);
    ok(await recover(account, account.device, { recovery: account.recovery.login }));
    await clock(19.01);
    ok(await recover(account, account.device, { recovery: asked.login }));

    account.recovery = asked;
    ok((await replaceRecoveryKey(account, account.device)).answer);
    const atOnce = await replaceRecoveryKey(account, account.device, byRecoveryKey(account));
    ok(atOnce.answer);
    await clock(30);
    ok(await recover(account, account.device, { recovery: atOnce.recovery.login }));
  });

  test("a device that isn't established is forgotten when it's signed out", async () => {
    const account = await client.signUp();
    const old = await account.addDevice("Old");
    await clock(7.001);
    const fresh = await account.addDevice("Fresh");
    for (const device of [old, fresh]) ok(await account.as(device, "POST", "/v1/devices/sign-out", { devices: [device.id] }));
    fails(await account.signIn(fresh, { password: account.password.login }), "code_needed");
    fails(await recover(account, fresh, { recovery: account.recovery.login }), "wrong_proof");
    ok(await recover(account, old, { recovery: account.recovery.login }));
    ok(await account.signIn(old, { password: account.password.login }));
    // It's established as before, and can replace the recovery key at once.
    ok((await replaceRecoveryKey(account, old, byRecoveryKey(account))).answer);
  });
});

describe("erasing", () => {
  const erase = (account: Account) => account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } });

  test("takes 7 days, and then everything is gone and the address is free", async () => {
    const account = await client.signUp();
    ok(await account.upload(0, [record()]));
    const { until, now } = ok(await erase(account));
    assert.equal(until, now + 7 * DAY);
    await clock(3);
    assert.equal(ok(await erase(account)).until, until);
    await clock(6.99);
    assert.equal((await account.overview()).erase_at, until);
    await clock(7.001);
    // Even if the alarm is late.
    fails(await account.as(account.device, "GET", "/v1/account"), "signed_out");
    fails(await account.upload(1, [record()]), "signed_out");
    fails(await account.signIn(account.device, { password: account.password.login }), "wrong_proof");
    await server.hook("alarm", { account: account.id });
    const { tables, alarm } = await server.hook("inspect", { account: account.id });
    assert.deepEqual([tables, alarm], [[], null]);
    assert.equal((await server.hook("inspect-address", { email: account.email })).facts.account, null);
    fails(await account.as(account.device, "GET", "/v1/account"), "signed_out");
    const again = await client.signUp(account.email);
    assert.notEqual(again.store, account.store);
  });

  test("the address is free again even before the alarm ran", async () => {
    const account = await client.signUp();
    ok(await erase(account));
    await clock(7.001);
    const again = await client.signUp(account.email);
    await server.hook("alarm", { account: account.id });
    assert.equal((await again.overview()).email, account.email);
    ok(await again.signIn(again.device, { password: again.password.login }));
  });

  test("is cancelled by signing in, setting a new password, or keeping the account", async () => {
    const ways: ((account: Account, phone: Device) => Promise<unknown>)[] = [
      async (account, phone) => ok(await account.signIn(phone, { password: account.password.login })),
      async (account) => ok(await account.signIn(newDevice(), { password: account.password.login, recovery: account.recovery.login })),
      (account) => setPassword(account, account.device, byRecoveryKey(account)),
      async (account) => ok(await account.as(account.device, "POST", "/v1/account/keep")),
    ];
    for (const cancel of ways) {
      await clock(0);
      const account = await client.signUp();
      ok(await erase(account));
      await clock(6);
      await cancel(account, account.device);
      assert.equal((await account.overview()).erase_at, null);
      await clock(8);
      await server.hook("alarm", { account: account.id });
      await account.overview();
    }
  });

  test("by email signs out every device", async () => {
    const account = await client.signUp();
    await account.addDevice();
    const { until } = ok(await client.post("/v1/account/erase", { email: account.email, proofs: { code: await client.code(account.email, "account") } }));
    fails(await account.as(account.device, "GET", "/v1/account"), "signed_out");
    const { eraseAt, devices } = await facts(account);
    assert.deepEqual([eraseAt, devices], [until, []]);
    ok(await account.signIn(account.device, { password: account.password.login, recovery: account.recovery.login }));
    assert.equal((await account.overview()).erase_at, null);
  });
});

test("people get an email about everything that matters", async () => {
  const account = await client.signUp();
  const phone = await account.addDevice("Ada's phone");
  const tell = async (...expected: string[]) => {
    const letters = await subjects(account.email);
    assert.deepEqual(letters.slice(seen), expected);
    seen = letters.length;
  };
  let seen = 1; // the code for signing up
  await tell("A new device is signed in");
  await clock(8);
  await changePassword(account);
  await tell("Your password was changed");
  ok(await account.as(account.device, "POST", "/v1/devices/sign-out", { devices: [phone.id], proofs: { password: account.password.login } }));
  await tell("Devices were signed out");
  ok(await account.signIn(phone, { password: account.password.login }));
  ok((await replaceRecoveryKey(account, account.device)).answer);
  await tell("Your recovery key will be replaced");
  await clock(16);
  await server.hook("alarm", { account: account.id });
  await tell("You have a new recovery key");
  const asked = await replaceEmail(account, account.device);
  ok(asked.answer);
  await tell("Your email address will change");
  ok(await account.as(account.device, "POST", "/v1/account/erase", { proofs: { password: account.password.login } }));
  await tell("Your account will be erased");
  ok(await account.as(account.device, "POST", "/v1/account/keep"));
  ok((await replaceRecoveryKey(account, account.device, { code: await client.code(account.email, "account") })).answer);
  await tell("Your Tangent Sync code", "You have a new recovery key");
  const previous = account.password.login;
  await setPassword(account, account.device, { code: await client.code(account.email, "recover") });
  await tell("Your Tangent Sync code", "A new password was set");
  account.password = await setPassword(account, account.device, { previous, code: await client.code(account.email, "recover") });
  await tell("Your Tangent Sync code", "A password change was undone");
  ok((await replaceMasterKey(account, account.device, { code: await client.code(account.email, "account") })).answer);
  await tell("Your Tangent Sync code", "Your account was secured again");
});
