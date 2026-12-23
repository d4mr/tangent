import { bindings, defineConfig } from "cf/config";

// Passes the browser's Safe Browsing requests on to Google with our key, so
// that Google never sees who asks. README.md says how it is deployed.
export default defineConfig({
  worker: {
    name: "tangent-safe",
    compatibilityDate: "2026-07-30",
    entrypoint: "src/index.ts",
    // Its own domain and nothing else: no workers.dev or preview address.
    domains: ["safe.tangent.place"],
    workersDev: false,
    previewUrls: false,
    // No logs of any kind: an invocation log would keep the sender's address
    // and what was asked.
    observability: { enabled: false },
    env: {
      // Per sender, and generous: a whole office can share one address. Any
      // number that no other Worker of the account uses.
      REQUEST_LIMIT: bindings.rateLimit({ namespace: "31705", simple: { limit: 300, period: 60 } }),
      // A key of our own Google Cloud project, restricted to the Safe Browsing API.
      GOOGLE_API_KEY: bindings.secret(),
    },
  },
});
