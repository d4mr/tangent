import { describe, expect, it } from "vitest";

import {
  DELTAS_HEADER,
  MAX_DELTAS,
  checkAppcast,
  deltaKey,
  deltaUrl,
  recordKey,
  sha256Hex,
  validateChannelRecord,
  type Channel,
  type ChannelRecord,
  type Release,
} from "../../channel-record.mjs";
import { RECORD_SCHEMA, bootstrapChannel, publishRelease } from "../../publisher.mjs";
import worker from "../src/index";
import { MemoryStore, appcast, channelKey, encode, makeRelease, network, seed } from "./fixtures";

type Key = Awaited<ReturnType<typeof channelKey>>;
const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
const SPARKLE = 'xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"';

async function withDeltas(key: Key, build: number, from: number[], channel: Channel = "nightly") {
  const { release } = await makeRelease(key, build, channel);
  const dmg = encode(`stapled dmg ${build} `.repeat(20));
  release.artifact = {
    ...release.artifact,
    length: dmg.byteLength,
    sha256: await sha256Hex(dmg),
    ed_signature: await key.sign(dmg),
  };
  const deltaBytes = new Map<number, Uint8Array>();
  release.deltas = [];
  for (const from_build of from) {
    const bytes = encode(`delta ${from_build} to ${build}`);
    deltaBytes.set(from_build, bytes);
    release.deltas.push({
      from_build,
      url: deltaUrl(channel, build, "arm64", from_build),
      length: bytes.byteLength,
      sha256: await sha256Hex(bytes),
      ed_signature: await key.sign(bytes),
    });
  }
  return { release, dmg, deltaBytes };
}

const recordOf = (release: Release): ChannelRecord => ({
  schema_version: 1,
  channel: release.channel,
  arch: "arm64",
  revision: 2,
  updated_at: "2026-12-15T00:00:00Z",
  state: "active",
  highest_issued_build: release.build,
  feed: {
    key: `feeds/${release.channel}/arm64/${"a".repeat(64)}.xml`,
    sha256: "a".repeat(64),
    length: 1,
  },
  release,
});

async function signed(key: Key, xml: Uint8Array) {
  const body = text(xml).split("<!-- sparkle-signatures:")[0];
  const bytes = encode(body);
  return encode(
    `${body}<!-- sparkle-signatures:\nedSignature: ${await key.sign(bytes)}\nlength: ${bytes.length}\n-->\n`,
  );
}

describe("deltas in the feed", () => {
  it("lists each delta inside the one item, after the full image", async () => {
    const { release } = await withDeltas(await channelKey(), 1003, [1002, 1001]);
    const xml = text(appcast([release]));
    const [newest, older] = release.deltas!;
    expect(xml).toContain(
      `sparkle:edSignature="${release.artifact.ed_signature}"/>
      <sparkle:deltas>
        <enclosure url="${newest.url}" sparkle:deltaFrom="1002" length="${newest.length}" type="application/octet-stream" sparkle:edSignature="${newest.ed_signature}"/>
        <enclosure url="${older.url}" sparkle:deltaFrom="1001" length="${older.length}" type="application/octet-stream" sparkle:edSignature="${older.ed_signature}"/>
      </sparkle:deltas>
    </item>`,
    );
    expect(checkAppcast(appcast([release]), recordOf(release))).toEqual([]);
  });

  it("changes nothing in the feed of a release without deltas", async () => {
    const release: Release = {
      ...(await makeRelease(await channelKey(), 1001)).release,
      artifact: {
        url: "https://downloads.tangent.place/releases/nightly/1001/arm64/Tangent-Nightly-1001.dmg",
        length: 1000,
        sha256: "c".repeat(64),
        ed_signature: `${"S".repeat(86)}==`,
      },
    };
    expect(text(appcast([release])).split("<!-- sparkle-signatures:")[0]).toBe(`<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" ${SPARKLE}>
  <channel>
    <title>Tangent</title>
    <sparkle:bundleIdentifier>place.tangent.browser.nightly</sparkle:bundleIdentifier>
    <item>
      <title>Tangent 0.3.0</title>
      <pubDate>Tue, 15 Dec 2026 00:00:00 GMT</pubDate>
      <sparkle:version>1001</sparkle:version>
      <sparkle:shortVersionString>0.3.0</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>14.0</sparkle:minimumSystemVersion>
      <description sparkle:format="plain-text">Fixes.</description>
      <enclosure url="https://downloads.tangent.place/releases/nightly/1001/arm64/Tangent-Nightly-1001.dmg" length="1000" type="application/octet-stream" sparkle:edSignature="${"S".repeat(86)}=="/>
    </item>
  </channel>
</rss>
`);
    expect(validateChannelRecord(recordOf(release), RECORD_SCHEMA)).toEqual([]);
  });

  it("refuses a feed whose deltas differ from the record", async () => {
    const { release } = await withDeltas(await channelKey(), 1003, [1002, 1001]);
    const without = { ...release, deltas: undefined };
    const swapped = { ...release, deltas: [...release.deltas!].reverse() };
    expect(checkAppcast(appcast([without]), recordOf(release))).toHaveLength(1);
    expect(checkAppcast(appcast([release]), recordOf(without))).toHaveLength(1);
    expect(checkAppcast(appcast([swapped]), recordOf(release))).toHaveLength(1);
  });
});

describe("the rule for deltas in a record", () => {
  it("accepts up to three, in both channels", async () => {
    const key = await channelKey();
    for (const channel of ["nightly", "stable"] as const) {
      const { release } = await withDeltas(key, 1009, [1008, 1005, 1001], channel);
      expect(validateChannelRecord(recordOf(release), RECORD_SCHEMA)).toEqual([]);
    }
  });

  it("states the same maximum in the schema and in the code", () => {
    const schema = RECORD_SCHEMA as any;
    expect(schema.$defs.release.properties.deltas.maxItems).toBe(MAX_DELTAS);
  });

  it.each<[string, RegExp, (r: any) => void]>([
    ["an empty list", /at least 1 item/, (r) => (r.deltas = [])],
    ["not a list", /must be array/, (r) => (r.deltas = { 0: r.deltas[0], length: 1 })],
    [
      "a fourth delta",
      /at most 3 item/,
      (r) => r.deltas.push({ ...r.deltas[1], from_build: 999 }, { ...r.deltas[1], from_build: 998 }),
    ],
    ["a build named twice", /must be below 1002/, (r) => (r.deltas[1] = r.deltas[0])],
    ["oldest first", /must be below 1001/, (r) => r.deltas.reverse()],
    ["a delta from the same build", /must be below 1003/, (r) => (r.deltas[0].from_build = 1003)],
    ["a delta from a newer build", /must be below 1003/, (r) => (r.deltas[0].from_build = 1004)],
    ["another host", /immutable/, (r) => (r.deltas[0].url = "https://example.com/a.delta")],
    ["another delta's file", /immutable/, (r) => (r.deltas[0].url = r.deltas[1].url)],
    ["the image as a delta", /immutable/, (r) => (r.deltas[0].url = r.artifact.url)],
    ["over half the image", /at most half/, (r) => (r.deltas[0].length = r.artifact.length / 2 + 1)],
    ["no length", /length: is required/, (r) => delete r.deltas[0].length],
    ["a length of zero", /at least 1/, (r) => (r.deltas[0].length = 0)],
    ["no signature", /ed_signature: is required/, (r) => delete r.deltas[0].ed_signature],
    ["a malformed signature", /ed_signature: must match/, (r) => (r.deltas[0].ed_signature = 'x"/>')],
    ["a malformed hash", /sha256: must match/, (r) => (r.deltas[0].sha256 = "abc")],
    ["an unknown field", /not allowed/, (r) => (r.deltas[0].note = "hi")],
  ])("refuses %s, and the Worker serves nothing", async (_name, reason, spoil) => {
    const { release } = await withDeltas(await channelKey(), 1003, [1002, 1001]);
    spoil(release);
    expect(validateChannelRecord(recordOf(release), RECORD_SCHEMA).join("\n")).toMatch(reason);

    const control = new MemoryStore();
    await seed(control, encode("feed"), { state: "active", highest_issued_build: 1003, release });
    const url = "https://updates.tangent.place/macos/nightly/arm64/appcast.xml";
    expect((await worker.fetch(new Request(url), { CONTROL: control.r2() })).status).toBe(500);
  });
});

describe("publishing deltas", () => {
  async function bootstrapped() {
    const control = new MemoryStore();
    const downloads = new MemoryStore();
    const key = await channelKey();
    const fetchImpl = network(control, downloads);
    const common = { control, channel: "nightly", arch: "arm64", edPublicKey: key.publicKey };
    await bootstrapChannel({
      ...common,
      feedBytes: await signed(key, appcast([])),
      highestIssuedBuild: 1000,
      confirmEmptyHistory: true,
      fetchImpl,
    });
    const publish = async (
      made: Awaited<ReturnType<typeof withDeltas>>,
      changes: Partial<Parameters<typeof publishRelease>[0]> = {},
    ) =>
      publishRelease({
        ...common,
        downloads,
        release: made.release,
        dmgBytes: made.dmg,
        deltaBytes: made.deltaBytes,
        feedBytes: await signed(key, appcast([made.release])),
        fetchImpl,
        ...changes,
      });
    return { control, downloads, key, fetchImpl, publish };
  }

  it("uploads each delta once, checks it and serves the feed and record that name it", async () => {
    const { downloads, key, fetchImpl, publish } = await bootstrapped();
    const made = await withDeltas(key, 1003, [1002, 1001]);
    const record = await publish(made);
    expect(record.release!.deltas).toEqual(made.release.deltas);
    for (const from of [1002, 1001]) {
      const stored = downloads.objects.get(deltaKey("nightly", 1003, "arm64", from))!;
      expect(stored.bytes).toEqual(made.deltaBytes.get(from));
      expect(stored.meta).toEqual({
        contentType: "application/octet-stream",
        cacheControl: "public, max-age=31536000, immutable",
      });
    }
    const feed = await fetchImpl("https://updates.tangent.place/macos/nightly/arm64/appcast.xml");
    expect(await feed.text()).toContain('sparkle:deltaFrom="1002"');
  });

  it("writes nothing while the live Worker is older than deltas", async () => {
    const { control, downloads, key, fetchImpl, publish } = await bootstrapped();
    const before = [new Map(control.objects), new Map(downloads.objects)];
    const oldWorker = async (url: string, init?: RequestInit) => {
      const response = await fetchImpl(url, init);
      const headers = new Headers(response.headers);
      headers.delete(DELTAS_HEADER);
      return new Response(response.body, { status: response.status, headers });
    };
    const made = await withDeltas(key, 1003, [1002]);
    await expect(publish(made, { fetchImpl: oldWorker })).rejects.toThrow(/Deploy release\/worker first/);
    expect([control.objects, downloads.objects]).toEqual(before);

    // The same Worker still takes a release without deltas.
    const plain = await makeRelease(key, 1003);
    const record = await publish(
      { ...plain, deltaBytes: new Map() } as typeof made,
      { fetchImpl: oldWorker },
    );
    expect(record.release!.deltas).toBeUndefined();
  });

  it.each<[string, RegExp, (deltaBytes: Map<number, Uint8Array>) => void]>([
    ["missing", /no file for the delta from 1002/, (files) => files.delete(1002)],
    ["changed", /SHA-256 differs/, (files) => (files.get(1002)![0] ^= 1)],
    ["cut short", /length differs/, (files) => files.set(1002, files.get(1002)!.slice(1))],
  ])("writes nothing when a delta file is %s", async (_name, reason, spoil) => {
    const { control, downloads, key, publish } = await bootstrapped();
    const made = await withDeltas(key, 1003, [1002, 1001]);
    const before = [new Map(control.objects), new Map(downloads.objects)];
    spoil(made.deltaBytes);
    await expect(publish(made)).rejects.toThrow(reason);
    expect([control.objects, downloads.objects]).toEqual(before);
  });

  it("refuses a delta signed with another key", async () => {
    const { downloads, key, publish } = await bootstrapped();
    const made = await withDeltas(key, 1003, [1002]);
    const stranger = await channelKey();
    made.release.deltas![0].ed_signature = await stranger.sign(made.deltaBytes.get(1002)!);
    await expect(publish(made)).rejects.toThrow(/EdDSA signature/);
    expect(downloads.objects.size).toBe(0);
  });

  it("goes on without deltas after a delta could not be delivered", async () => {
    const { control, downloads, key, fetchImpl, publish } = await bootstrapped();
    const made = await withDeltas(key, 1003, [1002]);
    const record = control.objects.get(recordKey("nightly", "arm64"));
    const failing = async (url: string, init?: RequestInit) =>
      url.endsWith(".delta") ? new Response(null, { status: 503 }) : fetchImpl(url, init);
    await expect(publish(made, { fetchImpl: failing })).rejects.toThrow(/returned 503/);
    expect(control.objects.get(recordKey("nightly", "arm64"))).toEqual(record);

    const { deltas: _dropped, ...release } = made.release;
    const published = await publish({ ...made, release }, { fetchImpl: failing });
    expect(published).toMatchObject({ state: "active", highest_issued_build: 1003 });
    expect(downloads.keys("releases/nightly/1003/")).toHaveLength(2);
  });
});
