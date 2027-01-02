#!/usr/bin/env node
/**
 * The ONLY writer of Tangent channel records (release/APPCAST.md).
 *
 * Every mutation goes: read record + ETag -> validate -> create-only upload of
 * immutable bytes -> external verification -> create-only history entry ->
 * conditional write of the record against the ETag read -> consumer check.
 * A stale writer stops; an ambiguous write is resolved by reading back, never
 * by blind retry. Nothing here holds Apple or Sparkle private keys: it receives
 * already-signed bytes and verifies them with the channel's PUBLIC key.
 *
 * Stores implement:
 *   get(key)                         -> { bytes, etag } | null
 *   putIfAbsent(key, bytes, meta)    -> { created: boolean }
 *   putIfMatch(key, bytes, etag, meta) -> { ok: boolean }
 */

import { createHash, createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, join } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

import {
  DELTAS_HEADER,
  appcastUrl,
  artifactKey,
  checkAppcast,
  deltaKey,
  feedKey,
  historyKey,
  isArch,
  isChannel,
  recordKey,
  releaseJsonUrl,
  sha256Hex,
  validateChannelRecord,
} from "./channel-record.mjs";

export const RECORD_SCHEMA = JSON.parse(
  readFileSync(new URL("./manifest.schema.json", import.meta.url), "utf8"),
);

export class PublishError extends Error {}

const DMG_META = {
  contentType: "application/x-apple-diskimage",
  cacheControl: "public, max-age=31536000, immutable",
};
const DELTA_META = { ...DMG_META, contentType: "application/octet-stream" };
const XML_META = { contentType: "application/xml; charset=utf-8", cacheControl: "no-store" };
const JSON_META = { contentType: "application/json; charset=utf-8", cacheControl: "no-store" };

const encode = (text) => new TextEncoder().encode(text);
const decode = (bytes) => new TextDecoder().decode(bytes);
const sameBytes = (a, b) =>
  a.byteLength === b.byteLength && a.every((value, index) => value === b[index]);

function requireFeed(channel, arch) {
  if (!isChannel(channel)) throw new PublishError(`unknown channel ${channel}`);
  if (!isArch(arch)) throw new PublishError(`unknown arch ${arch}`);
}

function fail(what, problems) {
  if (problems.length !== 0) {
    throw new PublishError(`${what}:\n  - ${problems.join("\n  - ")}`);
  }
}

/** Read and validate the authoritative record. A bad record is never overwritten. */
export async function readRecord(control, channel, arch) {
  const stored = await control.get(recordKey(channel, arch));
  if (stored === null) return null;
  let record;
  try {
    record = JSON.parse(decode(stored.bytes));
  } catch {
    throw new PublishError("stored channel record is not JSON; refusing to touch it");
  }
  fail(
    "stored channel record is invalid; refusing to advance",
    validateChannelRecord(record, RECORD_SCHEMA),
  );
  if (record.channel !== channel || record.arch !== arch) {
    throw new PublishError("stored channel record names another feed");
  }
  return { record, etag: stored.etag, bytes: stored.bytes };
}

/** Create-only upload. An identical existing object is a completed retry. */
async function createOnce(store, key, bytes, meta) {
  let result;
  try {
    result = await store.putIfAbsent(key, bytes, meta);
  } catch (error) {
    const existing = await store.get(key);
    if (existing !== null && sameBytes(existing.bytes, bytes)) return;
    throw new PublishError(`ambiguous upload of ${key}: ${error.message}; nothing advanced`);
  }
  if (result.created) return;
  const existing = await store.get(key);
  if (existing === null || !sameBytes(existing.bytes, bytes)) {
    throw new PublishError(`immutable object ${key} already exists with different bytes`);
  }
}

export async function verifyEd25519(bytes, signatureB64, publicKeyB64) {
  const raw = Uint8Array.from(atob(publicKeyB64), (c) => c.charCodeAt(0));
  if (raw.byteLength !== 32) throw new PublishError("Ed25519 public key must be 32 bytes, base64");
  const key = await crypto.subtle.importKey("raw", raw, { name: "Ed25519" }, false, ["verify"]);
  const signature = Uint8Array.from(atob(signatureB64), (c) => c.charCodeAt(0));
  return crypto.subtle.verify({ name: "Ed25519" }, key, signature, bytes);
}

/** `artifact` is a release's disk image or one of its deltas. */
export async function verifyArtifactBytes(bytes, artifact, publicKeyB64, where) {
  const problems = [];
  if (bytes.byteLength !== artifact.length) problems.push(`${where}: length differs`);
  if ((await sha256Hex(bytes)) !== artifact.sha256) problems.push(`${where}: SHA-256 differs`);
  if (!(await verifyEd25519(bytes, artifact.ed_signature, publicKeyB64))) {
    problems.push(`${where}: Sparkle EdDSA signature does not verify with this channel's key`);
  }
  fail("artifact verification failed", problems);
}

/** GET the public delivery URL independently and check bytes, signature and ranges. */
async function verifyDelivered(fetchImpl, artifact, publicKeyB64) {
  const url = artifact.url;
  const response = await fetchImpl(url);
  if (response.status !== 200) throw new PublishError(`GET ${url} returned ${response.status}`);
  await verifyArtifactBytes(new Uint8Array(await response.arrayBuffer()), artifact, publicKeyB64, url);
  const range = await fetchImpl(url, { headers: { range: "bytes=0-0" } });
  if (range.status !== 206) throw new PublishError(`${url} does not honour range requests`);
}

function nextRecord(previous, now, fields) {
  return {
    schema_version: 1,
    channel: fields.channel,
    arch: fields.arch,
    revision: previous === null ? 1 : previous.revision + 1,
    updated_at: now().toISOString(),
    state: fields.state,
    highest_issued_build: fields.highest,
    feed: fields.feed,
    ...(fields.release === undefined ? {} : { release: fields.release }),
    ...(fields.halt === undefined ? {} : { halt: fields.halt }),
  };
}

async function feedRef(channel, arch, feedBytes) {
  const sha256 = await sha256Hex(feedBytes);
  return { key: feedKey(channel, arch, sha256), sha256, length: feedBytes.byteLength };
}

async function checkCandidate(record, feedBytes, edPublicKey) {
  fail("candidate channel record is invalid", validateChannelRecord(record, RECORD_SCHEMA));
  fail("signed appcast does not match the candidate record", checkAppcast(feedBytes, record));
  // Sparkle 2.11 common_cli/Signing.swift signs every byte preceding
  // this ASCII trailer, including the trailing newline in the XML.
  const trailer =
    /<!-- sparkle-signatures:\nedSignature: ([A-Za-z0-9+/]{86}==)\nlength: ([0-9]+)\n-->\n$/.exec(
      new TextDecoder().decode(feedBytes.subarray(-256)),
    );
  if (
    !trailer ||
    Number(trailer[2]) + trailer[0].length !== feedBytes.length ||
    !edPublicKey ||
    !(await verifyEd25519(feedBytes.subarray(0, Number(trailer[2])), trailer[1], edPublicKey))
  ) {
    throw new PublishError("Sparkle feed signature or signed byte length is invalid");
  }
}

/**
 * A Worker from before deltas refuses a record that has them, and then no copy
 * gets a feed. Ask the one that is live before writing anything.
 */
async function requireDeltaSupport(fetchImpl, channel, arch, count) {
  const response = await fetchImpl(releaseJsonUrl(channel, arch));
  await response.body?.cancel();
  if (!(Number(response.headers.get(DELTAS_HEADER)) >= count)) {
    throw new PublishError(
      `the deployed Worker does not serve records with ${count} delta(s). Deploy release/worker first, ` +
        "or prepare and sign the feed again without --deltas",
    );
  }
}

/** The single gateway that moves the pointer. */
async function advance(control, current, record) {
  const key = recordKey(record.channel, record.arch);
  const bytes = encode(`${JSON.stringify(record, null, 2)}\n`);
  await createOnce(
    control,
    historyKey(record.channel, record.arch, record.revision, await sha256Hex(bytes)),
    bytes,
    JSON_META,
  );
  let outcome;
  try {
    outcome =
      current === null
        ? { ok: (await control.putIfAbsent(key, bytes, JSON_META)).created }
        : await control.putIfMatch(key, bytes, current.etag, JSON_META);
  } catch (error) {
    const now = await control.get(key);
    if (now !== null && sameBytes(now.bytes, bytes)) return;
    throw new PublishError(
      `ambiguous record write (${error.message}); the record is ${now === null ? "absent" : "not ours"}. Re-read before retrying`,
    );
  }
  if (outcome.ok) return;
  const now = await control.get(key);
  if (now !== null && sameBytes(now.bytes, bytes)) return;
  throw new PublishError(
    `stale writer: ${key} changed since revision ${current === null ? "(none)" : current.record.revision} was read. Stopping`,
  );
}

/** After advancing, prove consumers see exactly what was published. */
async function verifyConsumers(fetchImpl, record, feedBytes) {
  const feed = await fetchImpl(appcastUrl(record.channel, record.arch));
  const served = new Uint8Array(await feed.arrayBuffer());
  if (feed.status !== 200 || !sameBytes(served, feedBytes)) {
    throw new PublishError(
      `record revision ${record.revision} WAS written, but the appcast does not serve the exact signed bytes`,
    );
  }
  const json = await fetchImpl(releaseJsonUrl(record.channel, record.arch));
  const seen = json.status === 200 ? await json.json() : null;
  if (JSON.stringify(seen) !== JSON.stringify(record)) {
    throw new PublishError(
      `record revision ${record.revision} WAS written, but release.json did not match at revision ${seen?.revision}`,
    );
  }
}

/**
 * Operator-approved, one-time creation of an empty channel. Never runs over an
 * existing (even malformed) record: a 404 elsewhere must not reset history.
 */
export async function bootstrapChannel({
  control,
  channel,
  arch,
  feedBytes,
  edPublicKey,
  highestIssuedBuild,
  confirmEmptyHistory,
  fetchImpl = fetch,
  now = () => new Date(),
}) {
  requireFeed(channel, arch);
  if (confirmEmptyHistory !== true) {
    throw new PublishError(
      "bootstrap needs explicit operator confirmation after checking tags and history",
    );
  }
  if (!Number.isSafeInteger(highestIssuedBuild) || highestIssuedBuild < 0) {
    throw new PublishError("bootstrap needs the highest build ever issued on this channel (0 if none)");
  }
  if ((await control.get(recordKey(channel, arch))) !== null) {
    throw new PublishError(
      `${recordKey(channel, arch)} already exists; bootstrap never resets a channel`,
    );
  }
  const record = nextRecord(null, now, {
    channel,
    arch,
    state: "empty",
    highest: highestIssuedBuild,
    feed: await feedRef(channel, arch, feedBytes),
  });
  await checkCandidate(record, feedBytes, edPublicKey);
  await createOnce(control, record.feed.key, feedBytes, XML_META);
  await advance(control, null, record);
  await verifyConsumers(fetchImpl, record, feedBytes);
  return record;
}

/** Publish a new, higher build. */
export async function publishRelease({
  control,
  downloads,
  channel,
  arch,
  release,
  dmgBytes,
  deltaBytes = new Map(),
  feedBytes,
  edPublicKey,
  fetchImpl = fetch,
  now = () => new Date(),
}) {
  requireFeed(channel, arch);
  const current = await readRecord(control, channel, arch);
  if (current === null) {
    throw new PublishError(
      "channel is not bootstrapped; refusing to infer history from a missing record",
    );
  }
  if (release.build <= current.record.highest_issued_build) {
    throw new PublishError(
      `build ${release.build} is not above highest issued build ${current.record.highest_issued_build}`,
    );
  }
  const record = nextRecord(current.record, now, {
    channel,
    arch,
    state: "active",
    highest: release.build,
    release,
    feed: await feedRef(channel, arch, feedBytes),
  });
  await checkCandidate(record, feedBytes, edPublicKey);
  await verifyArtifactBytes(dmgBytes, release.artifact, edPublicKey, "local DMG");
  const deltas = release.deltas ?? [];
  for (const delta of deltas) {
    const bytes = deltaBytes.get(delta.from_build);
    if (bytes === undefined) throw new PublishError(`no file for the delta from ${delta.from_build}`);
    await verifyArtifactBytes(bytes, delta, edPublicKey, `local delta from ${delta.from_build}`);
  }
  if (deltas.length !== 0) await requireDeltaSupport(fetchImpl, channel, arch, deltas.length);

  await createOnce(downloads, artifactKey(channel, release.build, arch), dmgBytes, DMG_META);
  for (const { from_build } of deltas) {
    const key = deltaKey(channel, release.build, arch, from_build);
    await createOnce(downloads, key, deltaBytes.get(from_build), DELTA_META);
  }
  await createOnce(control, record.feed.key, feedBytes, XML_META);
  for (const artifact of [release.artifact, ...deltas]) {
    await verifyDelivered(fetchImpl, artifact, edPublicKey);
  }
  await advance(control, current, record);
  await verifyConsumers(fetchImpl, record, feedBytes);
  return record;
}

/**
 * Stop offering the active build. The feed must withhold it; an optional
 * older fallback (already published) stays downloadable from the website.
 */
export async function haltChannel({
  control,
  channel,
  arch,
  reason,
  feedBytes,
  fallback,
  edPublicKey,
  fetchImpl = fetch,
  now = () => new Date(),
}) {
  requireFeed(channel, arch);
  const current = await readRecord(control, channel, arch);
  if (current === null || current.record.state !== "active") {
    throw new PublishError(
      "only an active channel can be halted; publish a higher fixed build instead",
    );
  }
  const record = nextRecord(current.record, now, {
    channel,
    arch,
    state: "halted",
    highest: current.record.highest_issued_build,
    release: fallback,
    halt: { build: current.record.release.build, reason },
    feed: await feedRef(channel, arch, feedBytes),
  });
  await checkCandidate(record, feedBytes, edPublicKey);
  if (fallback !== undefined) {
    if (typeof edPublicKey !== "string") throw new PublishError("a fallback needs --ed-public-key");
    await verifyDelivered(fetchImpl, fallback.artifact, edPublicKey);
  }
  await createOnce(control, record.feed.key, feedBytes, XML_META);
  await advance(control, current, record);
  await verifyConsumers(fetchImpl, record, feedBytes);
  return record;
}

// ---------------------------------------------------------------------------
// R2 over its S3 API (SigV4, conditional PutObject). Credentials come from a
// channel-scoped R2 API token in the environment, never from arguments.

export function r2Store({
  accountId,
  bucket,
  accessKeyId,
  secretAccessKey,
  fetchImpl = fetch,
  now = () => new Date(),
}) {
  const host = `${accountId}.r2.cloudflarestorage.com`;
  const hmac = (key, data) => createHmac("sha256", key).update(data).digest();
  const hex = (data) => createHash("sha256").update(data).digest("hex");

  async function request(method, key, { body, headers = {} } = {}) {
    if (!/^[A-Za-z0-9._\-/]+$/.test(key)) throw new PublishError(`unsafe object key ${key}`);
    const path = `/${bucket}/${key}`;
    const amzDate = now()
      .toISOString()
      .replace(/[-:]|\.\d{3}/g, "");
    const date = amzDate.slice(0, 8);
    const payloadHash = hex(body ?? new Uint8Array());
    const signed = { ...headers, host, "x-amz-content-sha256": payloadHash, "x-amz-date": amzDate };
    const names = Object.keys(signed).sort();
    const canonical = [
      method,
      path,
      "",
      names.map((name) => `${name}:${String(signed[name]).trim()}\n`).join(""),
      names.join(";"),
      payloadHash,
    ].join("\n");
    const scope = `${date}/auto/s3/aws4_request`;
    let key2 = hmac(`AWS4${secretAccessKey}`, date);
    for (const part of ["auto", "s3", "aws4_request"]) key2 = hmac(key2, part);
    const signature = createHmac("sha256", key2)
      .update(["AWS4-HMAC-SHA256", amzDate, scope, hex(canonical)].join("\n"))
      .digest("hex");
    const { host: _host, ...sent } = signed;
    return fetchImpl(`https://${host}${path}`, {
      method,
      body,
      headers: {
        ...sent,
        authorization: `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${scope}, SignedHeaders=${names.join(";")}, Signature=${signature}`,
      },
    });
  }

  const putHeaders = (meta) => ({
    "content-type": meta.contentType,
    "cache-control": meta.cacheControl,
  });
  async function put(key, bytes, meta, condition) {
    const response = await request("PUT", key, {
      body: bytes,
      headers: { ...putHeaders(meta), ...condition },
    });
    if (response.status === 412) return false;
    if (!response.ok) throw new Error(`PUT ${key} returned ${response.status}`);
    return true;
  }
  return {
    async get(key) {
      const response = await request("GET", key);
      if (response.status === 404) return null;
      if (!response.ok) throw new PublishError(`GET ${key} returned ${response.status}`);
      return {
        bytes: new Uint8Array(await response.arrayBuffer()),
        etag: response.headers.get("etag"),
      };
    },
    putIfAbsent: async (key, bytes, meta) => ({
      created: await put(key, bytes, meta, { "if-none-match": "*" }),
    }),
    putIfMatch: async (key, bytes, etag, meta) => ({
      ok: await put(key, bytes, meta, { "if-match": etag }),
    }),
  };
}

const USAGE = `usage:
  publisher.mjs show      --channel C --arch A
  publisher.mjs bootstrap --channel C --arch A --feed empty.xml --ed-public-key B64 --highest-issued-build N --confirm-empty-history
  publisher.mjs publish   --channel C --arch A --release release.json --dmg X.dmg --feed appcast.xml --ed-public-key B64 [--deltas DIR]
  publisher.mjs halt      --channel C --arch A --reason TEXT --feed withheld.xml --ed-public-key B64 [--fallback prev.json]
env: TANGENT_R2_ACCOUNT_ID TANGENT_R2_ACCESS_KEY_ID TANGENT_R2_SECRET_ACCESS_KEY
     TANGENT_R2_CONTROL_BUCKET TANGENT_R2_DOWNLOADS_BUCKET`;

/** The delta files release.json names, by the build they start from. */
function readDeltas(directory, release) {
  const deltas = release.deltas ?? [];
  if (deltas.length !== 0 && directory === undefined) {
    throw new PublishError("release.json names deltas; pass their folder with --deltas");
  }
  return new Map(
    deltas.map((delta) => [
      delta.from_build,
      new Uint8Array(readFileSync(join(directory, basename(delta.url)))),
    ]),
  );
}

async function main(argv) {
  const {
    positionals: [command],
    values,
  } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      channel: { type: "string" },
      arch: { type: "string" },
      feed: { type: "string" },
      release: { type: "string" },
      dmg: { type: "string" },
      deltas: { type: "string" },
      fallback: { type: "string" },
      reason: { type: "string" },
      "ed-public-key": { type: "string" },
      "highest-issued-build": { type: "string" },
      "confirm-empty-history": { type: "boolean" },
    },
  });
  const env = process.env;
  const store = (bucketVar) => {
    for (const name of [
      "TANGENT_R2_ACCOUNT_ID",
      "TANGENT_R2_ACCESS_KEY_ID",
      "TANGENT_R2_SECRET_ACCESS_KEY",
      bucketVar,
    ]) {
      if (!env[name]) throw new PublishError(`${name} is not set`);
    }
    return r2Store({
      accountId: env.TANGENT_R2_ACCOUNT_ID,
      bucket: env[bucketVar],
      accessKeyId: env.TANGENT_R2_ACCESS_KEY_ID,
      secretAccessKey: env.TANGENT_R2_SECRET_ACCESS_KEY,
    });
  };
  const bytes = (path) => new Uint8Array(readFileSync(path));
  const json = (path) => JSON.parse(readFileSync(path, "utf8"));
  const { channel, arch } = values;
  let result;
  switch (command) {
    case "show":
      requireFeed(channel, arch);
      result = (await readRecord(store("TANGENT_R2_CONTROL_BUCKET"), channel, arch))?.record ?? null;
      break;
    case "bootstrap":
      result = await bootstrapChannel({
        control: store("TANGENT_R2_CONTROL_BUCKET"),
        channel,
        arch,
        feedBytes: bytes(values.feed),
        edPublicKey: values["ed-public-key"],
        highestIssuedBuild: Number(values["highest-issued-build"]),
        confirmEmptyHistory: values["confirm-empty-history"] === true,
      });
      break;
    case "publish": {
      const release = json(values.release);
      result = await publishRelease({
        control: store("TANGENT_R2_CONTROL_BUCKET"),
        downloads: store("TANGENT_R2_DOWNLOADS_BUCKET"),
        channel,
        arch,
        release,
        dmgBytes: bytes(values.dmg),
        deltaBytes: readDeltas(values.deltas, release),
        feedBytes: bytes(values.feed),
        edPublicKey: values["ed-public-key"],
      });
      break;
    }
    case "halt":
      result = await haltChannel({
        control: store("TANGENT_R2_CONTROL_BUCKET"),
        channel,
        arch,
        reason: values.reason,
        feedBytes: bytes(values.feed),
        fallback: values.fallback === undefined ? undefined : json(values.fallback),
        edPublicKey: values["ed-public-key"],
      });
      break;
    default:
      console.error(USAGE);
      return 2;
  }
  console.log(JSON.stringify(result, null, 2));
  return 0;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      console.error(error instanceof PublishError ? `ERROR: ${error.message}` : error);
      process.exit(1);
    },
  );
}
