// npm run -s backfill -- <server>: prints the ID of every account object of a server. Pasted into the dashboard, each of these accounts writes its row
// there. That's only needed once, for accounts from before there was a dashboard, or after its database was lost.
import { spawnSync } from "node:child_process";

const server = process.argv[2];
if (server !== "production" && server !== "staging") throw new Error("Say which server: production or staging");
const worker = `tangent-sync-server-${server}`;

/** `cf` prints the results, and separately a line that says where the next page starts. */
function cf<T>(...args: string[]): { results: T[]; next: string | undefined } {
  const { status, stdout, stderr } = spawnSync("npx", ["cf", "durable-objects", "namespaces", ...args, "--mode", server!], { encoding: "utf8" });
  if (status !== 0) throw new Error(`cf failed:\n${stderr || stdout}`);
  const info = /^result_info: (.+)$/m.exec(stderr)?.[1];
  return { results: JSON.parse(stdout), next: info && JSON.parse(info).cursor };
}

let namespace: string | undefined;
for (let page = 1; !namespace; page++) {
  const { results } = cf<{ id: string; script: string; class: string }>("list", "--per-page", "100", "--page", String(page));
  if (results.length === 0) throw new Error(`There is no ${worker} in this Cloudflare account`);
  namespace = results.find((each) => each.script === worker && each.class === "AccountObject")?.id;
}
for (let cursor: string | undefined; ; ) {
  const { results, next } = cf<{ id: string; hasStoredData: boolean }>("objects", "list", "--id", namespace, "--limit", "1000", ...(cursor ? ["--cursor", cursor] : []));
  for (const { id, hasStoredData } of results) if (hasStoredData) console.log(id);
  if (!next || results.length === 0) break;
  cursor = next;
}
