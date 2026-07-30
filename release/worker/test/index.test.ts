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

function env(value: string | null) {
  return {
    MANIFESTS: {
      get: async () => value,
    } as unknown as KVNamespace,
  };
}

describe("release manifest projection", () => {
  it("serves a schema-valid manifest without adding another stale cache", async () => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env(JSON.stringify(validManifest)),
    );
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.json()).toEqual(validManifest);
  });

  it.each([
    ["unknown property", { ...validManifest, surprise: true }],
    ["invalid date-time", { ...validManifest, generated_at: "eventually" }],
    ["missing artifacts", (({ artifacts: _, ...rest }) => rest)(validManifest)],
  ])("fails closed for a schema-invalid manifest: %s", async (_name, manifest) => {
    const response = await worker.fetch(
      new Request("https://tangent.place/updates/stable.json"),
      env(JSON.stringify(manifest)),
    );
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({
      error: "stored manifest violates the release schema",
    });
  });
});
