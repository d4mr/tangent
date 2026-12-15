// Emailed codes, and counting attempts.
import { randomInt } from "node:crypto";
import { HOUR, MINUTE } from "./db.ts";
import { same, type Secrets } from "./secrets.ts";

/** What a code can be used for. `sign-in` is sent by signing in. The others are asked for with `POST /v1/codes`. */
export type Purpose = "sign-up" | "new-address" | "recover" | "account" | "sign-in";

/** Who tries a code. Each of them has five wrong tries, so that a stranger can't use up those of the owner's devices. */
export type Guesser = "known" | "stranger";

interface Code { mac: string; until: number; wrong: Record<Guesser, number>; usedBy: string | null }
export type Codes = Partial<Record<Purpose, Code>>;

const TRIES = 5;
export const CODE_LASTS = 10 * MINUTE;

const mac = (secrets: Secrets, scope: string, purpose: Purpose, digits: string) => secrets.mac("codes", scope, purpose, digits);

/** Makes a new code, which replaces an earlier one for the same purpose. `scope` is the account or address it belongs to. */
export function newCode(codes: Codes, secrets: Secrets, scope: string, purpose: Purpose, now: number): string {
  const digits = String(randomInt(1_000_000)).padStart(6, "0");
  codes[purpose] = { mac: mac(secrets, scope, purpose, digits), until: now + CODE_LASTS, wrong: { known: 0, stranger: 0 }, usedBy: null };
  return digits;
}

/**
 * Uses up a code that is in any of these places. It works once, but with a `user`, that one can repeat a call that was interrupted. The
 * caller must store the codes either way, because a wrong try counts for each code it could have been.
 */
export function useCode(
  places: Codes[], secrets: Secrets, scope: string, purpose: Purpose, digits: string, by: Guesser, now: number, user?: string,
): boolean {
  const usable = places
    .flatMap((codes) => codes[purpose] ?? [])
    .filter(({ until, wrong, usedBy }) => until > now && wrong[by] < TRIES && (usedBy === null || usedBy === user));
  const right = usable.find((code) => same(code.mac, mac(secrets, scope, purpose, digits)));
  if (right) right.usedBy = user ?? "";
  else for (const code of usable) code.wrong[by] += 1;
  return right !== undefined;
}

/** How often something happened in the hour that began at `since`. */
export interface Count { since: number; n: number }
export const NONE: Count = { since: 0, n: 0 };

export const countOne = (count: Count, now: number): Count =>
  count.since + HOUR > now ? { since: count.since, n: count.n + 1 } : { since: now, n: 1 };

/** Seconds until another attempt is allowed, or 0. */
export const waitFor = (count: Count, limit: number, now: number): number =>
  count.n >= limit && count.since + HOUR > now ? Math.ceil((count.since + HOUR - now) / 1000) : 0;
