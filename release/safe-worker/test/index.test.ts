import { beforeEach, describe, expect, it } from "vitest";

import { googleSafeBrowsing } from "../src/google";
import {
  type Env,
  handleRequest,
  LISTS_MEMORY_S,
  LONGEST_MEMORY_S,
  OUTAGE_MEMORY_S,
} from "../src/index";
import { bytesField, concat, durationField, fields, seconds, toBase64Url } from "../src/wire";

const text = (value: string) => new TextEncoder().encode(value);
const plain = (value: number | Uint8Array) => new TextDecoder().decode(value as Uint8Array);
const all = (message: Uint8Array, number: number) =>
  [...fields(message)].filter((field) => field.number === number).map(({ value }) => value as Uint8Array);

// What the browser asks for, in its order. Google publishes the first three.
const BROWSER_LISTS = ["se-4b", "mw-4b", "uws-4b", "mwb-4b", "mcrx-16b", "bi-4b", "csdda-32b"];
const UNSAFE = new Uint8Array([1, 2, 3, 4]);
const HARMLESS = new Uint8Array([9, 9, 9, 9]);

/** Google's side of the protocol, with one unsafe address. */
class FakeGoogle {
  requests: Request[] = [];
  mode: "up" | "error" | "refused" | "unreachable" = "up";
  cacheSeconds = 300;
  omitList = "";

  fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = new Request(input, init);
    this.requests.push(request);
    if (this.mode === "unreachable") throw new TypeError("network");
    if (this.mode === "error") return new Response("later", { status: 503 });
    if (this.mode === "refused" || request.headers.get("x-goog-api-key") !== "the-key") {
      return new Response("quota", { status: 429 });
    }
    const url = new URL(request.url);
    const asked = Uint8Array.from(
      atob(url.searchParams.get("$req")!.replaceAll("-", "+").replaceAll("_", "/")),
      (character) => character.charCodeAt(0),
    );
    if (url.pathname === "/v5/hashes:search") {
      const matches = all(asked, 1)
        .filter((prefix) => prefix.join() === UNSAFE.join())
        .map((prefix) => bytesField(1, bytesField(1, concat([prefix, new Uint8Array(28)]))));
      return new Response(concat([...matches, durationField(2, this.cacheSeconds)]) as Uint8Array<ArrayBuffer>);
    }
    const versions = all(asked, 2).map(plain);
    const lists = all(asked, 1).map(plain).filter((name) => name !== this.omitList).map((name) =>
      bytesField(1, concat([
        bytesField(1, text(name)),
        bytesField(2, text(`${name} after ${versions.join("+") || "nothing"}`)),
        durationField(6, 1800),
      ]))
    );
    return new Response(concat(lists) as Uint8Array<ArrayBuffer>);
  };
}

class FakeCache {
  entries = new Map<string, Response>();
  broken = false;
  async match(key: RequestInfo | URL) {
    if (this.broken) throw new Error("cache");
    return this.entries.get(String(key))?.clone();
  }
  async put(key: RequestInfo | URL, response: Response) {
    if (this.broken) throw new Error("cache");
    this.entries.set(String(key), response);
  }
}

let google: FakeGoogle;
let cache: FakeCache;
let now: number;
let allowed: boolean;
let counted: string[];

beforeEach(() => {
  google = new FakeGoogle();
  cache = new FakeCache();
  now = 1_000_000;
  allowed = true;
  counted = [];
});

async function send(path: string, init?: RequestInit): Promise<Response> {
  const waiting: Promise<unknown>[] = [];
  const env = {
    GOOGLE_API_KEY: "the-key",
    REQUEST_LIMIT: {
      async limit({ key }: { key: string }) {
        counted.push(key);
        return { success: allowed };
      },
    },
  } as Env;
  const response = await handleRequest(
    new Request(`https://safe.tangent.place${path}`, {
      ...init,
      headers: { "cf-connecting-ip": "192.0.2.7", "user-agent": "Tangent", cookie: "a=b" },
    }),
    env,
    { waitUntil: (promise) => void waiting.push(promise) },
    { source: googleSafeBrowsing(env.GOOGLE_API_KEY, google.fetch), cache, now: () => now },
  );
  await Promise.all(waiting);
  return response;
}

const query = (message: Uint8Array) => `?$req=${toBase64Url(message)}&$ct=application/x-protobuf`;
const search = (...prefixes: Uint8Array[]) =>
  send(`/v5/hashes:search${query(concat(prefixes.map((prefix) => bytesField(1, prefix))))}`);
const lists = (names = BROWSER_LISTS, versions: string[] = []) =>
  send(`/v5/hashLists:batchGet${query(concat([
    ...names.map((name) => bytesField(1, text(name))),
    ...versions.map((version) => bytesField(2, text(version))),
  ]))}`);
const body = async (response: Response) => new Uint8Array(await response.arrayBuffer());
const memory = (message: Uint8Array) => seconds(all(message, 2)[0]);

describe("asking about an address", () => {
  it("passes on what Google knows, with our key and nothing of the sender", async () => {
    const response = await search(UNSAFE);
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toBe("application/x-protobuf");
    const message = await body(response);
    expect(all(message, 1)).toHaveLength(1);
    expect(memory(message)).toBe(300);

    const [asked] = google.requests;
    expect([...asked.headers.keys()]).toEqual(["x-goog-api-key"]);
    expect(asked.url).not.toContain("the-key");
    expect(new URL(asked.url).origin).toBe("https://safebrowsing.googleapis.com");
  });

  it("answers the same question once more from the cache, for the time that is left", async () => {
    await search(UNSAFE, HARMLESS);
    now += 120_000;
    // The order and a repetition don't make it another question.
    const message = await body(await search(HARMLESS, UNSAFE, HARMLESS));
    expect(google.requests).toHaveLength(1);
    expect(all(message, 1)).toHaveLength(1);
    expect(memory(message)).toBe(180);

    now += 180_000;
    await search(UNSAFE, HARMLESS);
    expect(google.requests).toHaveLength(2);
  });

  it("never lets an answer live longer than Google's terms allow", async () => {
    google.cacheSeconds = 7 * 24 * 60 * 60;
    expect(memory(await body(await search(UNSAFE)))).toBe(LONGEST_MEMORY_S);
  });

  it("doesn't keep an answer that Google says is for now only", async () => {
    google.cacheSeconds = 0;
    expect(memory(await body(await search(UNSAFE)))).toBe(0);
    expect(cache.entries.size).toBe(0);
  });

  it.each(["error", "refused", "unreachable"] as const)(
    "says 'nothing known' for seconds, and keeps nothing, when Google is down (%s)",
    async (mode) => {
      google.mode = mode;
      const response = await search(UNSAFE);
      expect(response.status).toBe(200);
      const message = await body(response);
      expect(all(message, 1)).toHaveLength(0);
      expect(memory(message)).toBe(OUTAGE_MEMORY_S);
      expect(cache.entries.size).toBe(0);

      google.mode = "up";
      expect(all(await body(await search(UNSAFE)), 1)).toHaveLength(1);
    },
  );

  it("works without its cache", async () => {
    cache.broken = true;
    expect(all(await body(await search(UNSAFE)), 1)).toHaveLength(1);
  });
});

describe("news about the lists", () => {
  it("answers every list in the order asked, and asks Google only for the published ones", async () => {
    const message = await body(await lists());
    const answered = all(message, 1);
    expect(answered.map((list) => plain(all(list, 1)[0]))).toEqual(BROWSER_LISTS);

    const asked = new URL(google.requests[0].url).searchParams.get("$req")!;
    const names = all(Uint8Array.from(atob(asked.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0)), 1);
    expect(names.map(plain)).toEqual(["se-4b", "mw-4b", "uws-4b"]);

    // Google decides when the browser asks again: its wait is the shortest.
    const waits = answered.map((list) => seconds(all(list, 6)[0]));
    expect(waits.slice(0, 3)).toEqual([1800, 1800, 1800]);
    expect(Math.min(...waits)).toBe(1800);
    // The others say "no news": no version, no entries, no checksum.
    for (const list of answered.slice(3)) expect([...fields(list)].map(({ number }) => number)).toEqual([1, 6]);
  });

  it("keeps the order when a list of nobody's comes first", async () => {
    const message = await body(await lists(["mwb-4b", "se-4b"]));
    expect(all(message, 1).map((list) => plain(all(list, 1)[0]))).toEqual(["mwb-4b", "se-4b"]);
  });

  it("asks Google once for everybody who has the same version", async () => {
    await lists(BROWSER_LISTS, ["v1"]);
    await lists(BROWSER_LISTS, ["v1"]);
    expect(google.requests).toHaveLength(1);
    const other = await body(await lists(BROWSER_LISTS, ["v2"]));
    expect(google.requests).toHaveLength(2);
    expect(plain(all(all(other, 1)[0], 2)[0])).toBe("se-4b after v2");

    now += LISTS_MEMORY_S * 1000;
    await lists(BROWSER_LISTS, ["v1"]);
    expect(google.requests).toHaveLength(3);
  });

  it("tells the browser to come back later when Google is down", async () => {
    google.mode = "error";
    const response = await lists();
    expect(response.status).toBe(503);
    expect(cache.entries.size).toBe(0);
  });

  it("doesn't pass off a list Google left out as 'no news'", async () => {
    google.omitList = "mw-4b";
    expect((await lists()).status).toBe(503);
  });

  it("doesn't trouble Google for lists nobody publishes", async () => {
    expect((await lists(["mwb-4b"])).status).toBe(200);
    expect(google.requests).toHaveLength(0);
  });
});

describe("limits", () => {
  it("refuses a sender who asks too much, before asking Google", async () => {
    allowed = false;
    expect((await search(UNSAFE)).status).toBe(429);
    expect(counted).toEqual(["192.0.2.7"]);
    expect(google.requests).toHaveLength(0);
  });

  it.each([
    ["/", 404],
    ["/v5/hashList/se-4b", 404],
    ["/v5/hashes:search", 400],
    ["/v5/hashes:search?$req=&$ct=application/x-protobuf", 400],
    ["/v5/hashes:search?$req=CgQBAgME", 400],
    ["/v5/hashes:search?$req=***&$ct=application/x-protobuf", 400],
    // Three bytes instead of four, a cut-off message, another field.
    ["/v5/hashes:search?$req=CgMBAgM&$ct=application/x-protobuf", 400],
    ["/v5/hashes:search?$req=CgQB&$ct=application/x-protobuf", 400],
    ["/v5/hashes:search?$req=EgQBAgME&$ct=application/x-protobuf", 400],
    [`/v5/hashes:search?$req=${"A".repeat(9000)}&$ct=application/x-protobuf`, 400],
    [`/v5/hashLists:batchGet${query(bytesField(1, text("../key")))}`, 400],
    [`/v5/hashLists:batchGet${query(bytesField(2, text("v1")))}`, 400],
  ])("doesn't pass on what isn't the browser's (%s)", async (path, status) => {
    expect((await send(path)).status).toBe(status);
    expect(google.requests).toHaveLength(0);
  });

  it("only answers GET", async () => {
    expect((await send("/v5/hashes:search", { method: "POST" })).status).toBe(405);
  });
});
