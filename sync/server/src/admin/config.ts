import { bindings } from "cf/config";
import * as entrypoint from "./worker.ts" with { type: "cf-worker" };

/** What the dashboard has to know of the server that it belongs to. */
interface Server { name: string; admin: { name: string; domain: string; database: string } }

/** `npx cf deploy --mode admin`, or `admin-staging`. README.md says what has to be there first. */
export const admin = ({ name, admin }: Server, storeLimit: number) => ({
  worker: {
    name: admin.name,
    entrypoint,
    compatibilityDate: "2026-12-08",
    compatibilityFlags: ["nodejs_compat"],
    domains: [admin.domain],
    // Access only guards the domain.
    workersDev: false,
    previewUrls: false,
    observability: { logs: { enabled: true, invocationLogs: false } },
    env: {
      ACCOUNTS: bindings.durableObject({ worker: name, exportName: "AccountObject" }),
      ADMIN_DB: bindings.d1({ name: admin.database }),
      STORE_LIMIT_MB: bindings.json(storeLimit),
      ACCESS_TEAM_DOMAIN: bindings.secret(),
      ACCESS_AUD: bindings.secret(),
    },
  },
});
