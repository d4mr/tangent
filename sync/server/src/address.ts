// One email address: which account claims it, codes for people who aren't signed in to one, and how often it was tried. The account owns
// its address. The claim here only says where to look, so it can be out of date, and the account is always asked.
import { DAY, type Db } from "./db.ts";
import { NONE, countOne, newCode, useCode, waitFor, type Codes, type Count } from "./codes.ts";
import type { Secrets } from "./secrets.ts";

const CODES_PER_HOUR = 5;
const TRIES_PER_HOUR = 20;
/** What isn't claimed is looked at once a day, and removed when there's nothing left to remember. */
export const CLEAN_UP_AFTER = DAY;

interface Facts { account: string | null; codes: Codes; codesSent: Count; tries: Count }

/** `held` names the other account that claims the address. Ask it to let go before trying again. */
export type Claim = "claimed" | "wrong" | { held: string };

export class AddressRules {
  #db: Db;
  #secrets: Secrets;

  constructor(db: Db, secrets: Secrets) {
    this.#db = db;
    this.#secrets = secrets;
  }

  account = () => this.#read().account;

  /** Counts an attempt to sign in or to use a code, and returns how many seconds strangers have to wait. */
  countTry(now: number): number {
    const facts = this.#read();
    const wait = waitFor(facts.tries, TRIES_PER_HOUR, now);
    if (wait === 0) this.#save({ ...facts, tries: countOne(facts.tries, now) });
    return wait;
  }

  /** The same for codes that are sent. */
  countCode(now: number): number {
    const facts = this.#read();
    const wait = waitFor(facts.codesSent, CODES_PER_HOUR, now);
    if (wait === 0) this.#save({ ...facts, codesSent: countOne(facts.codesSent, now) });
    return wait;
  }

  code(name: string, purpose: "sign-up" | "new-address", now: number): string {
    const facts = this.#read();
    const digits = newCode(facts.codes, this.#secrets, name, purpose, now);
    this.#save(facts);
    return digits;
  }

  /** Gives the address to an account that shows a code sent to it. The same account can repeat this with the same code. */
  claim(name: string, account: string, purpose: "sign-up" | "new-address", digits: string, now: number): Claim {
    const facts = this.#read();
    const right = useCode([facts.codes], this.#secrets, name, purpose, digits, "stranger", now, account);
    if (right && facts.account !== null && facts.account !== account) return { held: facts.account };
    if (right) facts.account = account;
    this.#save(facts);
    return right ? "claimed" : "wrong";
  }

  /** Gives the address back to an account that was lost and restored. Returns false if another one has it. */
  reclaim(account: string): boolean {
    const facts = this.#read();
    if (facts.account !== null && facts.account !== account) return false;
    this.#save({ ...facts, account });
    return true;
  }

  release(account: string): void {
    const facts = this.#read();
    if (facts.account === account) this.#save({ ...facts, account: null });
  }

  claimed = () => this.account() !== null;

  /** Whether nothing here matters any more. */
  forgettable(now: number): boolean {
    const { account, codes, codesSent, tries } = this.#read();
    return account === null && Object.values(codes).every(({ until }) => until <= now) && Math.max(codesSent.since, tries.since) + DAY <= now;
  }

  #read(): Facts {
    const [row] = this.#db.has("address") ? this.#db.all<{ facts: string }>("SELECT facts FROM address") : [];
    return row ? (JSON.parse(row.facts) as Facts) : { account: null, codes: {}, codesSent: NONE, tries: NONE };
  }

  #save(facts: Facts): void {
    if (!this.#db.has("address")) this.#db.run("CREATE TABLE address (one INTEGER PRIMARY KEY, facts TEXT NOT NULL)");
    this.#db.run("INSERT INTO address VALUES (1, ?) ON CONFLICT (one) DO UPDATE SET facts = excluded.facts", JSON.stringify(facts));
  }
}
