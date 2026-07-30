#!/usr/bin/env node

import { readFile } from "node:fs/promises";

import { validateSchema } from "../release/manifest-schema-validator.mjs";

if (process.argv.length !== 3) {
  console.error("usage: validate-release-manifest-schema.mjs SCHEMA < MANIFEST");
  process.exit(2);
}

try {
  const [schemaText, manifestText] = await Promise.all([
    readFile(process.argv[2], "utf8"),
    new Response(process.stdin).text(),
  ]);
  const problems = validateSchema(
    JSON.parse(manifestText),
    JSON.parse(schemaText),
  );
  process.stdout.write(`${JSON.stringify(problems)}\n`);
  process.exitCode = problems.length === 0 ? 0 : 1;
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 2;
}
