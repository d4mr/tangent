// npm run secret -- <file>: makes the server's secret, or looks at one that exists, and prints its SECRET_CHECK.
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { Secrets } from "./src/secrets.ts";

const file = process.argv[2];
if (!file) throw new Error("Say which file, outside of this repository");
if (!existsSync(file)) writeFileSync(file, JSON.stringify({ SERVER_SECRET: randomBytes(32).toString("base64url") }), { mode: 0o600, flag: "wx" });
console.log(`SECRET_CHECK: ${new Secrets(JSON.parse(readFileSync(file, "utf8")).SERVER_SECRET).check()}`);
