import { bindings, defineConfig, triggers } from "cf/config";

// Takes in crash reports and deletes them after 90 days. A Worker of its own,
// so that the public update feeds (release/worker) never get a path to them.
// README.md says how it is deployed.
export default defineConfig({
  worker: {
    name: "tangent-crash-ingest",
    compatibilityDate: "2026-07-30",
    entrypoint: "src/index.ts",
    // Its own domain and nothing else: no workers.dev or preview address.
    // A route would need a wildcard, because Crashpad may add a query.
    domains: ["crash.tangent.place"],
    workersDev: false,
    previewUrls: false,
    // Invocation logs would keep the sender's address. The Worker's own lines
    // are fixed words without any data.
    observability: { logs: { enabled: true, invocationLogs: false } },
    // Deletion and repair, in small pages. One run stays below 50 D1 queries.
    triggers: [triggers.scheduled({ schedule: "* * * * *" })],
    env: {
      // PRIVATE and in the EU. Never give it an r2.dev address or a domain.
      MINIDUMPS: bindings.r2({ name: "tangent-crash-minidumps", jurisdiction: "eu" }),
      CRASH_INDEX: bindings.d1({ name: "tangent-crash-index", jurisdiction: "eu" }),
      // Per sender. Any number that no other Worker of the account uses.
      UPLOAD_LIMIT: bindings.rateLimit({ namespace: "31704", simple: { limit: 10, period: 60 } }),
      RETENTION_DAYS: bindings.text("90"),
      MINIDUMP_DATA_LOCATION: bindings.text("eu"),
      // Until all three are set, every upload is answered with 503.
      PRIVACY_POLICY_VERSION: bindings.text("not-set"),
      ABUSE_CONTROLS_ACKNOWLEDGED: bindings.text("not-set"),
      CRASH_REPORTING_ENABLED: bindings.text("not-set"),
    },
  },
});
