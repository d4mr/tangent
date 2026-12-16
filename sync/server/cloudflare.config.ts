import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./src/worker.ts" with { type: "cf-worker" };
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
  /** Any number that no other Worker of the Cloudflare account uses. */
  limitNumber: string;
  /** For emergencies. README.md says how. */
  stopped: Stopped[];
}

/** The servers that `--mode` can name. No account or secret belongs in this file. README.md says where they go. */
const SERVERS: Record<string, Server> = {
  staging: {
    name: "tangent-sync-server-staging",
    domain: "sync-stg.tangent.place",
    from: "sync@sync-stg.tangent.place",
    secretCheck: "7uPVLqXZKAZ45pln",
    limitNumber: "31702",
    stopped: [],
  },
};

/** After a server's name in `--mode`: its emails go straight to the test mailbox, and one network can make the calls of many. */
const TESTING = "-testing";

export default defineConfig(({ mode = "" }) => {
  if (mode === "mailbox") return mailbox;
  const testing = mode === `staging${TESTING}`;
  const server = SERVERS[testing ? mode.slice(0, -TESTING.length) : mode];
  if (!server) throw new Error(`Say which server, with --mode and one of: ${Object.keys(SERVERS).join(", ")}, staging${TESTING}, mailbox`);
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
      },
      env: {
        ACCOUNTS: bindings.durableObject({ worker: server.name, exportName: "AccountObject" }),
        ADDRESSES: bindings.durableObject({ worker: server.name, exportName: "AddressObject" }),
        EMAIL: testing
          ? bindings.worker({ worker: mailbox.worker.name, exportName: "Outbox" })
          : bindings.sendEmail({ allowedSenderAddresses: [server.from] }),
        NETWORK_LIMIT: bindings.rateLimit({ namespace: server.limitNumber, simple: { limit: testing ? 600 : 60, period: 60 } }),
        SERVER_SECRET: bindings.secret(),
        SECRET_CHECK: bindings.text(server.secretCheck),
        EMAIL_FROM: bindings.text(server.from),
        STOPPED_VERSIONS: bindings.json<Stopped[]>(server.stopped),
        STORE_LIMIT_MB: bindings.json(500),
        EVEN_ANSWER_MS: bindings.json(700),
      },
    },
  };
});
