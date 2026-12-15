// Compares the account rules with docs/sync-protocol/account_rules.py: every state an owner (o) and an attacker (x) can reach, and everything
// each of them can do there with any set of proofs they have. Needs python3.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { test } from "node:test";
import { AccountRules } from "../src/account.ts";
import { DAY, MINUTE } from "../src/db.ts";
import type { Letter } from "../src/mail.ts";
import { Secrets } from "../src/secrets.ts";
import { Refusal, type Proofs } from "../src/wire.ts";
import { bytes, newDevice, newEmail, newPassword, newRecovery, type Device } from "./client.ts";
import { openDb } from "./sqlite.ts";

type Person = "o" | "x";
/** As in the model. Sets of people are sorted text: "", "o", "x" or "ox". */
interface State {
  p: string; q: string | null; r: string; e: string; d: string; n: string; k: string; hold: boolean; key: number; erase: boolean; pend: string | null;
}
const FIELDS = ["p", "q", "r", "e", "d", "n", "k", "hold", "key", "erase", "pend"] as const;
const name = (state: State) => JSON.stringify(FIELDS.map((field) => state[field]));

const ORACLE = `
import json, sys
import account_rules as a
def text(v): return ''.join(sorted(v)) if isinstance(v, frozenset) else v
def state(s): return dict(zip(a.S._fields, map(text, s)))
starts = {a.begin(o, x) for o in a.SETS for x in a.SETS}
found, todo = set(starts), list(starts)
for s in todo:
    for w in 'ox':
        for _, t in a.moves(s, w):
            if t not in found: found.add(t); todo.append(t)
print(json.dumps({'starts': [state(s) for s in starts], 'moves': [[state(s), {w: [[n, state(t)] for n, t in a.moves(s, w)] for w in 'ox'}] for s in todo]}))
`;

function readModel() {
  const { stdout, stderr, status } = spawnSync("python3", ["-c", ORACLE], {
    env: { ...process.env, PYTHONPATH: resolve(import.meta.dirname, "../../../docs/sync-protocol"), PYTHONDONTWRITEBYTECODE: "1" },
    maxBuffer: 2 ** 28, encoding: "utf8",
  });
  assert.equal(status, 0, `python3 is needed for this test. ${stderr}`);
  const { starts, moves } = JSON.parse(stdout) as { starts: State[]; moves: [State, Record<Person, [string, State][]>][] };
  return { starts, moves: new Map(moves.map(([state, each]) => [name(state), each])) };
}

const SECRETS = new Secrets("a secret that is only used by this test");
const START = 1_765_843_200_000;
const PEOPLE = ["o", "x"] as const;
const OTHER = { o: "x", x: "o" } as const;
const account = bytes(16);
const keyProof = bytes(32);
const devices: Record<Person, Device> = { o: newDevice("Owner"), x: newDevice("Attacker") };

/** A state of the real account, and which people know or own what's in it. */
interface World { facts: string; store: string; key: number; now: number; knows: Record<string, string> }

const db = openDb();
const rules = new AccountRules(db, SECRETS, 1e9);

/** Makes an account in one of the states the model starts from. */
function begin(state: State): World {
  const [password, recovery, email] = [newPassword(), newRecovery(), newEmail()];
  const starter = newDevice();
  for (const table of ["account", "mail", "store", "upload"]) if (db.has(table)) db.run(`DROP TABLE ${table}`);
  rules.create({ account, email, password, recovery, keyProof, device: starter }, START - 30 * DAY);
  for (const who of state.k)
    rules.signIn({ email, device: devices[who as Person], proofs: { password: password.login, recovery: recovery.login }, wait: 0 }, START - 20 * DAY);
  const gone = [starter, ...[...state.k].filter((who) => !state.d.includes(who)).map((who) => devices[who as Person])];
  rules.signOut({ caller: { who: devices[state.k[0] as Person] ?? starter }, proofs: { password: password.login }, devices: gone.map(({ id }) => id) }, START - 2 * DAY);
  const facts = JSON.parse(db.all<{ facts: string }>("SELECT facts FROM account")[0]!.facts);
  facts.devices = facts.devices.filter(({ id }: Device) => id !== starter.id);
  return {
    facts: JSON.stringify(facts), store: rules.stores.current().id, key: 1, now: START,
    knows: { [password.login]: state.p, [recovery.login]: state.r, [email]: state.e },
  };
}

function load({ facts, store, key }: World): void {
  db.run("UPDATE account SET facts = ?", facts);
  db.run("DELETE FROM mail");
  db.run("DELETE FROM store WHERE slot > 0");
  db.run("UPDATE store SET id = ?, key = ?, state = 'current' WHERE slot = 0", store, key);
}

function look(now: number, knows: Record<string, string>): World {
  const { id: store, key } = rules.stores.current();
  return { facts: db.all<{ facts: string }>("SELECT facts FROM account")[0]!.facts, store, key, now, knows };
}

/** What a person knows is found by its stored form. */
function describe({ facts, now, knows }: World): State {
  const a = JSON.parse(facts);
  const stored = (kind: string, value: string) => SECRETS.mac("logins", account, kind, value);
  const knowing = (kind: string, login: string) => Object.entries(knows).find(([value]) => stored(kind, value) === login)?.[1] ?? "";
  const people = (test: (device: { out: number | null; first: number }) => boolean) =>
    PEOPLE.filter((who) => a.devices.some((device: any) => device.id === devices[who].id && test(device))).join("");
  return {
    p: knowing("password", a.password.login), q: a.previous && knowing("password", a.previous.login), r: knowing("recovery", a.recovery.login),
    e: knows[a.email]!, d: people(({ out }) => out === null), n: people(({ out, first }) => out === null && first + 7 * DAY > now),
    k: people(({ first }) => first + 7 * DAY <= now), hold: a.resetWait > now, key: Math.min(a.key - 1, 1), erase: a.eraseAt !== null,
    pend: PEOPLE.find((who) => a.request?.device === devices[who].id) ?? null,
  };
}

type Kind = "password" | "recovery" | "previous" | "code";
interface Move { name: string; call: (proofs: Proofs, now: number, learn: (value: string) => void) => void; purpose?: "recover" | "account" | "sign-in" }

/** Everything that a person could try, with the names that the model has for it. */
function movesOf(me: Person, world: World): Move[] {
  const device = devices[me];
  const who = { id: device.id, token: device.token };
  const { email, devices: list, eraseAt, request } = JSON.parse(world.facts);
  const signedIn = list.some(({ id, out }: any) => id === device.id && out === null);
  const other = devices[OTHER[me]];
  const caller = signedIn ? { who } : { email, wait: 0 };
  const password = (learn: (value: string) => void) => {
    const made = newPassword();
    learn(made.login);
    return made;
  };
  const recovery = (learn: (value: string) => void) => {
    const made = newRecovery();
    learn(made.login);
    return made;
  };
  const reset: Move["call"] = (proofs, now, learn) => {
    const { ticket } = rules.recover({ email, proofs, device, wait: 0 }, now) as { ticket: string };
    rules.finishRecovery({ secret: ticket.split(".")[1]!, password: password(learn), keyProof }, now);
  };
  const change = (signOutOthers: boolean): Move["call"] => (proofs, now, learn) =>
    void rules.changePassword({ who, proofs, password: password(learn), keyProof, signOutOthers }, now);
  return [
    ...(signedIn ? [] : [{ name: "sign in", purpose: "sign-in", call: (proofs, now) => void rules.signIn({ email, proofs, device, wait: 0 }, now) } as Move]),
    { name: "change password", call: change(false) },
    { name: "change password and sign out the rest", call: change(true) },
    { name: "reset password", purpose: "recover", call: (proofs, now, learn) => { if (proofs.previous === undefined) reset(proofs, now, learn); else throw new Refusal(403, "not this move", ""); } },
    { name: "undo", purpose: "recover", call: (proofs, now, learn) => { if (proofs.previous !== undefined) reset(proofs, now, learn); else throw new Refusal(403, "not this move", ""); } },
    { name: "new recovery key", call: (proofs, now, learn) => void rules.replaceRecoveryKey({ who, proofs, recovery: recovery(learn), keyProof }, now) },
    {
      name: "change email",
      call: (proofs, now, learn) => {
        const email = newEmail();
        learn(email);
        rules.changeEmail({ who, proofs, email }, now);
      },
    },
    {
      name: "new master key",
      call: (proofs, now, learn) => {
        const { id: from, key } = rules.stores.current();
        const { store: to } = rules.makeStore({ who, key: key + 1 }, now) as { store: string };
        const newKey = { proofs, password: password(learn), recovery: recovery(learn), keyProof, oldKeyProof: keyProof, oldKeys: [] };
        rules.switchStore({ who, from, after: 0, to, last: 0, newKey }, now);
      },
    },
    { name: signedIn ? "ask to erase" : "ask to erase by email", call: (proofs, now) => void rules.erase({ caller, proofs }, now) },
    ...(eraseAt !== null || request ? [{ name: "keep", call: (_: Proofs, now: number) => void rules.keep({ who }, now) }] : []),
    ...(list.some(({ id, out }: any) => id === other.id && out === null)
      ? [{ name: `sign out ${OTHER[me]}`, call: (proofs: Proofs, now: number) => void rules.signOut({ caller, proofs, devices: [other.id] }, now) }] : []),
  ];
}

const ROLL_BACK = new Error("roll back");

/** Tries a move with every set of proofs that the person has, and returns the different states this leads to. */
function tryMove(me: Person, world: World, move: Move, state: State): Map<string, { state: State; world: World; by: string }> {
  const results = new Map<string, { state: State; world: World; by: string }>();
  const { email } = JSON.parse(world.facts);
  const known = (people: string | null, kind: string) =>
    people?.includes(me)
      ? Object.keys(world.knows).find((value) => {
          const a = JSON.parse(world.facts);
          return SECRETS.mac("logins", account, kind === "recovery" ? "recovery" : "password", value) === a[kind].login;
        })
      : undefined;
  const has = { password: known(state.p, "password"), previous: known(state.q, "previous"), recovery: known(state.r, "recovery"), code: state.e.includes(me) };
  const kinds = (["password", "recovery", "previous", "code"] as Kind[]).filter((kind) => has[kind]);
  for (let bits = 0; bits < 2 ** kinds.length; bits++) {
    const chosen = kinds.filter((_, index) => bits & (1 << index));
    const knows = { ...world.knows };
    try {
      db.transaction(() => {
        const proofs: Proofs = {};
        for (const kind of chosen) if (kind !== "code") proofs[kind] = has[kind];
        if (chosen.includes("code")) {
          const letter = move.purpose === "sign-in" ? signInLetter(email, devices[me], has.password, world.now)
            : rules.code({ email, purpose: move.purpose ?? "account" }, world.now);
          // Someone without the password can't even have a code sent for signing in.
          proofs.code = /^\d{6}$/m.exec(letter?.text ?? "")?.[0] ?? "000000";
        }
        move.call(proofs, world.now, (value) => void (knows[value] = me));
        const next = look(world.now + 10 * MINUTE, knows);
        const after = describe(next);
        results.set(name(after) + (after.pend !== state.pend), { state: after, world: next, by: chosen.join("+") });
        throw ROLL_BACK;
      });
    } catch (error) {
      if (error !== ROLL_BACK && !(error instanceof Refusal)) throw error;
    }
  }
  return results;
}

function signInLetter(email: string, device: Device, password: string | undefined, now: number): Letter | undefined {
  try {
    rules.signIn({ email, device, proofs: { password }, wait: 0 }, now);
  } catch (error) {
    if (error instanceof Refusal) return error.reply.letter;
    throw error;
  }
  return undefined; // a known device is simply signed in
}

/** What the model says a move leads to. Null if it isn't possible. */
function expected(me: Person, move: Move, state: State, world: World, model: Map<string, State>): State[] {
  const { request } = JSON.parse(world.facts);
  const asked = { ...state, pend: me };
  const mayAsk = model.has("new recovery key") || model.has("ask to replace recovery key or email");
  // A replacement at once makes a request for the same thing out of date. The model keeps that request.
  const dropping = (what: string, after: State) => (request?.what === what ? { ...after, pend: null } : after);
  switch (move.name) {
    case "new recovery key": case "change email": {
      const after = model.get(move.name);
      const what = move.name === "change email" ? "email" : "recovery-key";
      // With only the password it's a request, and the model mentions that only for someone who can't do better.
      return [...(after ? [dropping(what, after)] : []), ...(mayAsk ? [asked] : [])];
    }
    case "keep":
      // One call for both. The model also lets someone with only the inbox cancel a request. That is done by signing out the device that asked.
      return state.d.includes(me) ? [{ ...state, erase: false, pend: null }] : [];
    case "ask to erase": {
      // A signed-in device with the password, or a code, which counts as asking by email
      const [byDevice, byEmail] = [model.get("ask to erase"), model.get("ask to erase by email")];
      return [...(byDevice ? [byDevice] : []), ...(byEmail ? [byEmail] : [])];
    }
    default: return model.has(move.name) ? [model.get(move.name)!] : [];
  }
}

test("people can do exactly what the model says, in every state they can reach", (t) => {
  const { starts, moves } = readModel();
  const seen = new Set<string>();
  const todo: World[] = [];
  const visit = (world: World, state: State) => {
    // The kind of request makes a difference here, and isn't in the model.
    const key = name(state) + (JSON.parse(world.facts).request?.what ?? "");
    if (!seen.has(key)) todo.push(world);
    seen.add(key);
  };
  for (const start of starts) {
    const world = begin(start);
    assert.deepEqual(describe(world), start);
    visit(world, start);
  }
  const reached = new Set<string>();
  let compared = 0;
  let allowed = 0;
  for (const world of todo) {
    const state = describe(world);
    reached.add(name(state));
    const model: Record<Person, [string, State][]> | undefined = moves.get(name(state));
    assert.ok(model, `the model never gets to ${name(state)}`);
    load(world);
    for (const me of PEOPLE) {
      const possible = new Map<string, State>(model[me]);
      const tried = movesOf(me, world);
      for (const move of tried) {
        const results = [...tryMove(me, world, move, state).values()];
        const should: Set<string> = new Set(expected(me, move, state, world, possible).map(name));
        assert.deepEqual(new Set(results.map(({ state }) => name(state))), should, `${me}: ${move.name} in ${name(state)} with ${results.map(({ by }) => by).join(", ")}`);
        compared += 1;
        allowed += results.length;
        // Asking and waiting although one could do it at once is allowed, but the model doesn't follow it.
        for (const { state: after, world: next } of results) if (after.pend !== me || moves.has(name(after))) visit(next, after);
      }
      // And nothing in the model was left out.
      const names = new Set(tried.map(({ name }) => name));
      for (const each of possible.keys())
        assert.ok(names.has(each) || ["ask to replace recovery key or email", "keep the account", "cancel the request", "ask to erase by email"].includes(each), each);
    }
  }
  t.diagnostic(`${reached.size} of the model's ${moves.size} states, ${compared} comparisons, ${allowed} of them allowed`);
  const missing = [...moves.keys()].filter((each) => !reached.has(each));
  assert.deepEqual(missing, []);
});
