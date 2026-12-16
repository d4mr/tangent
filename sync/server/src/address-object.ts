import { AddressRules, CLEAN_UP_AFTER, type Claim } from "./address.ts";
import * as mail from "./mail.ts";
import { SyncObject } from "./object.ts";
import { slowDown, type Reply } from "./wire.ts";

/** One email address. Its name is an HMAC of the address, and it never calls another object. */
export class AddressObject extends SyncObject {
  #rules = new AddressRules(this.db, this.secrets);

  /** Which account to ask about this address, and how long strangers have to wait. */
  async look(countTry: boolean): Promise<{ account: string | null; wait: number }> {
    const wait = countTry ? this.transaction(() => this.#rules.countTry(this.now())) : 0;
    await this.#cleanUpLater();
    return { account: this.#rules.account(), wait };
  }

  /** The same before sending a code for an account. */
  async lookForCode(): Promise<{ account: string | null; wait: number }> {
    const wait = this.transaction(() => this.#rules.countCode(this.now()));
    await this.#cleanUpLater();
    return { account: this.#rules.account(), wait };
  }

  async sendCode(email: string, purpose: "sign-up" | "new-address"): Promise<Reply> {
    const now = this.now();
    const wait = this.transaction(() => this.#rules.countCode(now));
    if (wait > 0) return slowDown(wait).reply;
    const digits = this.transaction(() => this.#rules.code(this.secrets.addressName(email), purpose, now));
    await this.#cleanUpLater();
    return this.afterSending(mail.code(email, purpose, digits), { status: 200, body: { now } });
  }

  claim(email: string, account: string, purpose: "sign-up" | "new-address", digits: string): Claim {
    return this.transaction(() => this.#rules.claim(this.secrets.addressName(email), account, purpose, digits, this.now()));
  }

  reclaim(account: string): boolean {
    return this.transaction(() => this.#rules.reclaim(account));
  }

  async release(account: string): Promise<void> {
    this.transaction(() => this.#rules.release(account));
    await this.#cleanUpLater();
  }

  protected override async onAlarm(): Promise<void> {
    if (this.#rules.forgettable(this.now())) await this.ctx.storage.deleteAll();
    else await this.#cleanUpLater();
  }

  async #cleanUpLater(): Promise<void> {
    if (this.db.has("address") && !this.#rules.claimed()) await this.wakeBy(this.now() + CLEAN_UP_AFTER);
  }
}
