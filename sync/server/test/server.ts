// Starts the server in Miniflare, or finds the one at SYNC_SERVER.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { build } from "esbuild";
import { Log, LogLevel, Miniflare, convertV4MiniflareOptions } from "miniflare";
import { Secrets } from "../src/secrets.ts";
import type { Stopped } from "../src/versions.ts";

export interface Answer { status: number; body: any; headers: Headers }
export interface Hooks { (name: string, input: object): Promise<any> }
/** `hasClock` is false for a server at SYNC_SERVER that has only the hook for emails. Its emails are real, so they take a while. */
export interface TestServer { url: string; hook: Hooks; hasClock: boolean; miniflare?: Miniflare; logs: string[]; stop(): Promise<void> }

const hooks = (url: string): Hooks => async (name, input) => {
  const headers = { authorization: `Bearer ${process.env.SYNC_HOOKS_KEY ?? ""}` };
  const response = await fetch(`${url}/${name}`, { method: "POST", headers, body: JSON.stringify(input) });
  assert.equal(response.status, 200, `the test hook ${name} failed: ${await response.clone().text()}`);
  return response.json();
};

class Collector extends Log {
  #lines: string[];
  constructor(lines: string[]) {
    super(LogLevel.INFO);
    this.#lines = lines;
  }
  override log(message: string) {
    this.#lines.push(message);
  }
}

/** `keep` is a folder for what the server stores, which otherwise ends with it. `real` starts the server as it would be deployed, without hooks, and with Miniflare's copy of Cloudflare's email service. */
export interface Options { real?: boolean; port?: number; storeLimit?: number; evenAnswer?: number; networkLimit?: number; secret?: string; secretCheck?: string; stopped?: Stopped[]; closed?: boolean; keep?: string }

/** The server to test: the one at SYNC_SERVER if that's set. */
export async function findServer(): Promise<TestServer> {
  const url = process.env.SYNC_SERVER?.replace(/\/$/, "");
  if (!url) return startServer();
  const at = process.env.SYNC_HOOKS ?? `${url}/test`;
  const { ok: hasClock } = await fetch(`${at}/clock`, { method: "POST", body: JSON.stringify({ ahead: 0 }) });
  return { url, hook: hooks(at), hasClock, logs: [], stop: async () => {} };
}

export async function startServer(options: Options = {}): Promise<TestServer> {
  const result = await build({
    entryPoints: [options.real ? "src/worker.ts" : "test/worker.ts"], bundle: true, write: false, format: "esm", target: "es2022", platform: "neutral",
    mainFields: ["module", "main"], conditions: ["workerd", "worker"], external: ["cloudflare:*", "node:*"],
  });
  const logs: string[] = [];
  const secret = options.secret ?? randomBytes(32).toString("hex");
  // The next read must reach the server and stay there until the browser
  // stops. Node owns the barriers across independent Worker request lifetimes.
  let entered = Promise.withResolvers<void>();
  let release = Promise.withResolvers<void>();
  const miniflare = new Miniflare(convertV4MiniflareOptions({
    host: "127.0.0.1", port: options.port ?? 0, cf: false,
    ...(options.keep && { resourcePersistencePath: options.keep }),
    handleStructuredLogs: ({ message }) => void logs.push(message),
    ...(options.real && { log: new Collector(logs) }),
    workers: [{
      name: "server", modules: true, script: result.outputFiles[0]!.text,
      compatibilityDate: "2026-12-08", compatibilityFlags: ["nodejs_compat"],
      durableObjects: {
        ACCOUNTS: { className: "AccountObject", useSQLite: true },
        ADDRESSES: { className: "AddressObject", useSQLite: true },
      },
      r2Buckets: ["BACKUPS"],
      serviceBindings: {
        READS: async request => {
          switch (new URL(request.url).pathname) {
            case "/test/hold-read": entered = Promise.withResolvers<void>(); release = Promise.withResolvers<void>(); break;
            case "/test/reading": await entered.promise; break;
            case "/entered": entered.resolve(); await release.promise; break;
            case "/test/release-read": release.resolve(); break;
            default: throw new Error("unknown read barrier");
          }
          return Response.json(true);
        },
      },
      workflows: { RESTORE: { name: "restore", className: "Restore" } },
      ...(options.real && { email: { send_email: [{ name: "EMAIL" }] } }),
      ratelimits: { NETWORK_LIMIT: { namespace_id: "1", simple: { limit: options.networkLimit ?? 1_000_000, period: 60 } } },
      bindings: {
        SERVER_SECRET: secret, SECRET_CHECK: options.secretCheck ?? (secret.length < 32 ? "" : new Secrets(secret).check()), EMAIL_FROM: "sync@example.com",
        STOPPED_VERSIONS: options.stopped ?? [], STORE_LIMIT_MB: options.storeLimit ?? 500, EVEN_ANSWER_MS: options.evenAnswer ?? 0,
        BACKUP_AFTER_MINUTES: 24 * 60, CLOSED: options.closed ?? false,
      },
    }],
  }));
  const url = (await miniflare.ready).origin;
  return { url, hook: hooks(`${url}/test`), hasClock: true, miniflare, logs, stop: () => miniflare.dispose() };
}
