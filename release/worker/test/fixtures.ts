import {
  CHANNELS,
  createAppcast,
  DOWNLOAD_ORIGIN,
  UPDATES_ORIGIN,
  artifactUrl,
  feedKey,
  recordKey,
  sha256Hex,
  type Channel,
  type ChannelRecord,
  type Release,
} from "../../channel-record.mjs";
import type { ObjectMeta, ObjectStore } from "../../publisher.mjs";
import worker from "../src/index";

export const encode = (text: string) => new TextEncoder().encode(text);
const b64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes));

/** In-memory R2 with real ETag preconditions and fault hooks. */
export class MemoryStore implements ObjectStore {
  objects = new Map<string, { bytes: Uint8Array; etag: string; meta?: ObjectMeta }>();
  private serial = 0;
  /** Runs before a conditional put is evaluated (simulate a racing writer). */
  beforePut?: (key: string) => void;
  /** Throw AFTER applying the next put to this key (ambiguous completion). */
  throwAfterPut?: string;

  set(key: string, bytes: Uint8Array, meta?: ObjectMeta) {
    this.serial += 1;
    this.objects.set(key, { bytes: bytes.slice(), etag: `"${this.serial}"`, meta });
  }
  async get(key: string) {
    const o = this.objects.get(key);
    return o === undefined ? null : { bytes: o.bytes.slice(), etag: o.etag };
  }
  private landed(key: string) {
    if (this.throwAfterPut === key) {
      this.throwAfterPut = undefined;
      throw new Error("connection reset");
    }
  }
  async putIfAbsent(key: string, bytes: Uint8Array, meta: ObjectMeta) {
    this.beforePut?.(key);
    if (this.objects.has(key)) return { created: false };
    this.set(key, bytes, meta);
    this.landed(key);
    return { created: true };
  }
  async putIfMatch(key: string, bytes: Uint8Array, etag: string, meta: ObjectMeta) {
    this.beforePut?.(key);
    if (this.objects.get(key)?.etag !== etag) return { ok: false };
    this.set(key, bytes, meta);
    this.landed(key);
    return { ok: true };
  }
  keys(prefix: string) {
    return [...this.objects.keys()].filter((key) => key.startsWith(prefix)).sort();
  }
  r2(): R2Bucket {
    return {
      get: async (key: string) => {
        const o = this.objects.get(key);
        if (o === undefined) return null;
        return {
          text: async () => new TextDecoder().decode(o.bytes),
          arrayBuffer: async () => o.bytes.slice().buffer,
        };
      },
    } as unknown as R2Bucket;
  }
}

/** Routes the publisher's verification GETs to the real Worker and downloads bucket. */
export function network(control: MemoryStore, downloads: MemoryStore) {
  return async (url: string, init?: RequestInit): Promise<Response> => {
    const parsed = new URL(url);
    if (parsed.origin === UPDATES_ORIGIN) {
      return worker.fetch(new Request(url, init), { CONTROL: control.r2() });
    }
    if (parsed.origin === DOWNLOAD_ORIGIN) {
      const o = downloads.objects.get(parsed.pathname.slice(1));
      if (o === undefined) return new Response(null, { status: 404 });
      if (new Headers(init?.headers).get("range") === "bytes=0-0") {
        return new Response(o.bytes.slice(0, 1), { status: 206 });
      }
      return new Response(o.bytes.slice());
    }
    throw new Error(`unexpected fetch ${url}`);
  };
}

export async function channelKey() {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const raw = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  return {
    publicKey: b64(raw),
    sign: async (bytes: Uint8Array) =>
      b64(new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, pair.privateKey, bytes))),
  };
}

export async function makeRelease(
  key: { sign(bytes: Uint8Array): Promise<string> },
  build: number,
  channel: Channel = "nightly",
): Promise<{ release: Release; dmg: Uint8Array }> {
  const dmg = encode(`stapled dmg ${channel} ${build}`);
  return {
    dmg,
    release: {
      channel,
      arch: "arm64",
      bundle_id: CHANNELS[channel].bundleId,
      display_version: "0.3.0",
      build,
      minimum_os: "14.0",
      created_at: "2026-12-15T00:00:00Z",
      source: { tangent: "a".repeat(40), secant: "b".repeat(40), chromium: "160.0.8195.45" },
      artifact: {
        url: artifactUrl(channel, build, "arm64"),
        length: dmg.byteLength,
        sha256: await sha256Hex(dmg),
        ed_signature: await key.sign(dmg),
      },
    },
  };
}

/** A Sparkle-shaped signed appcast. The feed signature value is a placeholder:
 *  the publisher tests replace it with a real signature before publication. */
export function appcast(items: Release[], extraItemXml = ""): Uint8Array {
  const xml = createAppcast(items[0]?.channel ?? "nightly", items[0], "Fixes.");
  return encode(`${xml.replace("</item>", extraItemXml + "</item>")}<!-- sparkle-signatures:
edSignature: ${"Q".repeat(86)}==
length: 512
-->
`);
}

/** Seed a record directly (the Worker must fail closed even on direct writes). */
export async function seed(
  control: MemoryStore,
  feed: Uint8Array,
  overrides: Partial<ChannelRecord> = {},
): Promise<ChannelRecord> {
  const sha256 = await sha256Hex(feed);
  const record: ChannelRecord = {
    schema_version: 1,
    channel: "nightly",
    arch: "arm64",
    revision: 1,
    updated_at: "2026-12-15T00:00:00Z",
    state: "empty",
    highest_issued_build: 0,
    feed: { key: feedKey("nightly", "arm64", sha256), sha256, length: feed.byteLength },
    ...overrides,
  };
  control.set(record.feed.key, feed);
  control.set(recordKey(record.channel, record.arch), encode(JSON.stringify(record)));
  return record;
}
