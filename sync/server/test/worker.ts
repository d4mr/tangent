// The server as it is, with a clock and a mailbox that tests control, and with hooks under /test. None of this is in src/, so no
// configuration can turn it on in a real server.
import { cloudflareMailer, type Letter } from "../src/mail.ts";
import type { Env } from "../src/object.ts";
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
let stopped: Stopped[] | null = null;
const mailbox: Letter[] = [];

const now = () => Date.now() + ahead;
const post = {
  async send(message: unknown) {
    if (mailBroken) throw Object.assign(new Error("no mail today"), { code: mailBroken });
    const { to, subject, text } = message as Letter;
    mailbox.push({ to, subject, text });
    return { messageId: "" };
  },
};
const mailer = () => cloudflareMailer(post, "sync@example.com");

export class AddressObject extends Address {
  override now = now;
  override mailer = mailer;
  override setAlarm = (time: number) => this.ctx.storage.setAlarm(time - ahead);

  async cleanUp() {
    await this.alarm();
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

  /** `crashIn = 2` restarts the object instead of its second transaction from now. */
  override transaction<T>(work: () => T): T {
    if (crashIn > 0 && --crashIn === 0) this.ctx.abort("crash for a test");
    if (failing) throw new Error("broken for a test");
    return super.transaction(work);
  }

  /** Runs the alarm until it's set for later. */
  async runAlarm(): Promise<number> {
    for (let runs = 1; ; runs++) {
      await this.alarm();
      const next = await this.ctx.storage.getAlarm();
      if (next === null || next > Date.now() || runs > 500) return runs;
    }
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

async function hook(name: string, input: any, env: Env): Promise<unknown> {
  const account = () => env.ACCOUNTS.get(env.ACCOUNTS.idFromName(input.account)) as unknown as DurableObjectStub<AccountObject>;
  const address = () =>
    env.ADDRESSES.get(env.ADDRESSES.idFromName(Secrets.of(env).addressName(input.email))) as unknown as DurableObjectStub<AddressObject>;
  switch (name) {
    case "mail": return mailbox.filter(({ to }) => to === input.to);
    case "clock": return (ahead = input.ahead);
    case "break-mail": return (mailBroken = input.code);
    case "crash": return (crashIn = input.in);
    case "fail": return (failing = input.failing);
    case "stop": return (stopped = input.versions);
    case "alarm": return account().runAlarm();
    case "address-alarm": return address().cleanUp();
    case "inspect": return account().inspect();
    case "inspect-address": return address().inspect();
    case "restore": return account().restoreStore(input.key, input.uploads as Upload[]);
    case "rows-written": return account().rowsWritten(input.input);
    default: throw new Error("no such hook");
  }
}

export default {
  async fetch(request, env) {
    const { pathname } = new URL(request.url);
    if (!pathname.startsWith("/test/")) return server.fetch(request, { ...env, STOPPED_VERSIONS: stopped ?? env.STOPPED_VERSIONS });
    return Response.json((await hook(pathname.slice(6), await request.json(), env)) ?? null);
  },
} satisfies ExportedHandler<Env>;
