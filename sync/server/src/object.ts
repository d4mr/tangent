// What both kinds of Durable Object share.
import { DurableObject } from "cloudflare:workers";
import type { AccountObject } from "./account-object.ts";
import type { AddressObject } from "./address-object.ts";
import type { Db } from "./db.ts";
import { cloudflareMailer, type Mailer } from "./mail.ts";
import { Secrets } from "./secrets.ts";
import type { Stopped } from "./versions.ts";

export interface Env {
  ACCOUNTS: DurableObjectNamespace<AccountObject>;
  ADDRESSES: DurableObjectNamespace<AddressObject>;
  EMAIL: SendEmail;
  NETWORK_LIMIT: RateLimit;
  SERVER_SECRET: string;
  /** Which secret that must be. It isn't secret itself. */
  SECRET_CHECK: string;
  EMAIL_FROM: string;
  /** Versions that can't sync any more, because they damage data. */
  STOPPED_VERSIONS: Stopped[];
  /** How much an account's store can hold. */
  STORE_LIMIT_MB: number;
  /** Answers that could show whether an address has an account take at least this long. */
  EVEN_ANSWER_MS: number;
}

const sqlite = (sql: SqlStorage): Db => ({
  has: (table) => sql.exec("SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?", table).toArray().length > 0,
  all: <T>(query: string, ...values: unknown[]) => sql.exec(query, ...values).toArray() as T[],
  run: (query, ...values) => void sql.exec(query, ...values),
});

export abstract class SyncObject extends DurableObject<Env> {
  protected db: Db;
  protected secrets: Secrets;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.db = sqlite(ctx.storage.sql);
    this.secrets = Secrets.of(env);
  }

  /** The tests replace these three in a subclass. Nothing in the configuration can. */
  protected now = () => Date.now();
  protected mailer = (): Mailer => cloudflareMailer(this.env.EMAIL, this.env.EMAIL_FROM);
  protected setAlarm = (time: number) => this.ctx.storage.setAlarm(time);

  protected transaction<T>(work: () => T): T {
    return this.ctx.storage.transactionSync(work);
  }

  /** Makes sure that the alarm runs by this time. Setting one costs a row, so it's left alone if it's early enough. */
  protected async wakeBy(time: number): Promise<void> {
    const set = await this.ctx.storage.getAlarm();
    if (set === null || set > time) await this.setAlarm(time);
  }
}

/** Logs that something broke, but never the message, because it could quote what someone sent. */
export function report(where: string, error: unknown): void {
  const { name, stack } = error instanceof Error ? error : { name: typeof error, stack: "" };
  const frames = (stack ?? "").split("\n").filter((line) => /^\s+at /.test(line));
  console.error([`${where} failed: ${name}`, ...frames].join("\n"));
}
