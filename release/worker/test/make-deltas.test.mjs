import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { checkDeltas } from "../../channel-record.mjs";
import { makeDeltas } from "../../make-deltas.mjs";
import { channelKey, makeRelease } from "./fixtures";

const NEW_BUILD = 1009;
const IMAGE = Buffer.from("the new image ".repeat(20));
const BUNDLE = "place.tangent.browser.nightly";

let folder, key, published, events, tools;

beforeEach(async () => {
  folder = mkdtempSync(join(tmpdir(), "tangent-make-deltas-test."));
  key = await channelKey();
  writeFileSync(join(folder, "new.dmg"), IMAGE);
  published = new Map();
  events = [];
  // Stands in for macTools(). An "app" is the name of the image it came from.
  tools = {
    async open(image) {
      const name = basename(image);
      const build = name === "new.dmg" ? NEW_BUILD : Number(/(\d+)\.dmg$/.exec(name)[1]);
      events.push(`open ${build}`);
      return {
        app: String(build),
        bundleId: BUNDLE,
        build,
        edPublicKey: key.publicKey,
        close: async () => void events.push(`close ${build}`),
      };
    },
    async create(from, to, file) {
      writeFileSync(file, `delta ${from} ${to}`);
    },
    async tryOut() {},
    sign: (file) => key.sign(new Uint8Array(readFileSync(file))),
  };
});
afterEach(() => rmSync(folder, { recursive: true, force: true }));

async function older(...builds) {
  const previous = [];
  for (const build of builds) {
    const { release, dmg } = await makeRelease(key, build);
    published.set(release.artifact.url, dmg);
    previous.push({ name: `release-${build}.json`, release });
  }
  return previous;
}

const make = (previous, changes = {}) =>
  makeDeltas({
    channel: "nightly",
    image: join(folder, "new.dmg"),
    previous,
    edPublicKey: key.publicKey,
    output: join(folder, "out"),
    cache: join(folder, "cache"),
    tools,
    fetchImpl: async (url) =>
      published.has(url) ? new Response(published.get(url)) : new Response(null, { status: 404 }),
    ...changes,
  });
const builds = (receipt) => receipt.deltas.map((delta) => delta.from_build);

describe("making deltas for a release", () => {
  it("makes one for each of the newest three builds, one after another", async () => {
    const receipt = await make(await older(1002, 1008, 1005, 1004));
    expect(builds(receipt)).toEqual([1008, 1005, 1004]);
    expect(receipt.skipped).toEqual([{ from: 1002, reason: "only the newest 3 builds get one" }]);
    expect(
      checkDeltas({
        channel: "nightly",
        arch: "arm64",
        build: NEW_BUILD,
        artifact: { length: IMAGE.length },
        deltas: receipt.deltas,
      }),
    ).toEqual([]);
    // Never two old images at once, and nothing stays open.
    expect(events).toEqual([
      "open 1009",
      ...["open 1008", "close 1008", "open 1005", "close 1005", "open 1004", "close 1004"],
      "close 1009",
    ]);
    expect(JSON.parse(readFileSync(join(folder, "out/deltas.json"), "utf8"))).toEqual(receipt);
  });

  it("downloads a published image once", async () => {
    const previous = await older(1008);
    await make(previous);
    published.clear();
    expect(builds(await make(previous))).toEqual([1008]);
  });

  const fail = (message) => async () => {
    throw Error(message);
  };
  it.each([
    ["BinaryDelta fails", /no memory/, () => (tools.create = failFor("1005", tools.create, "no memory"))],
    ["the result is not the new app", /hash/, () => (tools.tryOut = failFor("1005", tools.tryOut, "hash"))],
    [
      "signing fails",
      /no key/,
      () => {
        const { sign } = tools;
        tools.sign = (file) => (file.includes("from-1005") ? fail("no key")() : sign(file));
      },
    ],
    [
      "the signature is from another key",
      /EdDSA signature/,
      () => {
        const { sign } = tools;
        tools.sign = async (file) =>
          file.includes("from-1005") ? (await channelKey()).sign(new Uint8Array(1)) : sign(file);
      },
    ],
    [
      "the delta is over half the image",
      /at most half/,
      () => {
        const { create } = tools;
        tools.create = async (from, to, file) =>
          from === "1005" ? writeFileSync(file, IMAGE) : create(from, to, file);
      },
    ],
    [
      "the old image is gone",
      /returned 404/,
      () => published.delete([...published.keys()].find((url) => url.includes("1005"))),
    ],
    [
      "the old image was changed",
      /SHA-256 differs/,
      () => published.set([...published.keys()].find((url) => url.includes("1005")), Buffer.from("x")),
    ],
    [
      "the old build had another update key",
      /another update key/,
      () => {
        const { open } = tools;
        tools.open = async (image) => ({
          ...(await open(image)),
          ...(image.includes("1005") ? { edPublicKey: "other" } : {}),
        });
      },
    ],
    [
      "the old image holds another build",
      /holds .* build 7/,
      () => {
        const { open } = tools;
        tools.open = async (image) => ({
          ...(await open(image)),
          ...(image.includes("1005") ? { build: 7 } : {}),
        });
      },
    ],
  ])("goes on with the others when %s", async (_name, reason, spoil) => {
    const previous = await older(1008, 1005, 1004);
    spoil();
    const receipt = await make(previous);
    expect(builds(receipt)).toEqual([1008, 1004]);
    expect(receipt.skipped).toEqual([{ from: 1005, reason: expect.stringMatching(reason) }]);
    expect(events.filter((e) => e.startsWith("open"))).toHaveLength(
      events.filter((e) => e.startsWith("close")).length,
    );
  });

  function failFor(build, step, message) {
    return async (from, ...rest) => {
      if (from === build) throw Error(message);
      return step(from, ...rest);
    };
  }

  it("skips a release of another channel, a newer build, a repeated one and a broken file", async () => {
    const [good, newer] = await older(1008, 1010);
    const { release: stable } = await makeRelease(key, 1007, "stable");
    const receipt = await make([
      good,
      { ...good, name: "again.json" },
      { name: "stable.json", release: stable },
      newer,
      { name: "empty.json", release: {} },
      { name: "missing.json", error: Error("ENOENT: no such file") },
    ]);
    expect(builds(receipt)).toEqual([1008]);
    expect(receipt.skipped.map(({ from }) => from)).toEqual([
      "again.json",
      "stable.json",
      "release-1010.json",
      "empty.json",
      "missing.json",
    ]);
    expect(receipt.skipped.at(-1).reason).toBe("ENOENT: no such file");
  });

  it("writes a receipt without deltas when the new image cannot be opened", async () => {
    tools.open = fail("hdiutil: no mountable file systems");
    const receipt = await make(await older(1008));
    expect(receipt).toMatchObject({
      deltas: [],
      skipped: [{ from: "every build", reason: "hdiutil: no mountable file systems" }],
    });
    expect(readdirSync(join(folder, "out"))).toEqual(["deltas.json"]);
  });

  it("stops after the running delta when it is interrupted, and closes the images", async () => {
    const stop = new AbortController();
    tools.create = async () => {
      stop.abort();
      throw Error("BinaryDelta: stopped or took too long");
    };
    const receipt = await make(await older(1008, 1005), { signal: stop.signal });
    expect(receipt.deltas).toEqual([]);
    expect(events).toEqual(["open 1009", "open 1008", "close 1008", "close 1009"]);
  });
});
