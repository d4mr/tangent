/**
 * Between Tangent and Google Safe Browsing. The browser keeps the lists and
 * asks here for two things: news about its lists, and, when the first four
 * bytes of an address's hash are on one, the full hashes that begin that way.
 * It never sends an address. This Worker takes the same v5 requests Google
 * takes, adds the key and passes them on.
 *
 * Who owns what:
 *   - Google owns the lists and every verdict. Nothing here adds one.
 *   - The Worker owns nothing. It has no storage and no logs. Cloudflare's
 *     cache holds Google's answers for minutes, by what was asked, never by
 *     who asked.
 *   - The person's Mac owns the lists it has, whether to warn, and what
 *     happens without an answer: the page opens.
 *
 * When Google doesn't answer, a search gets "nothing known" for ten seconds
 * and never from the cache. An error instead would make the browser stop
 * asking for half an hour or more. News about lists gets a 503, and the
 * browser keeps the lists it has.
 */

import { googleSafeBrowsing } from "./google";
import type { Source } from "./source";
import {
  bytesField,
  concat,
  durationField,
  fields,
  fromBase64Url,
  MalformedMessage,
  seconds,
} from "./wire";

export interface Env {
  GOOGLE_API_KEY: string;
  REQUEST_LIMIT: RateLimit;
}

/** What the tests replace. */
export interface Surroundings {
  source: Source;
  cache: Pick<Cache, "match" | "put">;
  now(): number;
}

/** Google's terms: no warning on information older than thirty minutes. */
export const LONGEST_MEMORY_S = 30 * 60;
/** How long a browser believes "nothing known" while Google doesn't answer. */
export const OUTAGE_MEMORY_S = 10;
/** News about lists: long enough to serve a crowd with one question. */
export const LISTS_MEMORY_S = 5 * 60;
/**
 * The wait for a list nobody publishes. The browser takes the shortest wait of
 * an answer, so it must be longer than any of Google's.
 */
const NO_NEWS_S = 24 * 60 * 60;
/** As base64. Room for about a thousand hashes, which is Google's own limit. */
const LONGEST_REQUEST = 8 * 1024;

const PROTOBUF = "application/x-protobuf";
const EXPIRES = "x-expires-at";

function refuse(status: number, headers: Record<string, string> = {}): Response {
  return new Response(null, { status, headers: { "cache-control": "no-store", ...headers } });
}

function answer(message: Uint8Array): Response {
  return new Response(message as Uint8Array<ArrayBuffer>, {
    headers: {
      "cache-control": "no-store",
      "content-type": PROTOBUF,
      "x-content-type-options": "nosniff",
    },
  });
}

/** Google's answer to exactly this question, from the cache or from Google. */
async function ask(
  method: "hashLists:batchGet" | "hashes:search",
  request: Uint8Array,
  memory: (answer: Uint8Array) => number,
  { source, cache, now }: Surroundings,
  ctx: Pick<ExecutionContext, "waitUntil">,
): Promise<{ message: Uint8Array; secondsLeft: number } | undefined> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", request as Uint8Array<ArrayBuffer>));
  const name = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
  // Only a name: nobody can fetch it, since every request comes to this Worker.
  const key = `https://safe.tangent.place/cache/${method}/${name}`;
  // A cache that fails is an empty one.
  const known = await cache.match(key).catch(() => undefined);
  if (known) {
    const secondsLeft = Math.floor((Number(known.headers.get(EXPIRES)) - now()) / 1000);
    if (secondsLeft > 0) return { message: new Uint8Array(await known.arrayBuffer()), secondsLeft };
  }
  const message = await source.ask(method, request);
  if (!message) return undefined;
  const secondsLeft = memory(message);
  if (secondsLeft > 0) {
    ctx.waitUntil(
      cache.put(key, new Response(message as Uint8Array<ArrayBuffer>, {
        headers: {
          "cache-control": `public, max-age=${secondsLeft}`,
          [EXPIRES]: String(now() + secondsLeft * 1000),
        },
      })).catch(() => {}),
    );
  }
  return { message, secondsLeft };
}

/** BatchGetHashListsResponse, one HashList for each name and in their order. */
async function lists(request: Uint8Array, around: Surroundings, ctx: Pick<ExecutionContext, "waitUntil">): Promise<Response> {
  const names: string[] = [];
  const versions: Uint8Array[] = [];
  for (const { number, value, raw } of fields(request)) {
    if (number === 1 && value instanceof Uint8Array) names.push(new TextDecoder().decode(value));
    else if (number === 2 && value instanceof Uint8Array) versions.push(raw);
    else return refuse(400);
  }
  if (names.length === 0 || new Set(names).size !== names.length || !names.every((name) => /^[a-z]{1,16}-\d{1,2}b$/.test(name))) {
    return refuse(400);
  }

  const text = new TextEncoder();
  const published = names.filter((name) => around.source.lists.has(name));
  const found = new Map<string, Uint8Array>();
  if (published.length > 0) {
    const forwarded = concat([...published.map((name) => bytesField(1, text.encode(name))), ...versions]);
    const google = await ask("hashLists:batchGet", forwarded, () => LISTS_MEMORY_S, around, ctx);
    if (!google) return refuse(503, { "retry-after": "1800" });
    for (const list of fields(google.message)) {
      if (list.number !== 1 || !(list.value instanceof Uint8Array)) continue;
      for (const { number, value } of fields(list.value)) {
        if (number === 1 && value instanceof Uint8Array) {
          found.set(new TextDecoder().decode(value), list.raw);
          break;
        }
      }
    }
  }

  const parts: Uint8Array[] = [];
  for (const name of names) {
    const list = found.get(name);
    if (list) {
      parts.push(list);
    } else if (around.source.lists.has(name)) {
      return refuse(503, { "retry-after": "1800" });
    } else {
      // The browser wants every list it asked for. An empty one says "no news".
      parts.push(bytesField(1, concat([bytesField(1, text.encode(name)), durationField(6, NO_NEWS_S)])));
    }
  }
  return answer(concat(parts));
}

/** SearchHashesResponse. */
async function search(request: Uint8Array, around: Surroundings, ctx: Pick<ExecutionContext, "waitUntil">): Promise<Response> {
  const prefixes = new Map<string, Uint8Array>();
  for (const { number, value, raw } of fields(request)) {
    if (number !== 1 || !(value instanceof Uint8Array) || value.length !== 4) return refuse(400);
    prefixes.set(value.join(), raw);
  }
  if (prefixes.size === 0) return refuse(400);

  // Sorted, so that the same question is the same question for everyone.
  const forwarded = concat([...prefixes.keys()].sort().map((prefix) => prefixes.get(prefix)!));
  const google = await ask("hashes:search", forwarded, (message) => {
    for (const { number, value } of fields(message)) {
      if (number === 2 && value instanceof Uint8Array) return Math.min(seconds(value), LONGEST_MEMORY_S);
    }
    return 0;
  }, around, ctx);
  if (!google) return answer(durationField(2, OUTAGE_MEMORY_S));

  // Everything Google said, but only for as long as it still holds.
  const said = [...fields(google.message)].filter(({ number }) => number !== 2).map(({ raw }) => raw);
  return answer(concat([...said, durationField(2, google.secondsLeft)]));
}

export async function handleRequest(
  request: Request,
  env: Env,
  ctx: Pick<ExecutionContext, "waitUntil">,
  around: Surroundings,
): Promise<Response> {
  const url = new URL(request.url);
  const handle = { "/v5/hashLists:batchGet": lists, "/v5/hashes:search": search }[url.pathname];
  if (!handle) return refuse(404);
  if (request.method !== "GET") return refuse(405, { allow: "GET" });

  // Counted by Cloudflare, stored nowhere here.
  const { success } = await env.REQUEST_LIMIT.limit({ key: request.headers.get("cf-connecting-ip") ?? "unknown" });
  if (!success) return refuse(429, { "retry-after": "60" });

  const encoded = url.searchParams.get("$req");
  if (!encoded || encoded.length > LONGEST_REQUEST || url.searchParams.get("$ct") !== PROTOBUF) return refuse(400);
  const message = fromBase64Url(encoded);
  if (!message) return refuse(400);
  try {
    return await handle(message, around, ctx);
  } catch (error) {
    if (error instanceof MalformedMessage) return refuse(400);
    throw error;
  }
}

export default {
  fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    return handleRequest(request, env, ctx, {
      source: googleSafeBrowsing(env.GOOGLE_API_KEY),
      cache: caches.default,
      now: Date.now,
    });
  },
} satisfies ExportedHandler<Env>;
