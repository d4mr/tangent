import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./src/worker.ts" with { type: "cf-worker" };
import type { Stopped } from "./src/versions.ts";

// No account, address or secret belongs in this file. README.md says where they go.
const name = "tangent-sync-server";

export default defineConfig({
  worker: {
    name,
    entrypoint,
    compatibilityDate: "2026-12-08",
    compatibilityFlags: ["nodejs_compat"],
    // Invocation logs would keep the address of every call with its query. The server's own log lines have no personal data.
    observability: { logs: { enabled: true, invocationLogs: false } },
    exports: {
      AccountObject: exports.durableObject({ storage: "sqlite" }),
      AddressObject: exports.durableObject({ storage: "sqlite" }),
    },
    env: {
      ACCOUNTS: bindings.durableObject({ worker: name, exportName: "AccountObject" }),
      ADDRESSES: bindings.durableObject({ worker: name, exportName: "AddressObject" }),
      EMAIL: bindings.sendEmail(),
      NETWORK_LIMIT: bindings.rateLimit({ namespace: "31701", simple: { limit: 60, period: 60 } }),
      SERVER_SECRET: bindings.secret(),
      // `npm run secret` prints it. Nothing works with any other secret.
      SECRET_CHECK: bindings.text(""),
      EMAIL_FROM: bindings.text("sync@example.com"),
      // For emergencies. README.md says how.
      STOPPED_VERSIONS: bindings.json<Stopped[]>([]),
      STORE_LIMIT_MB: bindings.json(500),
      EVEN_ANSWER_MS: bindings.json(700),
    },
  },
});
