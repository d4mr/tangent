import type { Column, Stats, Summary, Totals } from "../src/summary.ts";

export interface View { search: string; sort: Column; order: "asc" | "desc" }
export interface List { totals: Totals; matching: number; accounts: Summary[]; storeLimitBytes: number; now: number }
/** `hours` and `devices` are missing while only the list is known. */
export type Shown = Summary & Partial<Pick<Stats, "devices" | "hours">> & { storeLimitBytes: number; now: number };
export interface Added { indexed: number; empty: number; failed: number }

export class Problem extends Error {
  gone: boolean;
  constructor(message: string, gone = false) {
    super(message);
    this.gone = gone;
  }
}

async function ask<T>(path: string, init: RequestInit = {}): Promise<T> {
  // Once the session with Access is over, it answers with its sign-in page.
  const headers = { "x-requested-with": "XMLHttpRequest", ...(init.headers as Record<string, string>) };
  const response = await fetch(path, { redirect: "manual", ...init, headers }).catch(() => { throw new Problem("The server can't be reached."); });
  if (response.type === "opaqueredirect" || response.status === 401 || response.status === 403)
    throw new Problem("Your session has ended. Reload the page to sign in again.");
  const body = await response.json().catch(() => null);
  if (!response.ok || !body) throw new Problem(body?.message ?? "Something went wrong.", response.status === 404);
  return body;
}

export const getList = ({ search, sort, order }: View, offset: number) =>
  ask<List>(`/api/accounts?${new URLSearchParams({ search, sort, order, offset: String(offset) })}`);
export const getAccount = (id: string) => ask<Stats & { now: number }>(`/api/accounts/${encodeURIComponent(id)}`);
export const addAccounts = (ids: string[]) =>
  ask<Added>("/api/backfill", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ids }) });
