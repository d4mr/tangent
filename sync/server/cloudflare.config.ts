import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./src/worker.ts" with { type: "cf-worker" };
import { admin } from "./src/admin/config.ts";
import { mailbox } from "./test/mailbox/config.ts";
import type { Stopped } from "./src/versions.ts";

interface Server {
  name: string;
  /** Where the apps find it. */
  domain: string;
  /** Must be at a domain that's set up for sending. */
  from: string;
  /** `npm run secret` prints it. Nothing works with any other secret. */
  secretCheck: string;
  /** The bucket for its backups. Nothing else belongs in it. */
  bucket: string;
  /** The dashboard, which is a Worker of its own, and the D1 database that it reads. */
  admin: { name: string; domain: string; database: string };
  /** Any number that no other Worker of the Cloudflare account uses. */
  limitNumber: string;
  /** For emergencies. README.md says how. */
  stopped: Stopped[];
  /** Answers no calls, while everything is being restored. */
  closed: boolean;
}

/** The servers that `--mode` can name. No account or secret belongs in this file. README.md says where they go. */
const SERVERS: Record<string, Server> = {
  staging: {
    name: "tangent-sync-server-staging",
    domain: "sync-stg.tangent.place",
    from: "sync@sync-stg.tangent.place",
    secretCheck: "7uPVLqXZKAZ45pln",
    bucket: "tangent-sync-backups-staging",
    admin: { name: "tangent-sync-admin-staging", domain: "admin-stg.tangent.place", database: "tangent-sync-admin-staging" },
    limitNumber: "31702",
    stopped: [],
    closed: false,
  },
  production: {
    name: "tangent-sync-server-production",
    domain: "sync.tangent.place",
    from: "sync@sync.tangent.place",
    secretCheck: "w_clWWArYOmz0SLS",
    bucket: "tangent-sync-backups-production",
    admin: { name: "tangent-sync-admin-production", domain: "admin.tangent.place", database: "tangent-sync-admin-production" },
    limitNumber: "31703",
    stopped: [],
    closed: false,
  },
};

/**
 * After a server's name in `--mode`: its emails go straight to the test mailbox, one network can make the calls of many, and backups are written
 * after a minute.
 */
const TESTING = "-testing";
/** The dashboards, by what `--mode` calls them. */
const ADMINS: Record<string, Server> = { admin: SERVERS.production!, "admin-staging": SERVERS.staging! };
const STORE_LIMIT_MB = 500;

export default defineConfig(({ mode = "" }) => {
  if (mode === "mailbox") return mailbox;
  if (Object.hasOwn(ADMINS, mode)) return admin(ADMINS[mode]!, STORE_LIMIT_MB);
  const testing = mode === `staging${TESTING}`;
  const server = SERVERS[testing ? mode.slice(0, -TESTING.length) : mode];
  if (!server) throw new Error(`Say which server, with --mode and one of: ${Object.keys(SERVERS).join(", ")}, staging${TESTING}, mailbox, ${Object.keys(ADMINS).join(", ")}`);
  return {
    worker: {
      name: server.name,
      entrypoint,
      compatibilityDate: "2026-12-08",
      compatibilityFlags: ["nodejs_compat"],
      domains: [server.domain],
      workersDev: false,
      // Invocation logs would keep the address of every call with its query. The server's own log lines have no personal data.
      observability: { logs: { enabled: true, invocationLogs: false } },
      exports: {
        AccountObject: exports.durableObject({ storage: "sqlite" }),
        AddressObject: exports.durableObject({ storage: "sqlite" }),
        Restore: exports.workflow({ name: `${server.name}-restore` }),
      },
      env: {
        ACCOUNTS: bindings.durableObject({ worker: server.name, exportName: "AccountObject" }),
        ADDRESSES: bindings.durableObject({ worker: server.name, exportName: "AddressObject" }),
        BACKUPS: bindings.r2({ name: server.bucket }),
        ADMIN_DB: bindings.d1({ name: server.admin.database }),
        EMAIL: testing
          ? bindings.worker({ worker: mailbox.worker.name, exportName: "Outbox" })
          : bindings.sendEmail({ allowedSenderAddresses: [server.from] }),
        NETWORK_LIMIT: bindings.rateLimit({ namespace: server.limitNumber, simple: { limit: testing ? 600 : 60, period: 60 } }),
        SERVER_SECRET: bindings.secret(),
        SECRET_CHECK: bindings.text(server.secretCheck),
        EMAIL_FROM: bindings.text(server.from),
        STOPPED_VERSIONS: bindings.json<Stopped[]>(server.stopped),
        STORE_LIMIT_MB: bindings.json(STORE_LIMIT_MB),
        BACKUP_AFTER_MINUTES: bindings.json(testing ? 1 : 24 * 60),
        CLOSED: bindings.json(server.closed),
        EVEN_ANSWER_MS: bindings.json(700),
      },
    },
  };
});
