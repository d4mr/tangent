import { describe, expect, it } from "vitest";

import { artifactKey, checkAppcast, recordKey, type ChannelRecord } from "../../channel-record.mjs";
import {
  PublishError,
  bootstrapChannel,
  haltChannel,
  publishRelease,
  readRecord,
} from "../../publisher.mjs";
import { MemoryStore, appcast, channelKey, encode, makeRelease, network } from "./fixtures";

const RECORD = recordKey("nightly", "arm64");
const clock = () => new Date("2026-12-15T12:00:00Z");

async function signed(key: Awaited<ReturnType<typeof channelKey>>, xml: Uint8Array) {
  const text = new TextDecoder().decode(xml).split("<!-- sparkle-signatures:")[0];
  const bytes = encode(text);
  return encode(
    `${text}<!-- sparkle-signatures:\nedSignature: ${await key.sign(bytes)}\nlength: ${bytes.length}\n-->\n`,
  );
}

async function bootstrapped() {
  const control = new MemoryStore();
  const downloads = new MemoryStore();
  const key = await channelKey();
  const fetchImpl = network(control, downloads);
  await bootstrapChannel({
    control,
    channel: "nightly",
    arch: "arm64",
    feedBytes: await signed(key, appcast([])),
    edPublicKey: key.publicKey,
    highestIssuedBuild: 1000,
    confirmEmptyHistory: true,
    fetchImpl,
    now: clock,
  });
  const publish = async (build: number, feed?: (r: any) => Uint8Array) => {
    const { release, dmg } = await makeRelease(key, build);
    return publishRelease({
      control,
      downloads,
      channel: "nightly",
      arch: "arm64",
      release,
      dmgBytes: dmg,
      feedBytes: await signed(key, feed ? feed(release) : appcast([release])),
      edPublicKey: key.publicKey,
      fetchImpl,
      now: clock,
    });
  };
  return { control, downloads, key, fetchImpl, publish };
}

const snapshot = (store: MemoryStore) => new Map(store.objects);

describe("operator publication", () => {
  it("bootstraps, publishes and serves the exact signed feed", async () => {
    const { control, downloads, fetchImpl, publish, key } = await bootstrapped();
    const feedFor = (r: any) => appcast([r]);
    const record = await publish(1001, feedFor);

    expect(record).toMatchObject({ revision: 2, state: "active", highest_issued_build: 1001 });
    const served = await fetchImpl("https://updates.tangent.place/macos/nightly/arm64/appcast.xml");
    expect(new Uint8Array(await served.arrayBuffer())).toEqual(
      await signed(key, feedFor(record.release)),
    );
    const dmg = downloads.objects.get(artifactKey("nightly", 1001, "arm64"))!;
    expect(dmg.meta).toEqual({
      contentType: "application/x-apple-diskimage",
      cacheControl: "public, max-age=31536000, immutable",
    });
    expect(control.keys("history/nightly/arm64/")).toHaveLength(2);
    expect((await readRecord(control, "nightly", "arm64"))!.record).toEqual(record);
  });

  it("bootstrap needs operator confirmation and never resets an existing record", async () => {
    const control = new MemoryStore();
    const args = {
      edPublicKey: (await channelKey()).publicKey,
      control,
      channel: "nightly",
      arch: "arm64",
      feedBytes: appcast([]),
      highestIssuedBuild: 0,
      fetchImpl: network(control, new MemoryStore()),
      now: clock,
    };
    await expect(bootstrapChannel({ ...args, confirmEmptyHistory: false })).rejects.toThrow(
      /confirmation/,
    );
    expect(control.objects.size).toBe(0);

    control.set(RECORD, encode("not json"));
    await expect(bootstrapChannel({ ...args, confirmEmptyHistory: true })).rejects.toThrow(
      /never resets/,
    );
    expect(control.objects.size).toBe(1);
  });

  it("refuses to publish to a channel with no record instead of inferring history", async () => {
    const control = new MemoryStore();
    const downloads = new MemoryStore();
    const key = await channelKey();
    const { release, dmg } = await makeRelease(key, 1);
    await expect(
      publishRelease({
        control,
        downloads,
        channel: "nightly",
        arch: "arm64",
        release,
        dmgBytes: dmg,
        feedBytes: await signed(key, appcast([release])),
        edPublicKey: key.publicKey,
        fetchImpl: network(control, downloads),
        now: clock,
      }),
    ).rejects.toThrow(/not bootstrapped/);
    expect(control.objects.size + downloads.objects.size).toBe(0);
  });

  it("rejects a build that is not above the highest issued build, writing nothing", async () => {
    const { control, downloads, publish } = await bootstrapped();
    const before = [snapshot(control), snapshot(downloads)];
    await expect(publish(1000)).rejects.toThrow(/not above highest issued build 1000/);
    expect([snapshot(control), snapshot(downloads)]).toEqual(before);
  });

  it("rejects a feed that disagrees with the record before uploading anything", async () => {
    const { control, downloads, publish } = await bootstrapped();
    const before = [snapshot(control), snapshot(downloads)];
    await expect(publish(1001, (r) => appcast([{ ...r, build: 1002 }]))).rejects.toThrow(PublishError);
    await expect(
      publish(1001, (r) =>
        appcast([r], "\n<sparkle:releaseNotesLink>https://x</sparkle:releaseNotesLink>"),
      ),
    ).rejects.toThrow(/embedded/);
    await expect(publish(1001, () => appcast([]))).rejects.toThrow(/exactly one item/);
    expect([snapshot(control), snapshot(downloads)]).toEqual(before);
  });

  it("rejects an otherwise valid feed signed with another key before any upload", async () => {
    const { control, downloads, key, fetchImpl } = await bootstrapped();
    const { release, dmg } = await makeRelease(key, 1001);
    await expect(
      publishRelease({
        control,
        downloads,
        channel: "nightly",
        arch: "arm64",
        release,
        dmgBytes: dmg,
        feedBytes: await signed(await channelKey(), appcast([release])),
        edPublicKey: key.publicKey,
        fetchImpl,
      }),
    ).rejects.toThrow(/feed signature/);
    expect(downloads.objects.size).toBe(0);
    expect(control.keys("history/")).toHaveLength(1);
  });

  it("rejects a DMG signed with another channel's key", async () => {
    const { control, downloads, key, fetchImpl } = await bootstrapped();
    const { release, dmg } = await makeRelease(await channelKey(), 1001);
    await expect(
      publishRelease({
        control,
        downloads,
        channel: "nightly",
        arch: "arm64",
        release,
        dmgBytes: dmg,
        feedBytes: await signed(key, appcast([release])),
        edPublicKey: key.publicKey,
        fetchImpl,
        now: clock,
      }),
    ).rejects.toThrow(/EdDSA signature/);
    expect(downloads.objects.size).toBe(0);
  });

  it("never overwrites an immutable artifact with different bytes", async () => {
    const { control, downloads, publish } = await bootstrapped();
    const objectKey = artifactKey("nightly", 1001, "arm64");
    downloads.set(objectKey, encode("someone else's bytes"));
    const recordBefore = control.objects.get(RECORD);
    await expect(publish(1001)).rejects.toThrow(/already exists with different bytes/);
    expect(new TextDecoder().decode(downloads.objects.get(objectKey)!.bytes)).toBe(
      "someone else's bytes",
    );
    expect(control.objects.get(RECORD)).toEqual(recordBefore);
  });

  it("a stale writer stops and leaves the winner's record in place", async () => {
    const { control, publish } = await bootstrapped();
    const winner = encode('{"winner":true}');
    control.beforePut = (key) => {
      if (key === RECORD) {
        control.beforePut = undefined;
        control.set(RECORD, winner);
      }
    };
    await expect(publish(1001)).rejects.toThrow(/stale writer/);
    expect(control.objects.get(RECORD)!.bytes).toEqual(winner);
  });

  it("resolves an ambiguous record write by reading it back", async () => {
    const { control, publish } = await bootstrapped();
    control.throwAfterPut = RECORD;
    const record = await publish(1001);
    expect((await readRecord(control, "nightly", "arm64"))!.record).toEqual(record);
  });

  it("halts by withholding the build, keeps the highest build, then recovers upward", async () => {
    const { control, fetchImpl, publish, key } = await bootstrapped();
    const bad = await publish(1001);
    const halted = await haltChannel({
      control,
      channel: "nightly",
      arch: "arm64",
      reason: "Crashes on launch",
      feedBytes: await signed(key, appcast([])),
      edPublicKey: key.publicKey,
      fetchImpl,
      now: clock,
    });
    expect(halted).toMatchObject({
      state: "halted",
      highest_issued_build: 1001,
      halt: { build: 1001, reason: "Crashes on launch" },
    });
    expect(halted.release).toBeUndefined();
    // The bad DMG is kept for evidence and in-flight downloads.
    expect((await fetchImpl(bad.release!.artifact.url)).status).toBe(200);

    await expect(publish(1001)).rejects.toThrow(/not above/);
    const fixed = await publish(1002);
    // bootstrap 1, publish 2, halt 3, fix 4; every revision kept in history.
    expect(fixed).toMatchObject({ state: "active", highest_issued_build: 1002, revision: 4 });
    expect(control.keys("history/nightly/arm64/")).toHaveLength(4);
  });

  it("halt refuses a feed that still offers the halted build", async () => {
    const { control, fetchImpl, publish, key } = await bootstrapped();
    const bad = await publish(1001);
    await expect(
      haltChannel({
        control,
        channel: "nightly",
        arch: "arm64",
        reason: "bad",
        feedBytes: await signed(key, appcast([bad.release!])),
        edPublicKey: key.publicKey,
        fetchImpl,
        now: clock,
      }),
    ).rejects.toThrow(PublishError);
    expect((await readRecord(control, "nightly", "arm64"))!.record.state).toBe("active");
  });

  it("halt can fall back to an older published build", async () => {
    const { control, fetchImpl, publish, key } = await bootstrapped();
    const good = await publish(1001);
    await publish(1002);
    const halted = await haltChannel({
      control,
      channel: "nightly",
      arch: "arm64",
      reason: "bad",
      fetchImpl,
      now: clock,
      feedBytes: await signed(key, appcast([good.release!])),
      fallback: good.release,
      edPublicKey: key.publicKey,
    });
    expect(halted).toMatchObject({ state: "halted", release: { build: 1001 }, halt: { build: 1002 } });
  });
});

describe("appcast structural checks", () => {
  const empty = { channel: "nightly", highest_issued_build: 5, state: "empty" } as ChannelRecord;
  it("requires the Sparkle feed signature block", () => {
    const unsigned = new TextDecoder()
      .decode(appcast([]))
      .replace(/<!-- sparkle-signatures:[\s\S]*$/, "");
    expect(checkAppcast(encode(unsigned), empty)).toContainEqual(
      expect.stringMatching(/feed signature block/),
    );
  });
  it("rejects invalid UTF-8", () => {
    expect(checkAppcast(new Uint8Array([0xff, 0xfe]), empty)).toEqual(["appcast: is not valid UTF-8"]);
  });
  it("accepts the empty feed for an empty record", () => {
    expect(checkAppcast(appcast([]), empty)).toEqual([]);
  });
});
