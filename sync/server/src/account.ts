// One account: section 6, and the calls of section 7. Every public method is one call and must run in one transaction.
// All checks come before the first change, so a refused call stores nothing but its counted attempt.
import { DAY, MINUTE, WEEK, type Db } from "./db.ts";
import { NONE, countOne, newCode, useCode, waitFor, type Codes, type Count, type Purpose } from "./codes.ts";
import * as mail from "./mail.ts";
import { randomToken, same, sha256, type Secrets } from "./secrets.ts";
import { Stores, TABLES, type Upload } from "./store.ts";
import type { Stats, Summary } from "./summary.ts";
import {
  badRequest, codeNeeded, full, mustWait, signedOut, slowDown, storeChanged, wrongProof,
  type Credential, type NewDevice, type NewPassword, type NewRecovery, type OldKey, type Proofs, type SyncRecord,
} from "./wire.ts";

const MAX_DEVICES = 50;
const WRONG_PER_HOUR = 10;
const CODES_PER_HOUR = 5;
const TICKET_LASTS = 10 * MINUTE;
/** How long to keep trying to send an announcement, and how often. */
const LETTER_LASTS = DAY;
const LETTER_RETRY = 5 * MINUTE;

type Proof = "password" | "recovery" | "previous" | "code" | "device" | "known";

/** The table in section 6.2: any of these sets of proofs is enough. Whether a device is established is checked as a waiting period. */
const NEEDS = {
  signIn: [["password", "recovery"], ["password", "code"]],
  signInKnown: [["password"]],
  changePassword: [["password", "device"]],
  reset: [["recovery", "device"], ["recovery", "code"], ["device", "code"], ["recovery", "known"]],
  undo: [["previous", "recovery"], ["previous", "code", "device"], ["previous", "code", "known"]],
  replace: [["password", "device", "recovery"], ["password", "device", "code"]],
  replaceOrAsk: [["password", "device"]],
  signOutOthers: [["password", "device"], ["code"]],
  erase: [["password", "device"], ["code"]],
} satisfies Record<string, Proof[][]>;

/** `login` is kept as an HMAC and `lock` encrypted, both with the server's secret. */
interface Password extends NewPassword {}
interface Recovery extends NewRecovery {}

interface Device {
  id: string;
  /** SHA-256 of its token. */
  token: string;
  name: string;
  /** When it first signed in. */
  first: number;
  /** When it was signed out, which makes it a known device. */
  out: number | null;
  wrong: Count;
  /** Codes that this device asked for, and how many. A stranger who asks for codes gets others and has another count. */
  codes: Codes;
  codesSent: Count;
}

type Request = { until: number; device: string } & ({ what: "recovery-key"; recovery: Recovery } | { what: "email"; email: string });

interface Facts {
  id: string;
  /** When it was made. The first accounts didn't note that. */
  created?: number;
  email: string;
  /** The number of the master key. */
  key: number;
  keyProof: string;
  password: Password;
  previous: (Password & { until: number }) | null;
  recovery: Recovery;
  oldKeys: OldKey[];
  devices: Device[];
  /** Until then nobody can replace the recovery key, the address or the master key. */
  resetWait: number;
  request: Request | null;
  eraseAt: number | null;
  codes: Codes;
  codesSent: Count;
  ticket: { hash: string; undo: boolean; device: NewDevice; until: number } | null;
}

/** What a backup keeps of an account. Devices aren't in it: after everything was lost they're all signed out, and none is known (section 9.3). */
type Kept = Omit<Facts, keyof typeof NOBODY>;
const NOBODY = { devices: [], request: null, codes: {}, codesSent: NONE, ticket: null } satisfies Partial<Facts>;

/** Who makes a call: a signed-in device, or someone who names an address. `wait` is how long strangers have to wait for this address. */
type Caller = { who: Credential } | { email: string; wait: number };

const established = (device: Device) => device.first + WEEK;
/** A device that signs in for the first time. `token` is already hashed. */
const firstSeen = ({ id, token, name }: NewDevice, now: number): Device =>
  ({ id, token, name, first: now, out: null, wrong: NONE, codes: {}, codesSent: NONE });
const sameAddress = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

export class AccountRules {
  stores: Stores;
  #db: Db;
  #secrets: Secrets;

  constructor(db: Db, secrets: Secrets, storeLimit: number) {
    this.#db = db;
    this.#secrets = secrets;
    this.stores = new Stores(db, storeLimit);
  }

  // 7.1 Before signing in

  /** The answer if this account exists already, because the device repeats a call whose answer was lost. */
  created({ email, password, device }: { email: string; password: NewPassword; device: NewDevice }, now: number): object {
    const a = this.#load(now);
    if (!a || !sameAddress(a.email, email) || !this.#right(a, "password", password.login) || !this.#find(a, device))
      throw badRequest("This account ID is already used.");
    return { store: this.stores.current().id, now };
  }

  /** Only after the address was claimed for this account. */
  create(
    input: { account: string; email: string; password: NewPassword; recovery: NewRecovery; keyProof: string; device: NewDevice },
    now: number,
  ): object {
    const { account: id, device } = input;
    this.#make({
      ...NOBODY, id, created: now, email: input.email, key: 1, keyProof: this.#hash(id, "key", input.keyProof),
      password: this.#sealed(id, "password", input.password), previous: null,
      recovery: this.#sealed(id, "recovery", input.recovery), oldKeys: [],
      devices: [firstSeen({ ...device, token: sha256(device.token) }, now)], resetWait: 0, eraseAt: null,
    }, now);
    return { store: this.stores.current().id, now };
  }

  #make(a: Facts, now: number): void {
    for (const table of TABLES) this.#db.run(table);
    this.#db.run("CREATE TABLE account (one INTEGER PRIMARY KEY, facts TEXT NOT NULL)");
    this.#db.run("CREATE TABLE mail (id INTEGER PRIMARY KEY, until INTEGER NOT NULL, letter TEXT NOT NULL)");
    this.#save(a);
    this.stores.create(a.key, now);
  }

  /** The letter for `POST /v1/codes`. There is always one, so that asking takes the same time with and without an account. */
  code({ email, purpose }: { email: string; purpose: "recover" | "account" }, now: number): mail.Letter {
    const a = this.#load(now);
    return a && sameAddress(a.email, email) ? this.#newCode(a, a.codes, purpose, now) : mail.noAccount(email);
  }

  /** The same for a device that the account knows. Null if it doesn't, and then the call goes on as if nobody had said so. */
  codeForDevice({ who, email, purpose }: { who: Credential; email: string; purpose: "recover" | "account" }, now: number): mail.Letter | null {
    const a = this.#load(now);
    const device = a && sameAddress(a.email, email) ? this.#find(a, who) : undefined;
    return a && device ? this.#countedCode(a, device, purpose, now) : null;
  }

  salts({ email }: { email: string }, now: number): object {
    const a = this.#load(now);
    const own = a && sameAddress(a.email, email) ? a : null;
    const salt = (password: Password | null | undefined, which: "current" | "previous") => {
      const { salt, memory, passes, lanes } = password ?? this.#secrets.madeUpSalt(email, which);
      return { salt, memory, passes, lanes };
    };
    return { current: salt(own?.password, "current"), previous: salt(own?.previous, "previous"), now };
  }

  signIn({ email, proofs, device, wait }: { email: string; proofs: Proofs; device: NewDevice; wait: number }, now: number): object {
    const { a, device: known } = this.#identify({ email, wait }, now, device);
    if (known) {
      this.#prove(a, known, { password: proofs.password }, NEEDS.signInKnown, "sign-in", now);
    } else if (proofs.code === undefined && proofs.recovery === undefined) {
      this.#prove(a, known, proofs, NEEDS.signInKnown, "sign-in", now);
      throw codeNeeded(this.#countedCode(a, a, "sign-in", now));
    } else {
      this.#prove(a, known, proofs, NEEDS.signIn, "sign-in", now);
    }
    this.#enter(a, { ...device, token: sha256(device.token) }, now);
    if (!known) this.#post(mail.newDevice(a.email, device.name), now);
    a.eraseAt = null;
    this.#save(a);
    return this.#welcome(a, now);
  }

  recover({ email, proofs, device, wait }: { email: string; proofs: Proofs; device: NewDevice; wait: number }, now: number): object {
    const { a, device: known } = this.#identify({ email, wait }, now, device);
    const undo = proofs.previous !== undefined;
    this.#prove(a, known, proofs, undo ? NEEDS.undo : NEEDS.reset, "recover", now);
    const lock =
      proofs.recovery !== undefined ? this.#open(a, "recovery", a.recovery.lock)
      : undo ? this.#open(a, "password", a.previous!.lock)
      : null;
    const secret = randomToken();
    a.ticket = { hash: sha256(secret), undo, device: { ...device, token: sha256(device.token) }, until: now + TICKET_LASTS };
    this.#save(a);
    return { ticket: `${a.id}.${secret}`, account: a.id, key: a.key, lock, now };
  }

  finishRecovery({ secret, password, keyProof }: { secret: string; password: NewPassword; keyProof: string }, now: number): object {
    const a = this.#load(now);
    const ticket = a?.ticket;
    if (!a || !ticket || ticket.until <= now || !same(ticket.hash, sha256(secret))) throw wrongProof();
    this.#checkKeyProof(a, undefined, keyProof, now);
    this.#signOut(a, (device) => device.id !== ticket.device.id, now);
    this.#enter(a, ticket.device, now);
    this.#setPassword(a, password, now);
    if (ticket.undo) {
      a.previous = null;
      a.resetWait = 0;
      this.#post(mail.changeUndone(a.email, ticket.device.name), now);
    } else {
      a.resetWait = now + WEEK;
      // Nobody may replace anything during the wait, and that includes a request made before it.
      if (a.request) a.request.until = Math.max(a.request.until, a.resetWait);
      this.#post(mail.passwordReset(a.email, ticket.device.name, a.previous!.until), now);
    }
    a.eraseAt = null;
    this.#save(a);
    return this.#welcome(a, now);
  }

  // 7.2 The account

  overview({ who }: { who: Credential }, now: number): object {
    const { a, device } = this.#signedIn(who, now);
    return {
      email: a.email,
      key: a.key,
      devices: a.devices
        .filter(({ out }) => out === null)
        .map((each) => ({ id: each.id, name: each.name, established_at: established(each) })),
      established_at: established(device),
      reset_wait_until: a.resetWait > now ? a.resetWait : null,
      request: a.request && {
        what: a.request.what, device: a.request.device, until: a.request.until, ...(a.request.what === "email" && { email: a.request.email }),
      },
      erase_at: a.eraseAt,
      now,
    };
  }

  changePassword(
    input: { who: Credential; proofs: Proofs; password: NewPassword; keyProof: string; signOutOthers: boolean }, now: number,
  ): object {
    const { a, device } = this.#signedIn(input.who, now);
    this.#checkKeyProof(a, device, input.keyProof, now);
    this.#prove(a, device, input.proofs, NEEDS.changePassword, "account", now);
    this.#setPassword(a, input.password, now);
    this.#post(mail.passwordChanged(a.email, device.name, a.previous!.until), now);
    if (input.signOutOthers) this.#announceSignOut(a, this.#signOut(a, ({ id }) => id !== device.id, now), now);
    this.#save(a);
    return { now };
  }

  replaceRecoveryKey(input: { who: Credential; proofs: Proofs; recovery: NewRecovery; keyProof: string }, now: number): object {
    const { a, device } = this.#signedIn(input.who, now);
    this.#checkKeyProof(a, device, input.keyProof, now);
    const atOnce = this.#mayReplace(a, device, input.proofs, NEEDS.replaceOrAsk, now);
    const recovery = this.#sealed(a.id, "recovery", input.recovery);
    return this.#replaceOrAsk(a, { what: "recovery-key", recovery, device: device.id, until: now + WEEK }, atOnce, now);
  }

  /** Only after the new address was claimed for this account. */
  changeEmail({ who, proofs, email }: { who: Credential; proofs: Proofs; email: string }, now: number): object {
    const { a, device } = this.#signedIn(who, now);
    const atOnce = this.#mayReplace(a, device, proofs, NEEDS.replaceOrAsk, now);
    return this.#replaceOrAsk(a, { what: "email", email, device: device.id, until: now + WEEK }, atOnce, now);
  }

  keep({ who }: { who: Credential }, now: number): object {
    const { a } = this.#signedIn(who, now);
    a.request = null;
    a.eraseAt = null;
    this.#save(a);
    return { now };
  }

  erase({ caller, proofs }: { caller: Caller; proofs: Proofs }, now: number): object {
    const { a, device } = this.#identify(caller, now);
    const shown = this.#prove(a, device, proofs, NEEDS.erase, "account", now);
    a.eraseAt ??= now + WEEK;
    this.#post(mail.eraseRequested(a.email, a.eraseAt), now);
    const byEmail = !(device && shown.has("password"));
    if (byEmail) this.#announceSignOut(a, this.#signOut(a, () => true, now), now);
    this.#save(a);
    return { until: a.eraseAt, now };
  }

  signOut({ caller, proofs, devices }: { caller: Caller; proofs: Proofs; devices: string[] | "others" | "all" }, now: number): object {
    const { a, device: self } = this.#identify(caller, now);
    const chosen = (device: Device) =>
      device.out === null && (devices === "all" || (devices === "others" ? device !== self : devices.includes(device.id)));
    const others = a.devices.filter((device) => chosen(device) && device !== self);
    if (!self || others.length > 0) this.#prove(a, self, proofs, NEEDS.signOutOthers, "account", now);
    this.#signOut(a, chosen, now);
    this.#announceSignOut(a, others, now);
    this.#save(a);
    return { now };
  }

  // 7.3 Records

  /** Checks that the device is signed in, which is all that opening a socket needs. */
  currentStore({ who }: { who: Credential }, now: number): { store: string } {
    this.#signedIn(who, now);
    return { store: this.stores.current().id };
  }

  download({ who, store: id, after }: { who: Credential; store: string | null; after: number }, now: number): object {
    const { device } = this.#signedIn(who, now);
    const store = id === null ? this.stores.current() : this.stores.find(id, device.id, now);
    const { last, more, uploads } = this.stores.download(store, after);
    return { store: store.id, key: store.key, since: store.made, last, now, more, uploads };
  }

  upload(
    { who, store: id, key, after, records }: { who: Credential; store: string; key: number; after: number; records: SyncRecord[] }, now: number,
  ): { upload: Upload; current: boolean } {
    const { a, device } = this.#signedIn(who, now);
    const store = this.stores.find(id, device.id, now);
    const current = store.state === "current";
    // A restored backup can have an earlier key than the account. It has to be replaced before it takes uploads (section 5.6).
    if (key !== store.key || (current && store.key !== a.key)) throw storeChanged();
    return { upload: this.stores.upload(store, after, records, now), current };
  }

  // 7.4 Replacing the store

  makeStore({ who, key }: { who: Credential; key: number }, now: number): object {
    const { a, device } = this.#signedIn(who, now);
    // There's no other reason to replace a store: either its backup is from before the current master key, or there's a new one.
    const wanted = this.stores.current().key < a.key ? a.key : a.key + 1;
    if (key !== wanted) throw badRequest(`Only a store for key ${wanted} can replace this one.`);
    return { store: this.stores.make(key, device.id, now).id, now };
  }

  switchStore(
    input: {
      who: Credential; from: string; after: number; to: string; last: number;
      newKey: {
        proofs: Proofs; password: NewPassword; recovery: NewRecovery; keyProof: string; oldKeyProof: string | null; oldKeys: OldKey[];
      } | null;
    },
    now: number,
  ): object {
    const { a, device } = this.#signedIn(input.who, now);
    const store = this.stores.checkSwitch(input.from, input.after, input.to, input.last, device.id, now);
    if (store.key > a.key) {
      if (!input.newKey) throw badRequest("A new master key needs proofs, password, recovery, key_proof, old_key_proof and old_keys.");
      if (input.newKey.oldKeys.some(({ key }) => key >= store.key)) throw badRequest("old_keys can only have earlier keys.");
      this.#checkKeyProof(a, device, input.newKey.oldKeyProof, now);
      this.#mayReplace(a, device, input.newKey.proofs, NEEDS.replace, now);
      this.#replaceMasterKey(a, store.key, device, input.newKey, now);
    }
    this.stores.switchTo(store, now);
    return { now };
  }

  // For the object around the rules

  exists(): boolean {
    return this.#db.has("account");
  }

  /** Whether the address belongs to this account, or will once a request is carried out. */
  owns(email: string, now: number): boolean {
    const a = this.#load(now);
    return a !== null && (sameAddress(a.email, email) || (a.request?.what === "email" && sameAddress(a.request.email, email)));
  }

  /** The address of an account whose time to be erased has come. */
  erasable(now: number): { id: string; email: string } | null {
    const a = this.exists() ? this.#read() : null;
    return a?.eraseAt != null && a.eraseAt <= now ? { id: a.id, email: a.email } : null;
  }

  /** What a backup needs to know of the account. */
  record(): { id: string; text: string } | null {
    if (!this.exists()) return null;
    const a = this.#read();
    const kept = Object.fromEntries(Object.entries(a).filter(([name]) => !(name in NOBODY)));
    return { id: a.id, text: JSON.stringify(kept) };
  }

  addressIn = (record: string) => (JSON.parse(record) as Kept).email;

  /** Makes a lost account again from its record, with an empty store. Only after the address was claimed for it. */
  revive(record: string, now: number): void {
    this.#make({ ...(JSON.parse(record) as Kept), ...NOBODY }, now);
  }

  /** What the operator can know of the account. Without a note of when it was made, that's the earliest time that's left. */
  summary(now: number): Summary | null {
    const a = this.#load(now);
    if (!a) return null;
    const store = this.stores.current();
    const last = this.stores.last(store);
    const signedIn = a.devices.map(({ first }) => first);
    const createdAt = a.created ?? Math.min(store.made, ...signedIn);
    return {
      accountId: a.id, email: a.email, createdAt, deviceCount: a.devices.filter(({ out }) => out === null).length, storeBytes: last.total,
      uploadCount: last.n, lastUploadAt: last.n > 0 ? last.at : null, lastActiveAt: Math.max(createdAt, last.at, ...signedIn),
    };
  }

  /** The same with more detail, for one account at a time. */
  stats(now: number): Stats | null {
    const summary = this.summary(now);
    return summary && {
      ...summary, storeLimitBytes: this.stores.limit, devices: this.#read().devices.map(({ name, first, out }) => ({ name, first, out })),
      hours: this.stores.hours(this.stores.current(), now),
    };
  }

  /** What open sockets depend on. */
  live(now: number): { devices: Set<string>; store: string } | null {
    const a = this.#load(now);
    if (!a) return null;
    return { devices: new Set(a.devices.filter(({ out }) => out === null).map(({ id }) => id)), store: this.stores.current().id };
  }

  /** Announcements that haven't been sent. Ones that nobody accepted for a day are given up. */
  letters(now: number): { id: number; letter: mail.Letter }[] {
    if (!this.exists()) return [];
    this.#db.run("DELETE FROM mail WHERE until <= ?", now);
    return this.#db
      .all<{ id: number; letter: string }>("SELECT id, letter FROM mail ORDER BY id LIMIT 100")
      .map(({ id, letter }) => ({ id, letter: JSON.parse(this.#secrets.unlock(letter, "mail")) as mail.Letter }));
  }

  letterSent(id: number): void {
    this.#db.run("DELETE FROM mail WHERE id = ?", id);
  }

  /** When something happens by itself next. */
  due(now: number): number | null {
    const a = this.exists() ? this.#read() : null;
    if (!a) return null;
    const unsent = this.#db.all("SELECT id FROM mail LIMIT 1").length > 0;
    const times = [a.request?.until, a.previous?.until, a.eraseAt, this.stores.due(now), unsent ? now + LETTER_RETRY : null];
    return times.reduce<number | null>((first, time) => (time == null ? first : Math.min(first ?? time, time)), null);
  }

  /** One bounded step of what happens by itself. */
  tidy(now: number): void {
    if (this.#load(now)) this.stores.tidy(now);
  }

  // Loading and storing

  #read(): Facts {
    return JSON.parse(this.#db.all<{ facts: string }>("SELECT facts FROM account")[0]!.facts) as Facts;
  }

  /** The account as it is now: everything whose time has come has happened. Null if there is none, or it's to be erased by now. */
  #load(now: number): Facts | null {
    if (!this.exists()) return null;
    const a = this.#read();
    if (a.eraseAt !== null && a.eraseAt <= now) return null;
    const { previous, request } = a;
    if (previous && previous.until <= now) a.previous = null;
    if (request && request.until <= now) this.#replace(a, request, now);
    if (a.previous !== previous || a.request !== request) this.#save(a);
    return a;
  }

  #save(a: Facts): void {
    this.#db.run("INSERT INTO account VALUES (1, ?) ON CONFLICT (one) DO UPDATE SET facts = excluded.facts", JSON.stringify(a));
  }

  #post(letter: mail.Letter, now: number): void {
    this.#db.run("INSERT INTO mail (until, letter) VALUES (?, ?)", now + LETTER_LASTS, this.#secrets.lock(JSON.stringify(letter), "mail"));
  }

  // Who is it, and what did they show?

  #find(a: Facts, { id, token }: Credential): Device | undefined {
    return a.devices.find((device) => device.id === id && same(device.token, sha256(token)));
  }

  #signedIn(who: Credential, now: number): { a: Facts; device: Device } {
    const a = this.#load(now);
    const device = a && this.#find(a, who);
    if (!device || device.out !== null) throw signedOut();
    return { a, device };
  }

  /** The account, and the device if it's signed in or known. An address without an account gets the same answer as a wrong password. */
  #identify(caller: Caller, now: number, credential?: Credential): { a: Facts; device: Device | undefined } {
    if ("who" in caller) return this.#signedIn(caller.who, now);
    const a = this.#load(now);
    const own = a && sameAddress(a.email, caller.email) ? a : null;
    const device = own && credential ? this.#find(own, credential) : undefined;
    // Known devices have their own count, so that strangers can't lock the owner out.
    if (!device && caller.wait > 0) throw slowDown(caller.wait);
    if (!own) throw wrongProof();
    return { a: own, device };
  }

  #wrong(a: Facts, device: Device | undefined, now: number): Error {
    if (device) device.wrong = countOne(device.wrong, now);
    this.#save(a);
    return wrongProof();
  }

  #right(a: Facts, proof: "password" | "recovery" | "previous", login: string): boolean {
    const stored = a[proof]?.login;
    return stored !== undefined && same(stored, this.#hash(a.id, proof === "recovery" ? "recovery" : "password", login));
  }

  /**
   * Checks proofs against the table. Every one that's given must be right. The code comes last, and only if it completes a set, so that
   * nobody without the other proofs can use up its tries.
   */
  #prove(a: Facts, device: Device | undefined, given: Proofs, needs: Proof[][], purpose: Purpose, now: number): Set<Proof> {
    const shown = new Set<Proof>(device ? [device.out === null ? "device" : "known"] : []);
    const enough = () => needs.some((set) => set.every((proof) => shown.has(proof)));
    const wait = device ? waitFor(device.wrong, WRONG_PER_HOUR, now) : 0;
    if (wait > 0) throw slowDown(wait);
    for (const proof of ["password", "recovery", "previous"] as const) {
      const login = given[proof];
      if (login === undefined) continue;
      if (!this.#right(a, proof, login)) throw this.#wrong(a, device, now);
      shown.add(proof);
    }
    if (given.code !== undefined) {
      shown.add("code");
      const places = [a.codes, ...a.devices.map(({ codes }) => codes)];
      if (!enough() || !useCode(places, this.#secrets, a.id, purpose, given.code, device ? "known" : "stranger", now))
        throw this.#wrong(a, device, now);
    }
    if (!enough()) throw this.#wrong(a, device, now);
    return shown;
  }

  #checkKeyProof(a: Facts, device: Device | undefined, proof: string | null, now: number): void {
    if (proof === null || !same(a.keyProof, this.#hash(a.id, "key", proof))) throw this.#wrong(a, device, now);
  }

  /** The waiting periods of section 6.3. Returns whether it happens at once, or only after a week. */
  #mayReplace(a: Facts, device: Device, proofs: Proofs, needs: Proof[][], now: number): boolean {
    const shown = this.#prove(a, device, proofs, needs, "account", now);
    const until = Math.max(established(device), a.resetWait);
    if (until > now) throw mustWait(until);
    return shown.has("recovery") || shown.has("code");
  }

  // Changes. None of these can fail, except #enter before it changes anything.

  #enter(a: Facts, { id, token, name }: NewDevice, now: number): void {
    const device = a.devices.find((each) => each.id === id);
    if (device && !same(device.token, token)) throw badRequest("This device ID is already used.");
    if (device?.out !== null && a.devices.filter(({ out }) => out === null).length >= MAX_DEVICES)
      throw full(`An account can have at most ${MAX_DEVICES} devices.`);
    if (device) Object.assign(device, { name, out: null });
    else a.devices.push(firstSeen({ id, token, name }, now));
  }

  /** Returns the devices it signed out. The server forgets those that aren't established. */
  #signOut(a: Facts, which: (device: Device) => boolean, now: number): Device[] {
    const gone = a.devices.filter((device) => device.out === null && which(device));
    if (gone.length === 0) return gone;
    for (const device of gone) device.out = now;
    const known = a.devices.filter((device) => device.out !== null && established(device) <= device.out);
    const kept = new Set(known.sort((x, y) => y.out! - x.out!).slice(0, MAX_DEVICES));
    a.devices = a.devices.filter((device) => device.out === null || kept.has(device));
    if (gone.some(({ id }) => id === a.request?.device)) a.request = null;
    a.ticket = null;
    return gone;
  }

  #setPassword(a: Facts, password: NewPassword, now: number): void {
    a.previous ??= { ...a.password, until: now + WEEK };
    a.password = this.#sealed(a.id, "password", password);
    a.ticket = null;
  }

  #replaceOrAsk(a: Facts, request: Request, atOnce: boolean, now: number): object {
    if (atOnce) {
      this.#replace(a, request, now);
    } else {
      a.request = request;
      this.#post(mail.changeRequested(a.email, request.what, request.until), now);
    }
    this.#save(a);
    return atOnce ? { now } : { until: request.until, now };
  }

  /** Replaces the recovery key or the address. A request for the same thing is done or out of date after that. */
  #replace(a: Facts, request: Request, now: number): void {
    if (request.what === "email") {
      this.#post(mail.addressChanged(a.email, request.email), now);
      this.#post(mail.addressChanged(request.email, request.email), now);
      a.email = request.email;
      // They went to the old address.
      for (const place of [a, ...a.devices]) place.codes = {};
    } else {
      this.#post(mail.recoveryKeyChanged(a.email), now);
      a.recovery = request.recovery;
    }
    if (a.request?.what === request.what) a.request = null;
    a.ticket = null;
  }

  /** Everything that could open the account before is gone, so all other devices are forgotten, and not only signed out. */
  #replaceMasterKey(
    a: Facts, key: number, device: Device,
    { password, recovery, keyProof, oldKeys }: { password: NewPassword; recovery: NewRecovery; keyProof: string; oldKeys: OldKey[] }, now: number,
  ): void {
    device.codes = {};
    Object.assign(a, {
      key, oldKeys, keyProof: this.#hash(a.id, "key", keyProof),
      password: this.#sealed(a.id, "password", password), previous: null, recovery: this.#sealed(a.id, "recovery", recovery),
      devices: [device], resetWait: 0, request: null, eraseAt: null, codes: {}, ticket: null,
    } satisfies Partial<Facts>);
    this.#post(mail.masterKeyReplaced(a.email), now);
    this.#save(a);
  }

  #announceSignOut(a: Facts, devices: Device[], now: number): void {
    if (devices.length > 0) this.#post(mail.devicesSignedOut(a.email, devices.map(({ name }) => name)), now);
  }

  #newCode(a: Facts, place: Codes, purpose: Purpose, now: number): mail.Letter {
    const digits = newCode(place, this.#secrets, a.id, purpose, now);
    this.#save(a);
    return mail.code(a.email, purpose, digits);
  }

  #countedCode(a: Facts, place: { codes: Codes; codesSent: Count }, purpose: Purpose, now: number): mail.Letter {
    const wait = waitFor(place.codesSent, CODES_PER_HOUR, now);
    if (wait > 0) throw slowDown(wait);
    place.codesSent = countOne(place.codesSent, now);
    return this.#newCode(a, place.codes, purpose, now);
  }

  #welcome(a: Facts, now: number): object {
    return {
      account: a.id, key: a.key, lock: this.#open(a, "password", a.password.lock), old_keys: a.oldKeys, store: this.stores.current().id, now,
    };
  }

  // Secrets at rest (section 9.1)

  #hash = (id: string, kind: "password" | "recovery" | "key", login: string) => this.#secrets.mac("logins", id, kind, login);

  #sealed<T extends { login: string; lock: string }>(id: string, kind: "password" | "recovery", value: T): T {
    return { ...value, login: this.#hash(id, kind, value.login), lock: this.#secrets.lock(value.lock, id, kind) };
  }

  #open = (a: Facts, kind: "password" | "recovery", lock: string) => this.#secrets.unlock(lock, a.id, kind);
}
