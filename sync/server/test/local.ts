// npm run local: a server on this computer for trying out clients. It sends no emails: read them at /test/mail.
// It keeps everything in memory, or in the folder SYNC_KEEP, with the secret that belongs to it. Only for made-up accounts.
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { startServer } from "./server.ts";

const keep = process.env.SYNC_KEEP && resolve(process.env.SYNC_KEEP);
let secret: string | undefined;
if (keep) {
  mkdirSync(keep, { recursive: true });
  const file = join(keep, "secret");
  if (!existsSync(file)) writeFileSync(file, randomBytes(32).toString("hex"));
  secret = readFileSync(file, "utf8");
}
const { url } = await startServer({ port: Number(process.env.PORT ?? 8787), ...(keep && { keep, secret }) });
console.log(`The sync server runs at ${url}. Emails to an address:\ncurl ${url}/test/mail -d '{"to": "ada@example.com"}'`);
