import { describe, expect, it, vi } from "vitest";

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

describe("counting update checks", () => {
  const ADDRESS = "203.0.113.77";
  const NIGHTLY = "Tangent Nightly/0.1.0 Sparkle/2.11.0";
  const KEY = "a key only the Worker holds";
  const INSTALL = "3f2b8c1e-9a47-4d05-b6e2-0c1d2e3f4a5b";

  type Row = { indexes?: string[]; blobs?: (string | null)[]; doubles?: number[] };

  async function check(
    control: MemoryStore,
    {
      url = APPCAST,
      method = "GET",
      agent = NIGHTLY as string | null,
      address = ADDRESS as string | null,
      install = INSTALL as string | null,
      key = KEY as string | null,
      day = "2026-12-19",
      dataset,
      posthog = null as string | null,
      posthogFails = false,
      counted = true,
    }: {
      url?: string;
      method?: string;
      agent?: string | null;
      address?: string | null;
      install?: string | null;
      key?: string | null;
      day?: string;
      dataset?: { writeDataPoint: (row: Row) => void };
      posthog?: string | null;
      posthogFails?: boolean;
      counted?: boolean;
    } = {},
  ) {
    const rows: Row[] = [];
    const sent: { url: string; body: any }[] = [];
    const pending: Promise<unknown>[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      sent.push({ url, body: JSON.parse(String(init.body)) });
      if (posthogFails) throw new Error("PostHog unreachable");
      return new Response('{"status":1}');
    });
    const headers = new Headers();
    if (agent !== null) headers.set("user-agent", agent);
    if (address !== null) headers.set("cf-connecting-ip", address);
    if (install !== null) headers.set("x-tangent-install", install);
    vi.useFakeTimers();
    vi.setSystemTime(new Date(`${day}T13:00:00Z`));
    try {
      const response = await worker.fetch(
        new Request(url, { method, headers }),
        {
          CONTROL: control.r2(),
          CHECKS: counted
            ? ((dataset ?? { writeDataPoint: (row: Row) => rows.push(row) }) as AnalyticsEngineDataset)
            : undefined,
          CHECK_TOKEN_KEY: key ?? undefined,
          POSTHOG_API_KEY: posthog ?? undefined,
        },
        { waitUntil: (work) => void pending.push(work) },
      );
      await Promise.all(pending);
      return { response, rows, sent, token: rows[0]?.blobs?.[9] ?? undefined };
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  }

  it("writes one row for a check, naming the copy and what it was offered", async () => {
    const { control } = await activeChannel();
    const { response, rows } = await check(control);
    expect(response.status).toBe(200);
    expect(rows).toHaveLength(1);
    expect(rows[0].indexes).toEqual(["nightly/arm64"]);
    expect(rows[0].blobs!.slice(0, 9)).toEqual([
      "nightly",
      "arm64",
      "appcast.xml",
      "GET",
      "200",
      "Tangent Nightly",
      "0.1.0",
      "2.11.0",
      "1001",
    ]);
    expect(rows[0].blobs![9]).toMatch(/^[0-9a-f]{16}$/);
    expect(rows[0].doubles).toEqual([4]);
  });

  it("writes neither the address nor the install ID itself", async () => {
    const { control } = await activeChannel();
    const { rows, sent } = await check(control, { posthog: "phc_test" });
    const written = JSON.stringify([rows, sent]);
    expect(written).not.toContain(ADDRESS);
    expect(written).not.toContain("203.0");
    expect(written).not.toContain(INSTALL);
    expect(written).not.toContain(INSTALL.slice(0, 8));
  });

  it("gives one copy one token: on later days, after an update, from any address", async () => {
    const { control } = await activeChannel();
    const today = (await check(control)).token;
    expect(today).toMatch(/^[0-9a-f]{16}$/);
    expect((await check(control, { day: "2027-01-20" })).token).toBe(today);
    expect((await check(control, { agent: "Tangent Nightly/0.2.0 Sparkle/2.12.0" })).token).toBe(today);
    expect((await check(control, { address: "198.51.100.9" })).token).toBe(today);
    expect((await check(control, { address: null })).token).toBe(today);
  });

  it("tells copies apart by their install ID, also behind one address", async () => {
    const { control } = await activeChannel();
    const tokens = new Set([
      (await check(control)).token,
      (await check(control, { install: "9d1c7a55-0b3e-4f6a-8c2d-7e5f4a3b2c1d" })).token,
      (await check(control, { key: "another key" })).token,
    ]);
    expect(tokens.size).toBe(3);
  });

  it.each([
    ["no key", { key: null }],
    ["no install ID, as in builds before the ID", { install: null }],
    ["an ID in upper case", { install: "3F2B8C1E-9A47-4D05-B6E2-0C1D2E3F4A5B" }],
    ["a UUID that is not random", { install: "3f2b8c1e-9a47-1d05-b6e2-0c1d2e3f4a5b" }],
    ["free text as the ID", { install: "someone@example.com" }],
  ])("counts the check without a token when there is %s", async (_name, options) => {
    const { control } = await activeChannel();
    const { rows } = await check(control, options);
    expect(rows).toHaveLength(1);
    expect(rows[0].blobs![5]).toBe("Tangent Nightly");
    expect(rows[0].blobs![9]).toBe("");
    expect(JSON.stringify(rows)).not.toContain("example.com");
  });

  it.each([
    ["a browser", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"],
    ["another Sparkle app", "Example/1.0 Sparkle/2.11.0"],
    ["no client name", null],
  ])("records %s as other, with no version and no token", async (_name, agent) => {
    const { control } = await activeChannel();
    const { rows } = await check(control, { url: RELEASE_JSON, agent });
    expect(rows).toHaveLength(1);
    expect(rows[0].blobs).toEqual(["nightly", "arm64", "release.json", "GET", "200", "other", "", "", "1001", ""]);
    expect(JSON.stringify(rows)).not.toContain("Mozilla");
  });

  it("keeps free text out of the version columns", async () => {
    const { control } = await activeChannel();
    const { rows } = await check(control, { agent: "Tangent Nightly/<script> Sparkle/v2" });
    expect(rows[0].blobs!.slice(5, 8)).toEqual(["Tangent Nightly", "?", "?"]);
  });

  it("counts a refused check with its status", async () => {
    const empty = await check(new MemoryStore());
    expect(empty.response.status).toBe(404);
    expect(empty.rows[0].blobs!.slice(2, 5)).toEqual(["appcast.xml", "GET", "404"]);
    expect(empty.rows[0].blobs![8]).toBe("");
    expect(empty.rows[0].doubles).toEqual([0]);

    const { control, record } = await activeChannel();
    control.set(record.feed.key, encode("tampered"));
    const broken = await check(control, { method: "HEAD" });
    expect(broken.response.status).toBe(500);
    expect(broken.rows[0].blobs!.slice(2, 5)).toEqual(["appcast.xml", "HEAD", "500"]);
    expect(broken.rows[0].blobs![8]).toBe("1001");
  });

  it.each([
    ["an unknown feed", "https://updates.tangent.place/macos/beta/arm64/appcast.xml", "GET", 404],
    ["a refused method", APPCAST, "POST", 405],
  ])("writes nothing for %s", async (_name, url, method, status) => {
    const { control } = await activeChannel();
    const { response, rows } = await check(control, { url, method });
    expect(response.status).toBe(status);
    expect(rows).toEqual([]);
  });

  it("serves the same feed when the count cannot be written", async () => {
    const { control, feed, record } = await activeChannel();
    const failing = {
      writeDataPoint: () => {
        throw new Error("dataset unavailable");
      },
    };
    for (const response of [(await check(control, { dataset: failing })).response, await get(control, APPCAST)]) {
      expect(response.status).toBe(200);
      expect(new Uint8Array(await response.arrayBuffer())).toEqual(feed);
      expect(response.headers.get("x-tangent-feed-sha256")).toBe(record.feed.sha256);
    }
  });

  it("sends a check by Tangent's updater to PostHog, under the copy token", async () => {
    const { control } = await activeChannel();
    const { response, rows, sent } = await check(control, { posthog: "phc_test" });
    expect(response.status).toBe(200);
    expect(sent).toEqual([
      {
        url: "https://us.i.posthog.com/capture/",
        body: {
          api_key: "phc_test",
          event: "update_check",
          distinct_id: rows[0].blobs![9],
          properties: {
            $lib: "tangent-updates",
            $process_person_profile: false,
            $geoip_disable: true,
            channel: "nightly",
            arch: "arm64",
            app: "Tangent Nightly",
            app_version: "0.1.0",
            sparkle_version: "2.11.0",
            offered_build: "1001",
            status: 200,
            method: "GET",
            revision: 4,
          },
        },
      },
    ]);
  });

  it.each([
    ["no PostHog key", {}],
    ["no token key", { posthog: "phc_test", key: null }],
    ["a copy that sends no install ID", { posthog: "phc_test", install: null }],
    ["another client", { posthog: "phc_test", agent: "Mozilla/5.0" }],
    ["the website's request", { posthog: "phc_test", url: RELEASE_JSON }],
  ])("sends nothing to PostHog with %s", async (_name, options) => {
    const { control } = await activeChannel();
    const { rows, sent } = await check(control, options);
    expect(sent).toEqual([]);
    expect(rows).toHaveLength(1);
  });

  it("serves the same feed and keeps its own row when PostHog cannot be reached", async () => {
    const { control, feed } = await activeChannel();
    const { response, rows, sent } = await check(control, { posthog: "phc_test", posthogFails: true });
    expect(sent).toHaveLength(1);
    expect(rows).toHaveLength(1);
    expect(response.status).toBe(200);
    expect(new Uint8Array(await response.arrayBuffer())).toEqual(feed);
  });

  it("sends to PostHog without a dataset", async () => {
    const { control } = await activeChannel();
    const { response, sent } = await check(control, { posthog: "phc_test", counted: false });
    expect(response.status).toBe(200);
    expect(sent).toHaveLength(1);
    expect(sent[0].body.distinct_id).toMatch(/^[0-9a-f]{16}$/);
  });
});
