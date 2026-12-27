// The server as it is, with a clock and a mailbox that tests control, and with hooks under /test. None of this is in src/, so no
// configuration can turn it on in a real server.
import { maybeBearer } from "../src/http.ts";
import { cloudflareMailer, type Letter } from "../src/mail.ts";
import type { Env } from "../src/object.ts";
import type { Order } from "../src/restore.ts";
import type { Upload } from "../src/store.ts";
import { Secrets } from "../src/secrets.ts";
import type { Stopped } from "../src/versions.ts";
import server, { AccountObject as Account, AddressObject as Address } from "../src/worker.ts";

// Miniflare runs the Worker and its objects in one isolate, so they share these.
let ahead = 0;
/** The error code that Cloudflare's email service answers with. */
let mailBroken: string | null = null;
let crashIn = 0;
let failing = false;
let bucketBroken = false;
/** For the database of the dashboard: whether it fails, and how many milliseconds a write takes to begin. */
let index = { broken: false, slow: 0 };
let closed: boolean | null = null;
let stopped: Stopped[] | null = null;
const mailbox: Letter[] = [];

// The device tests need to distinguish an unchanged store from one that sent
// everything again. Record only opaque IDs, including attempts the server refused.
type Attempt = { device: string; ids: string[]; accepted: boolean };
let attempts: Attempt[] | undefined;

let hold = false;

/** Where the clock goes once it has been read, for a time that comes between two looks at it. */
let next: number | null = null;
const now = () => {
  const time = Date.now() + ahead;
  if (next !== null) [ahead, next] = [next, null];
  return time;
};
const post = {
  async send(message: unknown) {
    if (mailBroken) throw Object.assign(new Error("no mail today"), { code: mailBroken });
    const { to, subject, text } = message as Letter;
    mailbox.push({ to, subject, text });
    return { messageId: "" };
  },
};
const mailer = () => cloudflareMailer(post, "sync@example.com");

export { Restore } from "../src/restore.ts";

/** A bucket that can't be reached while `bucketBroken` is set. */
const bucket = (real: R2Bucket) => new Proxy(real, {
  get: (target, name) => (...input: unknown[]) => {
    if (bucketBroken) throw new Error("no bucket today");
    return (target as any)[name](...input);
  },
});

const slowly = <T>(work: () => Promise<T>) => new Promise((done) => setTimeout(done, index.slow)).then(work);
/** Only what the accounts use. */
const database = (real: D1Database) => ({
  prepare: (query: string) => ({
    bind(...values: unknown[]) {
      if (index.broken) throw new Error("no database today");
      const statement = real.prepare(query).bind(...values);
      return { first: () => slowly(() => statement.first()), run: () => slowly(() => statement.run()) };
    },
  }),
}) as unknown as D1Database;

export class AddressObject extends Address {
  override now = now;
  override mailer = mailer;
  override setAlarm = (time: number) => this.ctx.storage.setAlarm(time - ahead);

  async cleanUp() {
    await this.alarm();
  }

  async lose() {
    await this.ctx.storage.deleteAll();
  }

  async inspect() {
    return { tables: tables(this.ctx), alarm: await this.ctx.storage.getAlarm(), facts: facts(this.ctx, "address") };
  }
}

export class AccountObject extends Account {
  override now = now;
  override mailer = mailer;
  override setAlarm = (time: number) => this.ctx.storage.setAlarm(time - ahead);
  #instance = crypto.randomUUID();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, { ...env, BACKUPS: bucket(env.BACKUPS), ...(env.ADMIN_DB && { ADMIN_DB: database(env.ADMIN_DB) }) });
  }

  /** `crashIn = 2` restarts the object instead of its second transaction from now. */
  override transaction<T>(work: () => T): T {
    if (crashIn > 0 && --crashIn === 0) this.ctx.abort("crash for a test");
    if (failing) throw new Error("broken for a test");
    return super.transaction(work);
  }

  /** Runs the alarm until it's set for later. */
  async runAlarm(): Promise<number> {
    for (let runs = 1; ; runs++) {
      await this.ctx.storage.deleteAlarm(); // as Cloudflare does before it runs one
      await this.alarm();
      const next = await this.ctx.storage.getAlarm();
      if (next === null || next > Date.now() || runs > 500) return runs;
    }
  }

  /** Loses everything, as if Cloudflare had. */
  async lose() {
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    this.ctx.abort("everything is gone for a test");
  }

  /** Removes the uploads after this one, and leaves the rest as it is. */
  async damage(after: number) {
    this.ctx.storage.sql.exec("DELETE FROM upload WHERE id > (SELECT slot * 1099511627776 + ? FROM store WHERE state = 'current')", after);
  }

  async inspect() {
    const sql = this.ctx.storage.sql;
    return {
      instance: this.#instance, tables: tables(this.ctx), alarm: await this.ctx.storage.getAlarm(), facts: facts(this.ctx, "account"),
      sockets: this.ctx.getWebSockets().length,
      uploads: tables(this.ctx).includes("upload") ? sql.exec("SELECT id, bytes, total FROM upload ORDER BY id").toArray() : [],
      mail: tables(this.ctx).includes("mail") ? sql.exec("SELECT letter FROM mail").toArray() : [],
    };
  }

  /** How many rows an upload writes, which is what it costs. */
  async rowsWritten(input: Parameters<Account["upload"]>[0]) {
    const sql = this.ctx.storage.sql;
    let written = 0;
    const exec = sql.exec.bind(sql);
    sql.exec = ((query: string, ...values: unknown[]) => {
      const cursor = exec(query, ...values);
      const rows = cursor.toArray();
      written += cursor.rowsWritten;
      return { toArray: () => rows };
    }) as typeof sql.exec;
    const reply = await this.upload(input);
    sql.exec = exec;
    return { reply, written };
  }
}

const tables = (ctx: DurableObjectState) =>
  ctx.storage.sql.exec("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\'").toArray().map(({ name }) => String(name));
const facts = (ctx: DurableObjectState, table: string) =>
  tables(ctx).includes(table) ? JSON.parse(String(ctx.storage.sql.exec(`SELECT facts FROM ${table}`).one().facts)) : null;

/** Puts a backup with these uploads into the bucket, and then the account is restored from it like any other. */
async function restore(account: DurableObjectStub<AccountObject>, env: Env, { account: id, key, uploads }: { account: string; key: number; uploads: Upload[] }) {
  const last = uploads.at(-1)!.n;
  const moment = now() + 1000;
  const at = new Date(moment).toISOString();
  await env.BACKUPS.put(`${id}/store/${at}/${at}/${key}/0-${last}-${last}`, uploads.map((upload) => JSON.stringify([upload])).join("\n"));
  const run = crypto.randomUUID();
  for (let tries = 0; tries < 20; tries++) {
    const outcome = await account.restore(run, id, moment);
    if (outcome === "restored") return outcome;
    if (outcome !== null) throw new Error(outcome);
    await account.runAlarm();
  }
  throw new Error("the restore doesn't end");
}

async function hook(name: string, input: any, env: Env & { RESTORE: Workflow<Order> }): Promise<unknown> {
  const account = () => env.ACCOUNTS.get(env.ACCOUNTS.idFromName(input.account)) as unknown as DurableObjectStub<AccountObject>;
  const address = () =>
    env.ADDRESSES.get(env.ADDRESSES.idFromName(Secrets.of(env).addressName(input.email))) as unknown as DurableObjectStub<AddressObject>;
  switch (name) {
    case "watch-uploads": attempts = []; return true;
    case "upload-attempts": return attempts ?? null;
    case "mail": return mailbox.filter(({ to }) => to === input.to);
    case "clock": return (next = null, ahead = input.ahead);
    case "clock-once-read": return (next = input.ahead);
    case "break-mail": return (mailBroken = input.code);
    case "crash": return (crashIn = input.in);
    case "fail": return (failing = input.failing);
    case "stop": return (stopped = input.versions);
    case "alarm": return account().runAlarm();
    case "address-alarm": return address().cleanUp();
    case "inspect": return account().inspect();
    case "inspect-address": return address().inspect();
    case "restore": return restore(account(), env, input);
    case "damage": return account().damage(input.after);
    case "lose": return account().lose().catch(() => null);
    case "lose-address": return address().lose();
    case "break-bucket": return (bucketBroken = input.broken);
    case "index": return (index = input);
    case "close": return (closed = input.closed);
    case "ask-restore": return account().restore(input.run, input.account, input.moment);
    case "start-restore": return (await env.RESTORE.create({ params: input.params })).id;
    case "restore-status": return (await env.RESTORE.get(input.id)).status();
    case "rows-written": return account().rowsWritten(input.input);
    default: throw new Error("no such hook");
  }
}

export default {
  async fetch(request, env) {
    const { pathname } = new URL(request.url);
    if (["/test/hold-read", "/test/reading", "/test/release-read"].includes(pathname)) {
      hold = pathname !== "/test/release-read";
      return env.READS.fetch(request);
    }
    if (!pathname.startsWith("/test/")) {
      const service = { ...env, STOPPED_VERSIONS: stopped ?? env.STOPPED_VERSIONS, CLOSED: closed ?? env.CLOSED };
      if (hold && pathname === "/v1/records" && request.method === "GET") {
        await env.READS.fetch("https://test/entered");
      }
      if (attempts && pathname === "/v1/records" && request.method === "POST") {
        if (attempts.length >= 1000) throw new Error("Too many upload attempts");
        const { records } = await request.clone().json<{ records: { id: string }[] }>();
        const attempt = { device: maybeBearer(request)?.who.id ?? "", ids: records.map(({ id }) => id), accepted: false };
        attempts.push(attempt);
        const response = await server.fetch(request, service);
        attempt.accepted = response.ok;
        return response;
      }
      return server.fetch(request, service);
    }
    return Response.json((await hook(pathname.slice(6), await request.json(), env)) ?? null);
  },
} satisfies ExportedHandler<Env & { RESTORE: Workflow<Order>; READS: Fetcher }>;
