import type { Method, Source } from "./source";
import { toBase64Url } from "./wire";

const ORIGIN = "https://safebrowsing.googleapis.com/v5";

/** A page waits for a search, at most five seconds. Nobody waits for a list. */
const PATIENCE_MS: Record<Method, number> = {
  "hashes:search": 3_000,
  "hashLists:batchGet": 25_000,
};

/**
 * Google's Safe Browsing API, free for non-commercial use.
 * https://developers.google.com/safe-browsing/reference
 */
export function googleSafeBrowsing(key: string, get: typeof fetch = fetch): Source {
  return {
    // The public lists the browser uses. Its other four are Google Chrome's:
    // bad downloads, bad extensions, billing tricks and known login pages.
    lists: new Set(["se-4b", "mw-4b", "uws-4b"]),
    async ask(method, request) {
      const query = `$req=${toBase64Url(request)}&$ct=application/x-protobuf`;
      try {
        // Nothing of the sender's request goes along but what was asked. The
        // key is a header, because addresses end up in logs.
        const answer = await get(`${ORIGIN}/${method}?${query}`, {
          headers: { "X-Goog-Api-Key": key },
          signal: AbortSignal.timeout(PATIENCE_MS[method]),
        });
        if (answer.status !== 200) {
          await answer.body?.cancel();
          return undefined;
        }
        return new Uint8Array(await answer.arrayBuffer());
      } catch {
        return undefined;
      }
    },
  };
}
