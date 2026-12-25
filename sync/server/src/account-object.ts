import { AccountRules } from "./account.ts";
import type { Claim } from "./address.ts";
import { Backups } from "./backup.ts";
import { credential, respond, socketCredential } from "./http.ts";
import type { Letter } from "./mail.ts";
import { SyncObject, type Env } from "./object.ts";
import { report } from "./report.ts";
import type { Upload } from "./store.ts";
import { removeSummary, savedActive, saveSummary } from "./summaries.ts";
import type { Stats, Summary } from "./summary.ts";
import { Refusal, answer, wrongProof, type Credential, type Reply } from "./wire.ts";
import { MIB, MINUTE } from "./db.ts";

type Reads = "salts" | "overview" | "download";
type Changes =
  | "signIn" | "recover" | "finishRecovery" | "changePassword" | "replaceRecoveryKey" | "keep" | "erase" | "signOut" | "makeStore" | "switchStore";
type Input<Call extends keyof AccountRules> = AccountRules[Call] extends (input: infer I, now: number) => unknown ? I : never;
/** The name of a call and what it takes. */
type Named<Calls extends keyof AccountRules> = { [Call in Calls]: [call: Call, input: Input<Call>] }[Calls];

const SIGNED_OUT = 4001;
const STORE_CHANGED = 4002;
const RETRY = 5 * MINUTE;
/** How often a device that only uploads and downloads brings the account's row for the operator up to date. */
const INDEX_EVERY = 15 * MINUTE;

interface Socket { device: string; store: string }

/**
 * One account with everything it stores, named by the account ID. The rules decide. This file runs each call in one transaction, and after that
 * brings sockets, emails and the alarm in line with what's stored. The alarm also writes the backups.
 */
export class AccountObject extends SyncObject {
  #rules = new AccountRules(this.db, this.secrets, this.env.STORE_LIMIT_MB * MIB);
  #backups = new Backups({
    db: this.db, rules: this.#rules, secrets: this.secrets, bucket: this.env.BACKUPS, wait: this.env.BACKUP_AFTER_MINUTES * MINUTE,
    transaction: (work) => this.transaction(work),
    claim: async (email, account) => await this.#address(email).reclaim(account),
  });
  #sending: Promise<void> = Promise.resolve();
  /** Writes of the account's row, one after the other. It never rejects. */
  #indexing: Promise<unknown> = Promise.resolve();
  /** The write that hasn't begun yet. It'll read the account when it does, so there's no need for another. Only one that's "due" looks at the row's age. */
  #indexWaits: "due" | "changed" | null = null;
  /** When the row says that the account was last used. 0 if that has to be looked up: this object was just loaded, or a write hasn't succeeded. */
  #indexedAt = 0;
  /** When a device last made a call, since this object was loaded. */
  #usedAt = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  read(...named: Named<Reads>): Reply {
    const reply = this.#run(() => this.#call(named));
    if (reply.status === 200 && named[0] !== "salts") this.#used();
    return reply;
  }

  async change(...named: Named<Changes>): Promise<Reply> {
    const { letter, ...reply } = this.#run(() => this.#call(named));
    await this.#catchUp(reply.status === 200 && (named[0] === "signOut" || named[0] === "signIn"));
    if (reply.status === 200) this.#used(true);
    return letter ? this.afterSending(letter, reply) : reply;
  }

  async code(input: Input<"code">): Promise<Reply> {
    const now = this.now();
    return this.afterSending(this.transaction(() => this.#rules.code(input, now)), { status: 200, body: { now } });
  }

  /** Null if the account doesn't know this device. */
  async codeForDevice(input: Input<"codeForDevice">): Promise<Reply | null> {
    const now = this.now();
    let letter: Letter | null | undefined;
    const reply = this.#run(() => {
      letter = this.#rules.codeForDevice(input, now);
      return { now };
    });
    if (letter === null) return null;
    return letter ? this.afterSending(letter, reply) : reply;
  }

  async upload(input: Input<"upload">): Promise<Reply> {
    const now = this.now();
    let stored: ReturnType<AccountRules["upload"]> | undefined;
    const reply = this.#run(() => {
      stored = this.#rules.upload(input, now);
      return { n: stored.upload.n, now };
    });
    if (stored?.current) this.#push(input.who, input.store, stored.upload);
    if (stored) {
      const { upload, current } = stored;
      await this.wakeBy(Math.min(this.#rules.stores.dueFor(upload), current ? this.#backups.dueFor(upload) : Infinity));
      this.#used();
    }
    return reply;
  }

  // Calls that also need an address. The claim of an address for this account is only ever made or dropped here, one at a time, so that a
  // claim can't be dropped between making it and storing the address. If this stops halfway, the same call can simply be repeated.

  create(input: Input<"create"> & { code: string }): Promise<Reply | Exclude<Claim, string>> {
    return this.#alone(async () => {
      if (this.#rules.exists()) return this.#run(() => this.#rules.created(input, this.now()));
      const claim = await this.#address(input.email).claim(input.email, input.account, "sign-up", input.code);
      if (claim === "wrong") return wrongProof().reply;
      if (claim !== "claimed") return claim;
      const reply = this.#run(() => this.#rules.create(input, this.now()));
      await this.#catchUp();
      this.#used(true);
      return reply;
    });
  }

  changeEmail(account: string, code: string, input: Input<"changeEmail">): Promise<Reply | Exclude<Claim, string>> {
    return this.#alone(async () => {
      const signedIn = this.#run(() => this.#rules.currentStore(input, this.now()));
      if (signedIn.status !== 200) return signedIn;
      const claim = await this.#address(input.email).claim(input.email, account, "new-address", code);
      if (claim === "wrong") return wrongProof().reply;
      if (claim !== "claimed") return claim;
      const reply = this.#run(() => this.#rules.changeEmail(input, this.now()));
      await this.#catchUp();
      if (reply.status === 200) this.#used(true);
      return reply;
    });
  }

  /** Drops the claim of an address that isn't, or is no longer, this account's. Returns false if it is. */
  letGo(account: string, email: string): Promise<boolean> {
    return this.#alone(async () => {
      if (this.transaction(() => this.#rules.owns(email, this.now()))) return false;
      await this.#address(email).release(account);
      return true;
    });
  }

  /** Opens a socket. */
  override async fetch(request: Request): Promise<Response> {
    const { who } = credential(socketCredential(request));
    const reply = this.#run(() => this.#rules.currentStore({ who }, this.now()));
    if (reply.status !== 200) return respond(reply);
    const { 0: client, 1: server } = new WebSocketPair();
    for (const older of this.ctx.getWebSockets(who.id)) older.close(1000, "replaced");
    this.ctx.acceptWebSocket(server, [who.id]);
    server.serializeAttachment({ device: who.id, store: reply.body.store as string } satisfies Socket);
    this.#used();
    return new Response(null, { status: 101, webSocket: client, headers: { "sec-websocket-protocol": "tangent-sync-1" } });
  }

  override webSocketMessage(socket: WebSocket): void {
    // Pings are answered without waking the object. Devices send nothing else.
    socket.close(1008, "unexpected message");
  }

  protected override async onAlarm(): Promise<void> {
    if (await this.#erase()) return;
    this.transaction(() => this.#rules.tidy(this.now()));
    const backedUp = await this.#backUp();
    await this.#catchUp();
    if (!backedUp) await this.setAlarm(this.now() + RETRY);
    // Whatever wasn't in the row yet, once this is the last alarm for now. Every upload is followed by one, for its backup.
    else if (this.#due() > this.now()) this.#index("changed");
  }

  /**
   * For the operator's dashboard, which is another Worker. It isn't reachable over HTTP. Also brings the account's row up to date, or removes the one of
   * `account` if there's no such account any more.
   */
  async stats(account: string): Promise<Stats | null> {
    const stats = this.transaction(() => this.#rules.stats(this.now()));
    const own = stats && { ...stats, lastActiveAt: Math.max(stats.lastActiveAt, this.#usedAt) };
    const db = this.env.ADMIN_DB;
    if (!db) return own;
    try {
      const row = await this.#inTurn(() => this.#saveRow(db));
      if (!row) await this.#inTurn(() => removeSummary(db, account));
      return own && { ...own, ...row };
    } catch (error) {
      report("indexing", error);
      return own;
    }
  }

  /** Writes the account's row now, and throws if that fails. Returns false if there's no account here. */
  async syncIndex(): Promise<boolean> {
    const db = this.env.ADMIN_DB;
    if (!db) throw new Error("This server has no ADMIN_DB");
    return (await this.#inTurn(() => this.#saveRow(db))) !== null;
  }

  /** For operators, through the workflow in restore.ts. It isn't reachable over HTTP. See `Backups.restore`. */
  async restore(run: string, account: string, moment: number): Promise<string | null> {
    const outcome = this.transaction(() => this.#backups.restore(run, account, moment, this.now()));
    await this.#catchUp();
    return outcome;
  }

  /** One step of writing backups or putting one back. Returns false if it has to be tried again, such as when the bucket can't be reached. */
  async #backUp(): Promise<boolean> {
    try {
      const step = () => this.#backups.step(this.now());
      // Making a lost account again claims its address.
      await (this.#rules.exists() ? step() : this.#alone(step));
      return true;
    } catch (error) {
      report("a backup", error);
      return false;
    }
  }

  #call([call, input]: Named<Reads | Changes>): object {
    return (this.#rules[call] as (input: unknown, now: number) => object).call(this.#rules, input, this.now());
  }

  #run(work: () => object): Reply {
    return this.transaction(() => answer(work));
  }

  /** Nothing else reaches this object until `work` is done. An exception must not get out of the block, because that would restart the object. */
  async #alone<T>(work: () => Promise<T>): Promise<T> {
    const result = await this.ctx.blockConcurrencyWhile(() => work().then((value) => ({ value }), (error: unknown) => ({ error })));
    if ("error" in result) throw result.error;
    return result.value;
  }

  #address(email: string) {
    return this.env.ADDRESSES.get(this.env.ADDRESSES.idFromName(this.secrets.addressName(email)));
  }

  async #catchUp(devicesChanged = false): Promise<void> {
    const live = this.transaction(() => this.#rules.live(this.now()));
    for (const socket of this.ctx.getWebSockets()) {
      const { device, store } = socket.deserializeAttachment() as Socket;
      if (!live?.devices.has(device)) socket.close(SIGNED_OUT, "signed_out");
      else if (store !== live.store) socket.close(STORE_CHANGED, "store_changed");
      else if (devicesChanged && socket.readyState === WebSocket.OPEN) socket.send("devices");
    }
    const due = this.#due();
    if (due < Infinity) await this.wakeBy(due);
    this.#sending = this.#sending.then(() => this.#sendLetters());
    this.ctx.waitUntil(this.#sending);
  }

  #due(): number {
    return Math.min(this.#rules.due(this.now()) ?? Infinity, this.#backups.due(this.now()) ?? Infinity);
  }

  /** A device made a call that worked. `changed` is for calls that can change what's in the row besides its uploads. */
  #used(changed = false): void {
    this.#usedAt = this.now();
    if (changed) this.#index("changed");
    else if (this.#indexIsOld()) this.#index("due");
  }

  /** Has the account's row written. Nobody waits for it, and if it fails, the next write makes up for it. */
  #index(why: "due" | "changed"): void {
    const db = this.env.ADMIN_DB;
    if (!db) return;
    const waits = this.#indexWaits;
    if (waits !== "changed") this.#indexWaits = why;
    if (waits) return;
    this.ctx.waitUntil(this.#inTurn(async () => {
      const due = this.#indexWaits === "due";
      this.#indexWaits = null;
      if (!due || await this.#rowIsOld(db)) await this.#saveRow(db);
    }).catch((error: unknown) => report("indexing", error)));
  }

  #indexIsOld = () => this.#usedAt - this.#indexedAt >= INDEX_EVERY;

  /** Objects are unloaded after a few quiet seconds, so the row itself has to tell how old it is. Reading it costs far less than writing it. */
  async #rowIsOld(db: D1Database): Promise<boolean> {
    const summary = this.#indexedAt === 0 && this.transaction(() => this.#rules.summary(this.now()));
    if (summary) this.#indexedAt = await savedActive(db, summary);
    return this.#indexIsOld();
  }

  /** Two writes at once could arrive the wrong way round, and then the older one would stay. */
  #inTurn<T>(work: () => Promise<T>): Promise<T> {
    const done = this.#indexing.then(work);
    this.#indexing = done.catch(() => {});
    return done;
  }

  async #saveRow(db: D1Database): Promise<Summary | null> {
    const now = this.now();
    const summary = this.transaction(() => this.#rules.summary(now));
    if (!summary) return null;
    this.#indexedAt = 0;
    const row = await saveSummary(db, { ...summary, lastActiveAt: Math.max(summary.lastActiveAt, this.#usedAt) }, now);
    this.#indexedAt = row.lastActiveAt;
    return { ...summary, ...row };
  }

  #push(sender: Credential, store: string, upload: Upload): void {
    const message = JSON.stringify({ store, upload });
    for (const socket of this.ctx.getWebSockets())
      if ((socket.deserializeAttachment() as Socket).device !== sender.id && socket.readyState === WebSocket.OPEN) socket.send(message);
  }

  /** A letter that isn't accepted stays stored, and the alarm tries again, unless the address is the reason. */
  async #sendLetters(): Promise<void> {
    for (const { id, letter } of this.transaction(() => this.#rules.letters(this.now()))) {
      try {
        await this.mailer().send(letter);
      } catch (error) {
        if (!(error instanceof Refusal)) {
          report("sending an email", error);
          continue;
        }
      }
      this.#rules.letterSent(id);
    }
  }

  /** Erases everything once its time has come, backups too. The account itself goes last, so that this can be repeated if it fails. */
  async #erase(): Promise<boolean> {
    // A write that has begun would bring the row back. From now on none does, because the account counts as gone. This can't wait in the block below,
    // which holds up the answer to anything that began before it. If the time comes only after this look, the next alarm erases it.
    if (!this.#rules.erasable(this.now())) return false;
    await this.#indexing;
    return this.#alone(async () => {
      const account = this.#rules.erasable(this.now());
      if (!account) return false;
      try {
        await this.#backups.erase(account.id);
        await this.#address(account.email).release(account.id);
        if (this.env.ADMIN_DB) await removeSummary(this.env.ADMIN_DB, account.id);
      } catch (error) {
        report("erasing an account", error);
        await this.setAlarm(this.now() + RETRY);
        return true;
      }
      for (const socket of this.ctx.getWebSockets()) socket.close(SIGNED_OUT, "signed_out");
      await this.ctx.storage.deleteAll();
      return true;
    });
  }
}
