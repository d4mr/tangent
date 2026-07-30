/**
 * Serves Tangent's release manifests.
 *
 * A manifest is the authority for what a channel is currently shipping, so the
 * A halt must be an edge-visible write rather than a static-object purge, but
 * Workers KV is eventually consistent: global visibility can take 60 seconds
 * or more and has no strict upper bound. This Worker adds no HTTP cache window;
 * a stronger emergency-stop guarantee requires a strongly consistent serving
 * authority, not a promise on top of KV.
 *
 * Everything else here is deliberately boring. The Worker computes nothing —
 * notably NOT rollout eligibility, which the client derives from
 * hash(install_id + salt) so that widening a rollout is strictly additive and
 * no install is ever pulled back out of one. A server that decided eligibility
 * per request could hand the same machine different answers on consecutive
 * polls, and the machine would have no way to tell that from a new release.
 */

import manifestSchema from "../../manifest.schema.json";
import { validateSchema } from "../../manifest-schema-validator.mjs";

interface Env {
  /** channel name -> manifest JSON. Written by the external publication step. */
  MANIFESTS: KVNamespace;
}

const CHANNELS = new Set(["stable", "beta", "dev"]);

function json(body: unknown, status: number): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      // The manifest is public, immutable-per-release data; there is nothing
      // to protect with CORS, and an updater may fetch from a null origin.
      "access-control-allow-origin": "*",
    },
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method !== "GET" && request.method !== "HEAD") {
      return json({ error: "method not allowed" }, 405);
    }

    // /updates/<channel>.json
    const name = new URL(request.url).pathname
      .replace(/^\/+/, "")
      .replace(/^updates\//, "")
      .replace(/\.json$/, "");

    if (!CHANNELS.has(name)) {
      // Not cached: an unknown channel is a client bug or a probe, and caching
      // it would let a typo pin a 404 at the edge for the whole TTL.
      return json({ error: "unknown channel" }, 404);
    }

    const stored = await env.MANIFESTS.get(name);
    if (stored === null) {
      return json({ error: "no manifest published for this channel" }, 404);
    }

    // Parse before serving. A malformed manifest must fail as a server error
    // rather than reach an updater: a client that receives half-valid update
    // instructions is exactly the case worth avoiding, and 5xx makes clients
    // retry and keep their current build instead of acting on garbage.
    let manifest: unknown;
    try {
      manifest = JSON.parse(stored);
    } catch {
      return json({ error: "stored manifest is not valid JSON" }, 500);
    }

    if (validateSchema(manifest, manifestSchema).length !== 0) {
      return json({ error: "stored manifest violates the release schema" }, 500);
    }

    if (
      typeof manifest !== "object" ||
      manifest === null ||
      !("channel" in manifest) ||
      manifest.channel !== name
    ) {
      return json({
        error: "stored manifest channel does not match requested channel",
      }, 500);
    }

    return json(manifest, 200);
  },
};
