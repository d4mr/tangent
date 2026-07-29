/**
 * Serves Tangent's release manifests.
 *
 * A manifest is the authority for what a channel is currently shipping, so the
 * only interesting question about this Worker is how fast a BAD release can be
 * stopped. That is why the manifest lives in KV rather than as a static object
 * behind a long cache: halting is an edge-visible write, not a purge.
 *
 * Everything else here is deliberately boring. The Worker computes nothing —
 * notably NOT rollout eligibility, which the client derives from
 * hash(install_id + salt) so that widening a rollout is strictly additive and
 * no install is ever pulled back out of one. A server that decided eligibility
 * per request could hand the same machine different answers on consecutive
 * polls, and the machine would have no way to tell that from a new release.
 */

interface Env {
  /** channel name -> manifest JSON. Written by the publish step. */
  MANIFESTS: KVNamespace;
}

const CHANNELS = new Set(["stable", "beta", "dev"]);

/**
 * Short enough that a halt reaches every client within a minute, long enough
 * that a poll storm does not become a KV read per client per poll. Update
 * checks are on the order of hours, so a minute of staleness is invisible in
 * normal operation and is the entire budget in an emergency.
 */
const CACHE_SECONDS = 60;

function json(body: unknown, status: number, cacheSeconds: number): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": `public, max-age=${cacheSeconds}`,
      // The manifest is public, immutable-per-release data; there is nothing
      // to protect with CORS, and an updater may fetch from a null origin.
      "access-control-allow-origin": "*",
    },
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method !== "GET" && request.method !== "HEAD") {
      return json({ error: "method not allowed" }, 405, 0);
    }

    // /updates/<channel>.json
    const name = new URL(request.url).pathname
      .replace(/^\/+/, "")
      .replace(/^updates\//, "")
      .replace(/\.json$/, "");

    if (!CHANNELS.has(name)) {
      // Not cached: an unknown channel is a client bug or a probe, and caching
      // it would let a typo pin a 404 at the edge for the whole TTL.
      return json({ error: "unknown channel" }, 404, 0);
    }

    const stored = await env.MANIFESTS.get(name);
    if (stored === null) {
      return json({ error: "no manifest published for this channel" }, 404, 0);
    }

    // Parse before serving. A malformed manifest must fail as a server error
    // rather than reach an updater: a client that receives half-valid update
    // instructions is exactly the case worth avoiding, and 5xx makes clients
    // retry and keep their current build instead of acting on garbage.
    let manifest: unknown;
    try {
      manifest = JSON.parse(stored);
    } catch {
      return json({ error: "stored manifest is not valid JSON" }, 500, 0);
    }

    return json(manifest, 200, CACHE_SECONDS);
  },
};
