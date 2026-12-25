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
 *
 * Each answer for a known feed is also counted in an Analytics Engine dataset
 * (binding CHECKS), so we can see how many copies are in use, and each check
 * by Tangent's updater is sent to PostHog as an `update_check` event when
 * POSTHOG_API_KEY is set. Both are observations only: they happen after the
 * answer is decided, and a missing binding or a failed write never changes
 * that answer. See "Counting update checks" in release/APPCAST.md.
 */

import recordSchema from "../../manifest.schema.json";
import {
  DELTAS_HEADER,
  MAX_DELTAS,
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
  /** One row per answered request for a known feed. */
  CHECKS?: AnalyticsEngineDataset;
  /** Secret that keys the copy token. Without it rows carry no token. */
  CHECK_TOKEN_KEY?: string;
  /** PostHog project key. Without it nothing is sent to PostHog. */
  POSTHOG_API_KEY?: string;
  /** PostHog ingestion host. Defaults to the US cloud. */
  POSTHOG_HOST?: string;
}

/** The part of ExecutionContext the Worker uses. */
interface Background {
  waitUntil(work: Promise<unknown>): void;
}

const BASE_HEADERS = {
  "cache-control": "no-store, no-transform",
  "access-control-allow-origin": "*",
  "x-content-type-options": "nosniff",
  // The publisher reads this before it writes a record with deltas.
  [DELTAS_HEADER]: String(MAX_DELTAS),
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

/** Sparkle's own client name: "<app name>/<display version> Sparkle/<version>". */
const SPARKLE_CLIENT = /^(Tangent|Tangent Nightly)\/(\S+) Sparkle\/(\S+)$/;
const VERSION = /^[0-9][0-9A-Za-z.+-]{0,31}$/;

/** What the Worker learned while answering, for the count only. */
interface Offer {
  revision: number;
  build: string;
}

function hex(bytes: ArrayBuffer): string {
  return [...new Uint8Array(bytes)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The header in which a copy sends its install ID (docs/releases.md). */
const INSTALL_HEADER = "x-tangent-install";
/** A random version 4 UUID in lower case, as IsInstallId() in the browser. */
const INSTALL_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/**
 * The token under which a copy is counted: a keyed hash of the install ID it
 * sent. Hashing keeps the dataset from holding the very value that sits in
 * the copy's preferences. Nothing about the caller's address goes in.
 */
async function copyToken(key: string, installId: string): Promise<string> {
  const material = new TextEncoder();
  const hmac = await crypto.subtle.importKey(
    "raw",
    material.encode(key),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const digest = await crypto.subtle.sign("HMAC", hmac, material.encode(`install\n${installId}`));
  return hex(digest).slice(0, 16);
}

async function count(
  request: Request,
  env: Env,
  background: Background | undefined,
  channel: string,
  arch: string,
  resource: string,
  status: number,
  offer: Offer | undefined,
): Promise<void> {
  if (env.CHECKS === undefined && !env.POSTHOG_API_KEY) return;
  const agent = request.headers.get("user-agent") ?? "";
  const sparkle = SPARKLE_CLIENT.exec(agent);
  const version = (text: string) => (VERSION.test(text) ? text : "?");
  let token = "";
  const installId = request.headers.get(INSTALL_HEADER) ?? "";
  if (sparkle !== null && INSTALL_ID.test(installId) && env.CHECK_TOKEN_KEY) {
    token = await copyToken(env.CHECK_TOKEN_KEY, installId);
  }
  // PostHog gets only what counts copies: a check by Tangent's updater that
  // sent an install ID. The event is sent from here, so PostHog never sees
  // the caller's address, and it makes no person profile.
  if (env.POSTHOG_API_KEY && sparkle !== null && token !== "" && resource === "appcast.xml") {
    const host = (env.POSTHOG_HOST || "https://us.i.posthog.com").replace(/\/$/, "");
    const sent = fetch(`${host}/capture/`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        api_key: env.POSTHOG_API_KEY,
        event: "update_check",
        distinct_id: token,
        properties: {
          $lib: "tangent-updates",
          $process_person_profile: false,
          $geoip_disable: true,
          channel,
          arch,
          app: sparkle[1],
          app_version: version(sparkle[2]),
          sparkle_version: version(sparkle[3]),
          offered_build: offer?.build ?? "",
          status,
          method: request.method,
          revision: offer?.revision ?? 0,
        },
      }),
    }).then(
      () => undefined,
      () => undefined,
    );
    background?.waitUntil(sent);
  }
  env.CHECKS?.writeDataPoint({
    indexes: [`${channel}/${arch}`],
    blobs: [
      channel,
      arch,
      resource,
      request.method,
      String(status),
      sparkle === null ? "other" : sparkle[1],
      sparkle === null ? "" : version(sparkle[2]),
      sparkle === null ? "" : version(sparkle[3]),
      offer?.build ?? "",
      token,
    ],
    doubles: [offer?.revision ?? 0],
  });
}

async function answer(
  env: Env,
  channel: string,
  arch: string,
  resource: string,
  head: boolean,
  seen: (offer: Offer) => void,
): Promise<Response> {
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
  seen({
    revision: record.revision,
    build: record.release === undefined ? "" : String(record.release.build),
  });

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
}

export default {
  async fetch(request: Request, env: Env, background?: Background): Promise<Response> {
    const head = request.method === "HEAD";
    if (request.method !== "GET" && !head) {
      return json({ error: "method not allowed" }, 405, head, { allow: "GET, HEAD" });
    }
    const match = ROUTE.exec(new URL(request.url).pathname);
    if (match === null || !isChannel(match[1]) || !isArch(match[2])) {
      return json({ error: "unknown feed" }, 404, head);
    }
    const [, channel, arch, resource] = match;
    let offer: Offer | undefined;
    const response = await answer(env, channel, arch, resource, head, (found) => (offer = found));
    try {
      await count(request, env, background, channel, arch, resource, response.status, offer);
    } catch {
      // The count is never a reason to withhold the feed.
    }
    return response;
  },
};
