// The dashboard for whoever runs the server. It's a Worker of its own, so that the server that apps talk to has none of this. It reads the rows that the
// accounts write about themselves (summaries.ts), and asks an account directly for more.
import type { AccountObject } from "../account-object.ts";
import { MIB } from "../db.ts";
import { readBody, respond } from "../http.ts";
import { report } from "../report.ts";
import { COLUMNS, listSummaries, type Query } from "../summaries.ts";
import { Refusal, badRequest, bytes, whole, type Reply } from "../wire.ts";
import { closed, type AccessEnv, type Check } from "./access.ts";
import page from "virtual:admin-page";

export interface AdminEnv extends AccessEnv {
  ADMIN_DB: D1Database;
  /** The accounts of the server itself. */
  ACCOUNTS: DurableObjectNamespace<AccountObject>;
  STORE_LIMIT_MB: number;
}

const PAGE = 200;
/** How many accounts one call of `backfill` can take. */
const AT_ONCE = 200;

const HEADERS = {
  "cache-control": "no-store", "x-content-type-options": "nosniff", "x-frame-options": "DENY", "referrer-policy": "no-referrer",
  "cross-origin-resource-policy": "same-origin",
};
const policy = (nonce: string) =>
  `default-src 'none'; script-src 'nonce-${nonce}'; style-src 'nonce-${nonce}'; connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;

function html(): Response {
  const nonce = crypto.randomUUID();
  return new Response(page.replaceAll("%NONCE%", nonce), {
    headers: { "content-type": "text/html; charset=utf-8", "content-security-policy": policy(nonce) },
  });
}

function query(params: URLSearchParams): Query {
  const search = (params.get("search") ?? "").trim();
  const sort = params.get("sort") ?? "active";
  const order = params.get("order") ?? "desc";
  if (search.length > 254) throw badRequest("search is too long.");
  if (!Object.hasOwn(COLUMNS, sort)) throw badRequest(`sort must be one of ${Object.keys(COLUMNS).join(", ")}.`);
  if (order !== "asc" && order !== "desc") throw badRequest("order must be asc or desc.");
  const offset = whole(Number(params.get("offset") ?? 0), 0, Number.MAX_SAFE_INTEGER, "offset");
  return { search, sort: sort as Query["sort"], descending: order === "desc", limit: PAGE, offset };
}

async function list(env: AdminEnv, params: URLSearchParams): Promise<Reply> {
  const now = Date.now();
  const storeLimitBytes = env.STORE_LIMIT_MB * MIB;
  return { status: 200, body: { ...(await listSummaries(env.ADMIN_DB, query(params), storeLimitBytes, now)), storeLimitBytes, now } };
}

async function detail(env: AdminEnv, id: string): Promise<Reply> {
  const account = bytes(id, 16, "The account ID");
  const stats = await env.ACCOUNTS.get(env.ACCOUNTS.idFromName(account)).stats(account);
  if (!stats) throw new Refusal(404, "no_account", "This account doesn't exist any more.");
  return { status: 200, body: { ...stats, now: Date.now() } };
}

/** Has accounts write their rows. Cloudflare's list of objects has only their own IDs, and not those of the accounts. */
async function backfill(env: AdminEnv, request: Request): Promise<Reply> {
  // Another website can't send this type without asking first, and nothing here says yes.
  if (!/^application\/json\b/i.test(request.headers.get("content-type") ?? "")) throw badRequest("The body must be JSON.", 415);
  const { ids } = await readBody(request);
  if (!Array.isArray(ids) || ids.length > AT_ONCE || !ids.every((id) => typeof id === "string" && /^[0-9a-f]{64}$/.test(id)))
    throw badRequest(`ids must be a list of up to ${AT_ONCE} Durable Object IDs, each with 64 hexadecimal digits.`);
  const count = { indexed: 0, empty: 0, failed: 0 };
  await Promise.all([...new Set(ids as string[])].map(async (id) => {
    try {
      const there = await env.ACCOUNTS.get(env.ACCOUNTS.idFromString(id)).syncIndex();
      count[there ? "indexed" : "empty"] += 1;
    } catch (error) {
      report("indexing an account", error);
      count.failed += 1;
    }
  }));
  return { status: 200, body: count };
}

async function route(request: Request, env: AdminEnv): Promise<Response> {
  const { pathname, searchParams } = new URL(request.url);
  const call = `${request.method} ${pathname}`;
  const [, id] = /^GET \/api\/accounts\/([\w-]+)$/.exec(call) ?? [];
  if (call === "GET /") return html();
  if (call === "GET /api/accounts") return respond(await list(env, searchParams));
  if (id) return respond(await detail(env, id));
  if (call === "POST /api/backfill") return respond(await backfill(env, request));
  throw badRequest("There is no such page.", 404);
}

/** Nothing is answered before `check` allowed it. Tests can pass their own. */
export function dashboard(check: Check) {
  const checked = closed(check, (error) => report("checking who it is", error));
  return {
    async fetch(request, env) {
      let response: Response;
      try {
        await checked(request, env);
        response = await route(request, env);
      } catch (error) {
        if (!(error instanceof Refusal)) report("the dashboard", error);
        response = respond(error instanceof Refusal ? error.reply : { status: 503, body: { error: "unavailable", message: "Something went wrong. Try again." } });
      }
      for (const [name, value] of Object.entries(HEADERS)) response.headers.set(name, value);
      return response;
    },
  } satisfies ExportedHandler<AdminEnv>;
}
