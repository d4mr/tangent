import { bindings, exports, triggers } from "cf/config";
import * as entrypoint from "./worker.ts" with { type: "cf-worker" };

const name = "tangent-sync-mailbox";
const domain = "inbox-stg.tangent.place";

/** `npx cf deploy --mode mailbox` */
export const mailbox = {
  worker: {
    name,
    entrypoint,
    compatibilityDate: "2026-12-08",
    observability: { logs: { enabled: true, invocationLogs: false } },
    domains: [domain],
    workersDev: false,
    // With plus addressing, so test+anything@ arrives here as well.
    triggers: [triggers.email({ addresses: [`test@${domain}`] })],
    exports: { Inbox: exports.durableObject({ storage: "sqlite" }), Outbox: exports.worker() },
    env: { INBOX: bindings.durableObject({ worker: name, exportName: "Inbox" }), KEY: bindings.secret() },
  },
};
