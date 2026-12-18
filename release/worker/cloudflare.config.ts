import { bindings, defineConfig, triggers } from "cf/config";

// Serves Tangent's Sparkle appcasts and channel records as a read-only
// projection of the private R2 control bucket. See release/APPCAST.md.
// No KV: the channel record in R2 is the only pointer.
export default defineConfig({
  worker: {
    name: "tangent-updates",
    compatibilityDate: "2026-07-29",
    entrypoint: "src/index.ts",
    // Only the route below reaches it: no workers.dev or preview address.
    workersDev: false,
    previewUrls: false,
    // Every installed copy talks to this Worker, so its error rate is the
    // earliest signal that a release went wrong.
    observability: { enabled: true },
    triggers: [triggers.fetch({ pattern: "updates.tangent.place/macos/*", zone: "tangent.place" })],
    env: {
      // PRIVATE bucket holding channels/, feeds/ and history/. It must have no
      // public r2.dev URL or custom domain; only this Worker (read) and the
      // publisher's channel-scoped token (write) reach it.
      CONTROL: bindings.r2({ name: "tangent-release-control" }),
    },
  },
});
