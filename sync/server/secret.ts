// npm run secret -- <file>: makes the server's secret, or looks at one that exists, and prints its SECRET_CHECK.
// With an email address after the file it prints what that address is called on the server. README.md says what for.
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { Secrets } from "./src/secrets.ts";

const [file, email] = process.argv.slice(2);
if (!file) throw new Error("Say which file, outside of this repository");
if (!existsSync(file)) {
  if (email) throw new Error(`${file} doesn't exist`);
  writeFileSync(file, JSON.stringify({ SERVER_SECRET: randomBytes(32).toString("base64url") }), { mode: 0o600, flag: "wx" });
}
const secrets = new Secrets(JSON.parse(readFileSync(file, "utf8")).SERVER_SECRET);
console.log(email ? secrets.addressName(email) : `SECRET_CHECK: ${secrets.check()}`);
