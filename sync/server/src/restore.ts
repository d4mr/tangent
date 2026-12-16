// For operators: puts accounts back as they were at a moment. It's started with Cloudflare's own tools by someone who may, and has no address on the
// internet. Each account does the work itself (backup.ts). This only tells them to, and waits. README.md says how to use it.
import { WorkflowEntrypoint, type WorkflowEvent, type WorkflowStep } from "cloudflare:workers";
import { NonRetryableError } from "cloudflare:workflows";
import { RESTORED } from "./backup.ts";
import type { Env } from "./object.ts";
import { bytesLength } from "./wire.ts";

/** `accounts` is a list of account IDs, or "all" for everyone in the bucket. Without a moment it's the newest there is. */
export interface Order { accounts: string[] | "all"; moment?: string }
/** `failed` says why for each account. An account that isn't there was only told to, and goes on by itself. */
export interface Outcome { restored: number; failed: Record<string, string>; unfinished: string[] }

const AT_ONCE = 200;
/** Between two looks, in seconds. Together almost 3 hours, for accounts whose files can't be reached for a while. */
const PAUSES = [2, 3, 5, 10, 20, 30, 60, ...Array.from({ length: 30 }, () => 300)];

/** `cf workflows instances create --params` passes the JSON on as a text. */
function read(payload: unknown): Partial<Order> {
  try {
    return Object((typeof payload === "string" ? JSON.parse(payload) : payload) ?? {});
  } catch {
    throw new NonRetryableError("the order isn't JSON");
  }
}

function check(payload: unknown, now: number): { accounts: Order["accounts"]; moment: number } {
  const { accounts, moment } = read(payload);
  const known = accounts === "all" || (Array.isArray(accounts) && accounts.length > 0 && accounts.every((id) => bytesLength(id) === 16));
  if (!accounts || !known) throw new NonRetryableError('accounts must be a list of account IDs, or "all"');
  const time = moment === undefined ? now : Date.parse(moment);
  if (!(time <= now)) throw new NonRetryableError("moment must be a time that has passed, such as 2026-12-17T10:00:00Z");
  return { accounts, moment: time };
}

export class Restore extends WorkflowEntrypoint<Env, Order> {
  override async run({ payload, instanceId, timestamp }: WorkflowEvent<Order>, step: WorkflowStep): Promise<Outcome> {
    const { accounts: wanted, moment } = check(payload, timestamp.getTime());
    const outcome: Outcome = { restored: 0, failed: {}, unfinished: [] };
    let cursor: string | null = null;
    for (let page = 1; ; page++) {
      const { accounts, next }: { accounts: string[]; next: string | null } =
        await step.do(`find accounts, page ${page}`, () => this.#accounts(wanted, cursor));
      let left = accounts;
      for (let look = 0; left.length > 0 && look <= PAUSES.length; look++) {
        if (look > 0) await step.sleep(`page ${page}, pause ${look}`, PAUSES[look - 1]! * 1000);
        const answers: Record<string, string | null> =
          await step.do(`page ${page}, look ${look + 1}`, () => this.#ask(left, `${instanceId} ${moment}`, moment));
        for (const [account, answer] of Object.entries(answers)) {
          if (answer === RESTORED) outcome.restored += 1;
          else if (answer !== null) outcome.failed[account] = answer;
        }
        left = left.filter((account) => answers[account] === null);
      }
      outcome.unfinished.push(...left);
      if (next === null) return outcome;
      cursor = next;
    }
  }

  async #accounts(wanted: Order["accounts"], cursor: string | null): Promise<{ accounts: string[]; next: string | null }> {
    if (wanted !== "all") {
      const from = Number(cursor ?? 0);
      const until = from + AT_ONCE;
      return { accounts: wanted.slice(from, until), next: until < wanted.length ? String(until) : null };
    }
    const page = await this.env.BACKUPS.list({ delimiter: "/", limit: AT_ONCE, ...(cursor && { cursor }) });
    return { accounts: page.delimitedPrefixes.map((name) => name.slice(0, -1)), next: page.truncated ? page.cursor : null };
  }

  /** Tells each account to begin, or hears how it's going. Asking again changes nothing. */
  async #ask(accounts: string[], run: string, moment: number): Promise<Record<string, string | null>> {
    const { ACCOUNTS } = this.env;
    const answers = accounts.map(async (id) => [id, await ACCOUNTS.get(ACCOUNTS.idFromName(id)).restore(run, id, moment)] as const);
    return Object.fromEntries(await Promise.all(answers));
  }
}
