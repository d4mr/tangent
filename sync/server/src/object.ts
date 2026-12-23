// What both kinds of Durable Object share.
import { DurableObject } from "cloudflare:workers";
import type { AccountObject } from "./account-object.ts";
import type { AddressObject } from "./address-object.ts";
import { HOUR, type Db } from "./db.ts";
import { cloudflareMailer, type Letter, type Mailer } from "./mail.ts";
import { report } from "./report.ts";
import { Secrets } from "./secrets.ts";
import type { Stopped } from "./versions.ts";
import { Refusal, type Reply } from "./wire.ts";

export interface Env {
  ACCOUNTS: DurableObjectNamespace<AccountObject>;
  ADDRESSES: DurableObjectNamespace<AddressObject>;
  /** Where backups go. Nobody else can read it. */
  BACKUPS: R2Bucket;
  /** Where each account keeps a row about itself for the dashboard. A server can do without. */
  ADMIN_DB?: D1Database;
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
  /** How long an upload can wait for its backup. */
  BACKUP_AFTER_MINUTES: number;
  /** While everything is being restored: no call is answered, so that nobody signs up again with an address that comes back. */
  CLOSED: boolean;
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

  /** For an email that the person waits for: the answer, or that it can't be delivered. */
  protected async afterSending(letter: Letter, reply: Reply): Promise<Reply> {
    try {
      await this.mailer().send(letter);
      return reply;
    } catch (error) {
      if (error instanceof Refusal) return error.reply;
      throw error;
    }
  }

  /** What there is to do when the alarm goes off. */
  protected abstract onAlarm(): Promise<void>;

  /** Cloudflare drops an alarm that fails a few times in a row, and then nothing here would be tidied or erased any more. So it tries again later. */
  override async alarm(): Promise<void> {
    try {
      await this.onAlarm();
    } catch (error) {
      report("an alarm", error);
      await this.setAlarm(this.now() + HOUR);
    }
  }

  /** Makes sure that the alarm runs by this time. Setting one costs a row, so it's left alone if it's early enough. */
  protected async wakeBy(time: number): Promise<void> {
    const set = await this.ctx.storage.getAlarm();
    if (set === null || set > time) await this.setAlarm(time);
  }
}
