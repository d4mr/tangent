/**
 * Serves Tangent's Sparkle appcasts and channel records from R2.
 *
 * Authority: the channel record channels/<channel>/<arch>.json in the PRIVATE
 * control bucket (binding CONTROL). This Worker is a read-only projection of
 * it; it holds no pointer of its own (the old KV pointer is gone) and computes
 * nothing. R2 is strongly consistent at origin, so a conditional write by the
 * publisher is visible to the next request. Responses are no-store and
 * no-transform: the CDN must neither cache the pointer nor rewrite the
 * signed feed bytes.
 *
 *   GET /macos/<channel>/<arch>/appcast.xml  exact signed XML the record names
 *   GET /macos/<channel>/<arch>/release.json the record itself (website reads it)
 *
 * Anything malformed fails closed with 5xx so Sparkle keeps the current build
 * instead of acting on half-valid data.
 */

import recordSchema from "../../manifest.schema.json";
import {
  isArch,
  isChannel,
  recordKey,
  sha256Hex,
  validateChannelRecord,
  type ChannelRecord,
} from "../../channel-record.mjs";

export interface Env {
  /** Private control bucket. Written only by release/publisher.mjs. */
  CONTROL: R2Bucket;
}

const BASE_HEADERS = {
  "cache-control": "no-store, no-transform",
  "access-control-allow-origin": "*",
  "x-content-type-options": "nosniff",
};

function json(
  body: unknown,
  status: number,
  head: boolean,
  extra: Record<string, string> = {},
): Response {
  return new Response(head ? null : JSON.stringify(body), {
    status,
    headers: { ...BASE_HEADERS, "content-type": "application/json; charset=utf-8", ...extra },
  });
}

const ROUTE = /^\/macos\/([a-z]+)\/([a-z0-9_]+)\/(appcast\.xml|release\.json)$/;

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const head = request.method === "HEAD";
    if (request.method !== "GET" && !head) {
      return json({ error: "method not allowed" }, 405, head, { allow: "GET, HEAD" });
    }
    const match = ROUTE.exec(new URL(request.url).pathname);
    if (match === null || !isChannel(match[1]) || !isArch(match[2])) {
      return json({ error: "unknown feed" }, 404, head);
    }
    const [, channel, arch, resource] = match;

    const stored = await env.CONTROL.get(recordKey(channel, arch));
    if (stored === null) {
      return json({ error: "channel not bootstrapped" }, 404, head);
    }
    let record: ChannelRecord;
    try {
      record = JSON.parse(await stored.text()) as ChannelRecord;
    } catch {
      return json({ error: "stored channel record is not valid JSON" }, 500, head);
    }
    if (validateChannelRecord(record, recordSchema).length !== 0) {
      return json({ error: "stored channel record violates release policy" }, 500, head);
    }
    if (record.channel !== channel || record.arch !== arch) {
      return json({ error: "stored channel record names another feed" }, 500, head);
    }
    const revision = { "x-tangent-channel-revision": String(record.revision) };

    if (resource === "release.json") return json(record, 200, head, revision);

    const feed = await env.CONTROL.get(record.feed.key);
    if (feed === null) {
      return json({ error: "channel record references a missing feed" }, 500, head);
    }
    const bytes = new Uint8Array(await feed.arrayBuffer());
    if (bytes.byteLength !== record.feed.length || (await sha256Hex(bytes)) !== record.feed.sha256) {
      return json({ error: "stored feed does not match the channel record" }, 500, head);
    }
    return new Response(head ? null : bytes, {
      status: 200,
      headers: {
        ...BASE_HEADERS,
        ...revision,
        "content-type": "application/xml; charset=utf-8",
        "content-length": String(bytes.byteLength),
        "x-tangent-feed-sha256": record.feed.sha256,
      },
    });
  },
};
