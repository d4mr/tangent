import { describe, expect, it } from "vitest";

import worker from "../src/index";

const validManifest = {
  schema_version: 1,
  channel: "stable",
  generated_at: "2026-07-30T00:00:00Z",
  current: "1.2.3",
  artifacts: [{
    arch: "arm64",
    url: "https://updates.tangent.place/Tangent-1.2.3-arm64.dmg",
    size: 123,
    sha256: "a".repeat(64),
  }],
};

function env(values: Readonly<Record<string, string | null>>, reads: string[] = []) {
  return {
    MANIFESTS: {
      get: async (key: string) => {
        reads.push(key);
        return values[key] ?? null;
      },
    } as unknown as KVNamespace,
  };
}

describe("release manifest projection", () => {
  it("serves a schema-valid manifest without adding another stale cache", async () => {
    const reads: string[] = [];
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({ stable: JSON.stringify(validManifest) }, reads),
    );
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.json()).toEqual(validManifest);
    expect(reads).toEqual(["stable"]);
  });

  it("serves a support floor equal to the offered current release", async () => {
    const manifest = { ...validManifest, minimum: validManifest.current };
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({ stable: JSON.stringify(manifest) }),
    );
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(manifest);
  });

  it("fails closed when the support floor exceeds the offered release", async () => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({
        stable: JSON.stringify({ ...validManifest, minimum: "1.2.4" }),
      }),
    );
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({
      error: "stored manifest violates release policy",
    });
  });

  it.each([
    [
      "halted without a reason",
      { ...validManifest, halted: true },
    ],
    [
      "zero rollout",
      {
        ...validManifest,
        rollout: { fraction: 0, salt: "release-salt" },
      },
    ],
    [
      "duplicate architecture",
      {
        ...validManifest,
        artifacts: [
          validManifest.artifacts[0],
          {
            ...validManifest.artifacts[0],
            url: "https://updates.tangent.place/duplicate.dmg",
          },
        ],
      },
    ],
    [
      "non-HTTP artifact URL",
      {
        ...validManifest,
        artifacts: [{
          ...validManifest.artifacts[0],
          url: "file:///tmp/Tangent.dmg",
        }],
      },
    ],
  ])("fails closed for direct-KV release-policy bypass: %s", async (
    _name,
    manifest,
  ) => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({ stable: JSON.stringify(manifest) }),
    );
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({
      error: "stored manifest violates release policy",
    });
  });

  it("serves the valid boundary cases for every shared release rule", async () => {
    const manifest = {
      ...validManifest,
      halted: true,
      halted_reason: "Known bad release",
      rollout: { fraction: 0.01, salt: "release-salt" },
      artifacts: [
        validManifest.artifacts[0],
        {
          ...validManifest.artifacts[0],
          arch: "x86_64",
          url: "http://localhost/Tangent-x86_64.dmg",
        },
      ],
    };
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({ stable: JSON.stringify(manifest) }),
    );
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(manifest);
  });

  it("fails closed when the manifest stored under a channel key names another channel", async () => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({
        stable: JSON.stringify({ ...validManifest, channel: "beta" }),
      }),
    );
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({
      error: "stored manifest channel does not match requested channel",
    });
  });

  it.each([
    ["unknown property", { ...validManifest, surprise: true }],
    ["invalid date-time", { ...validManifest, generated_at: "eventually" }],
    ["missing artifacts", (({ artifacts: _, ...rest }) => rest)(validManifest)],
  ])("fails closed for a schema-invalid manifest: %s", async (_name, manifest) => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env({ stable: JSON.stringify(manifest) }),
    );
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({
      error: "stored manifest violates release policy",
    });
  });
});
