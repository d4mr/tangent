import { describe, expect, it } from "vitest";

import { recordKey } from "../../channel-record.mjs";
import worker from "../src/index";
import { MemoryStore, appcast, channelKey, encode, makeRelease, seed } from "./fixtures";

const APPCAST = "https://updates.tangent.place/macos/nightly/arm64/appcast.xml";
const RELEASE_JSON = "https://updates.tangent.place/macos/nightly/arm64/release.json";

async function get(control: MemoryStore, url: string, method = "GET") {
  return worker.fetch(new Request(url, { method }), { CONTROL: control.r2() });
}

async function activeChannel() {
  const control = new MemoryStore();
  const { release } = await makeRelease(await channelKey(), 1001);
  const feed = appcast([release]);
  const record = await seed(control, feed, {
    state: "active",
    highest_issued_build: 1001,
    release,
    revision: 4,
  });
  return { control, feed, record, release };
}

describe("appcast projection of the R2 channel record", () => {
  it("serves the exact signed feed bytes, uncached and untransformed", async () => {
    const { control, feed, record } = await activeChannel();
    const response = await get(control, APPCAST);
    expect(response.status).toBe(200);
    expect(new Uint8Array(await response.arrayBuffer())).toEqual(feed);
    expect(response.headers.get("cache-control")).toBe("no-store, no-transform");
    expect(response.headers.get("content-type")).toBe("application/xml; charset=utf-8");
    expect(response.headers.get("x-tangent-channel-revision")).toBe("4");
    expect(response.headers.get("x-tangent-feed-sha256")).toBe(record.feed.sha256);
  });

  it("answers HEAD with headers and no body", async () => {
    const { control } = await activeChannel();
    const response = await get(control, APPCAST, "HEAD");
    expect(response.status).toBe(200);
    expect(await response.text()).toBe("");
  });

  it("serves the same record to the website as release.json", async () => {
    const { control, record } = await activeChannel();
    const response = await get(control, RELEASE_JSON);
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(record);
  });

  it("serves an empty bootstrapped feed", async () => {
    const control = new MemoryStore();
    const feed = appcast([]);
    await seed(control, feed);
    expect(new Uint8Array(await (await get(control, APPCAST)).arrayBuffer())).toEqual(feed);
  });

  it.each([
    ["legacy KV path", "https://tangent.place/updates/stable.json"],
    ["unknown channel", "https://updates.tangent.place/macos/beta/arm64/appcast.xml"],
    ["unknown arch", "https://updates.tangent.place/macos/nightly/x86_64/appcast.xml"],
    ["unknown resource", "https://updates.tangent.place/macos/nightly/arm64/feed.xml"],
  ])("404s an unknown feed without touching R2: %s", async (_name, url) => {
    const control = new MemoryStore();
    const reads: string[] = [];
    const r2 = control.r2();
    const response = await worker.fetch(new Request(url), {
      CONTROL: { get: async (key: string) => (reads.push(key), r2.get(key)) } as unknown as R2Bucket,
    });
    expect(response.status).toBe(404);
    expect(reads).toEqual([]);
  });

  it("404s a channel that was never bootstrapped", async () => {
    const response = await get(new MemoryStore(), APPCAST);
    expect(response.status).toBe(404);
    expect(await response.json()).toEqual({ error: "channel not bootstrapped" });
  });

  it("rejects writes", async () => {
    const { control } = await activeChannel();
    expect((await get(control, APPCAST, "POST")).status).toBe(405);
  });

  it("fails closed when the stored feed bytes were altered", async () => {
    const { control, record } = await activeChannel();
    const tampered = (await control.get(record.feed.key))!.bytes;
    tampered[tampered.length - 2] ^= 1;
    control.set(record.feed.key, tampered);
    const response = await get(control, APPCAST);
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({ error: "stored feed does not match the channel record" });
  });

  it("fails closed when the record references a missing feed", async () => {
    const { control, record } = await activeChannel();
    control.objects.delete(record.feed.key);
    expect((await get(control, APPCAST)).status).toBe(500);
  });

  it("fails closed for a record stored under another channel's key", async () => {
    const control = new MemoryStore();
    const record = await seed(control, appcast([]));
    control.set(recordKey("stable", "arm64"), encode(JSON.stringify(record)));
    const response = await get(control, APPCAST.replace("nightly", "stable"));
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({ error: "stored channel record names another feed" });
  });

  it("fails closed for a non-JSON record", async () => {
    const control = new MemoryStore();
    control.set(recordKey("nightly", "arm64"), encode("{"));
    expect((await get(control, RELEASE_JSON)).status).toBe(500);
  });

  it.each<[string, (r: Record<string, any>) => void]>([
    [
      "unknown property",
      (r) => {
        r.surprise = true;
      },
    ],
    [
      "legacy rollout field",
      (r) => {
        r.rollout = { fraction: 0.5, salt: "abcdefgh" };
      },
    ],
    [
      "active release below highest issued",
      (r) => {
        r.highest_issued_build = 1002;
      },
    ],
    [
      "mutable artifact URL",
      (r) => {
        r.release.artifact.url = "https://downloads.tangent.place/latest.dmg";
      },
    ],
    [
      "wrong channel bundle ID",
      (r) => {
        r.release.bundle_id = "place.tangent.browser";
      },
    ],
    [
      "OS floor below 14",
      (r) => {
        r.release.minimum_os = "13.5";
      },
    ],
    [
      "halted without halt",
      (r) => {
        r.state = "halted";
      },
    ],
    [
      "active with halt",
      (r) => {
        r.halt = { build: 1001, reason: "bad" };
      },
    ],
    [
      "blank halt reason",
      (r) => {
        r.state = "halted";
        delete r.release;
        r.halt = { build: 1001, reason: "  " };
      },
    ],
    [
      "halted fallback is the halted build",
      (r) => {
        r.state = "halted";
        r.halt = { build: 1001, reason: "bad" };
      },
    ],
    [
      "feed key not content addressed",
      (r) => {
        r.feed.key = `feeds/nightly/arm64/${"0".repeat(64)}.xml`;
      },
    ],
    [
      "missing source pins",
      (r) => {
        delete r.release.source;
      },
    ],
    [
      "bad Ed signature shape",
      (r) => {
        r.release.artifact.ed_signature = "nope";
      },
    ],
  ])("fails closed for a direct-write policy bypass: %s", async (_name, mutate) => {
    const { control, record } = await activeChannel();
    const broken = structuredClone(record) as Record<string, any>;
    mutate(broken);
    control.set(recordKey("nightly", "arm64"), encode(JSON.stringify(broken)));
    for (const url of [APPCAST, RELEASE_JSON]) {
      const response = await get(control, url);
      expect(response.status).toBe(500);
      expect(await response.json()).toEqual({ error: "stored channel record violates release policy" });
    }
  });
});
