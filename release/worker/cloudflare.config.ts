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
      // One row per answered feed request, so we can see how many copies are
      // in use. Rows hold no address. See "Counting update checks" in
      // release/APPCAST.md.
      CHECKS: bindings.analyticsEngineDataset({ name: "tangent_update_checks" }),
      // Random value that keys the copy token (a hash of the install ID a
      // copy sends). Nobody keeps a copy of it. Setting a new one gives every
      // copy a new token, so counts over a week or a month start again.
      CHECK_TOKEN_KEY: bindings.secret(),
      // PostHog project key (the public one that only writes events). Each
      // check by Tangent's updater becomes an `update_check` event there.
      POSTHOG_API_KEY: bindings.secret(),
    },
  },
});
