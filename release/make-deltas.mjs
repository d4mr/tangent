#!/usr/bin/env node
/**
 * Makes Sparkle deltas from the last published builds to a finished disk image.
 * Runs offline from the feed: it publishes nothing and changes no record.
 *
 * A delta is an extra. Whatever goes wrong with one is written to deltas.json
 * under `skipped`, and the release goes on without it. Deltas are made one after
 * another, because each needs about 3 GB of memory, and every step has a limit.
 *
 * A delta is kept only if Sparkle's own tool turns the published old app into the
 * new one with it, the result passes codesign, and its signature verifies.
 */

import { execFile } from "node:child_process";
import {
  constants,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  rmdirSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";

import {
  ARCHES,
  CHANNELS,
  MAX_DELTAS,
  checkDeltas,
  deltaUrl,
  isChannel,
  sha256Hex,
  validateRelease,
  validateSchema,
} from "./channel-record.mjs";
import { RECORD_SCHEMA, verifyArtifactBytes } from "./publisher.mjs";

const ARCH = ARCHES[0];
const DOWNLOAD_LIMIT_MS = 10 * 60_000;
const CREATE_LIMIT_MS = 15 * 60_000;
const STEP_LIMIT_MS = 5 * 60_000;

const read = (path) => new Uint8Array(readFileSync(path));
const reasonOf = (error) => String(error?.message ?? error).trim();

/**
 * `previous` holds { name, release } for each older build, `release` being what
 * prepare-appcast.mjs wrote for it, or { name, error } for a file without one. `tools` runs the programs, see macTools().
 */
export async function makeDeltas({
  channel,
  image,
  previous,
  edPublicKey,
  output,
  cache,
  tools,
  fetchImpl = fetch,
  signal,
  log = () => {},
}) {
  const receipt = { channel, arch: ARCH, build: null, image_sha256: null, deltas: [], skipped: [] };
  const skip = (from, error) => {
    receipt.skipped.push({ from, reason: reasonOf(error) });
    log(`no delta from ${from}: ${reasonOf(error)}`);
  };
  mkdirSync(output, { recursive: true });

  let next;
  try {
    const bytes = read(image);
    receipt.image_sha256 = await sha256Hex(bytes);
    next = await tools.open(image);
    receipt.build = next.build;
    const target = { channel, arch: ARCH, build: next.build, artifact: { length: bytes.byteLength } };
    if (next.bundleId !== CHANNELS[channel].bundleId) {
      throw Error(`the new image holds ${next.bundleId}, not the ${channel} app`);
    }

    const older = [];
    for (const { name, release, error } of previous) {
      if (error !== undefined) {
        skip(name, error);
        continue;
      }
      const problems = validateSchema(release, RECORD_SCHEMA.$defs.release, RECORD_SCHEMA);
      if (problems.length === 0) {
        problems.push(...validateRelease(release, channel, ARCH, next.build - 1));
      }
      if (problems.length !== 0) skip(name, problems.join("; "));
      else if (older.some(({ build }) => build === release.build)) skip(name, "named twice");
      else older.push(release);
    }
    older.sort((a, b) => b.build - a.build);
    for (const { build } of older.splice(MAX_DELTAS)) {
      skip(build, `only the newest ${MAX_DELTAS} builds get one`);
    }

    for (const release of older) {
      if (signal?.aborted) break;
      try {
        receipt.deltas.push(await makeOne(release, target));
        log(`delta from ${release.build}: ${receipt.deltas.at(-1).length} bytes`);
      } catch (error) {
        skip(release.build, error);
      }
    }
  } catch (error) {
    skip("every build", error);
  } finally {
    await next?.close();
  }
  writeFileSync(join(output, "deltas.json"), JSON.stringify(receipt, null, 2) + "\n");
  return receipt;

  async function makeOne(release, target) {
    const old = await tools.open(await publishedImage(release));
    try {
      if (old.bundleId !== next.bundleId || old.build !== release.build) {
        throw Error(`its image holds ${old.bundleId} build ${old.build}`);
      }
      // An installed copy checks the delta with the key it was built with.
      if (old.edPublicKey !== edPublicKey) throw Error("that build has another update key");

      const url = deltaUrl(channel, target.build, ARCH, release.build);
      const file = join(output, basename(url));
      await tools.create(old.app, next.app, file);
      const bytes = read(file);
      const delta = {
        from_build: release.build,
        url,
        length: bytes.byteLength,
        sha256: await sha256Hex(bytes),
        ed_signature: "",
      };
      const problems = checkDeltas({ ...target, deltas: [delta] });
      if (problems.length !== 0) throw Error(problems.join("; "));
      await tools.tryOut(old.app, file);
      delta.ed_signature = await tools.sign(file);
      await verifyArtifactBytes(bytes, delta, edPublicKey, basename(file));
      return delta;
    } finally {
      await old.close();
    }
  }

  /** The disk image people installed, checked against its own release. */
  async function publishedImage(release) {
    const { url } = release.artifact;
    const file = join(cache, basename(url));
    let bytes;
    try {
      bytes = read(file);
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
      const limit = AbortSignal.timeout(DOWNLOAD_LIMIT_MS);
      const response = await fetchImpl(url, {
        signal: signal === undefined ? limit : AbortSignal.any([signal, limit]),
      });
      if (response.status !== 200) throw Error(`GET ${url} returned ${response.status}`);
      bytes = new Uint8Array(await response.arrayBuffer());
      await verifyArtifactBytes(bytes, release.artifact, edPublicKey, url);
      mkdirSync(cache, { recursive: true });
      writeFileSync(file, bytes);
      return file;
    }
    await verifyArtifactBytes(bytes, release.artifact, edPublicKey, file);
    return file;
  }
}

/** The real programs. `signArgs` names the key for Sparkle's sign_update. */
export function macTools({ sparkleBin, signArgs, signal }) {
  const run = async (program, args, limit = STEP_LIMIT_MS, stoppable = true) => {
    try {
      const { stdout } = await promisify(execFile)(program, args, {
        timeout: limit,
        killSignal: "SIGKILL",
        ...(stoppable ? { signal } : {}),
      });
      return stdout.trim();
    } catch (error) {
      const why = error.killed ? "stopped or took too long" : error.stderr?.trim() || error.message;
      throw Error(`${basename(program)}: ${why}`);
    }
  };
  const binaryDelta = join(sparkleBin, "BinaryDelta");
  return {
    async open(image) {
      const folder = mkdtempSync(join(tmpdir(), "tangent-delta-image."));
      const mount = join(folder, "mount");
      const close = async () => {
        for (let left = 3; left > 0; left -= 1) {
          try {
            await run("/usr/bin/hdiutil", ["detach", "-force", mount], STEP_LIMIT_MS, false);
            break;
          } catch {
            // Not attached, or busy for a moment.
            if (!(await run("/sbin/mount", [], STEP_LIMIT_MS, false)).includes(mount)) break;
            await sleep(1000);
          }
        }
        // Refuses a folder that is still a mount.
        try {
          rmdirSync(mount);
          rmSync(folder, { recursive: true });
        } catch {}
      };
      try {
        mkdirSync(mount);
        // An image that is open somewhere cannot be attached again. A clone can.
        const clone = join(folder, "image.dmg");
        copyFileSync(image, clone, constants.COPYFILE_FICLONE);
        await run("/usr/bin/hdiutil", [
          "attach", "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount, clone,
        ], STEP_LIMIT_MS, false);
        const apps = readdirSync(mount, { withFileTypes: true }).filter(
          (entry) => entry.isDirectory() && entry.name.endsWith(".app"),
        );
        if (apps.length !== 1) throw Error(`${basename(image)} holds ${apps.length} apps`);
        const app = join(mount, apps[0].name);
        const info = (key) =>
          run("/usr/bin/plutil", ["-extract", key, "raw", "-o", "-", join(app, "Contents/Info.plist")]);
        return {
          app,
          bundleId: await info("CFBundleIdentifier"),
          build: Number(await info("CFBundleVersion")),
          edPublicKey: await info("SUPublicEDKey"),
          close,
        };
      } catch (error) {
        await close();
        throw error;
      }
    },
    // Format 4 is what every Sparkle since 2.7 reads. Named, so that a newer tool
    // does not switch to a format that installed copies cannot apply.
    create: (from, to, file) =>
      run(binaryDelta, ["create", "--version", "4", from, to, file], CREATE_LIMIT_MS),
    async tryOut(from, file) {
      const folder = mkdtempSync(join(tmpdir(), "tangent-delta-result."));
      try {
        const app = join(folder, basename(from));
        // Fails unless every file, permission and link of the result matches the new app.
        await run(binaryDelta, ["apply", from, app, file]);
        await run("/usr/bin/codesign", ["--verify", "--deep", "--strict", app]);
      } finally {
        rmSync(folder, { recursive: true, force: true });
      }
    },
    sign: (file) => run(join(sparkleBin, "sign_update"), [...signArgs, "-p", file]),
  };
}

const USAGE = `usage:
  make-deltas.mjs --channel C --dmg NEW.dmg --previous release.json [--previous ...]
                  --ed-public-key B64 --sparkle-bin DIR --output DIR [--cache DIR]
                  (--account NAME | --ed-key-file FILE)
Writes DIR/deltas.json and the deltas it names. --cache holds the published images;
one that is missing there is downloaded.`;

async function main(argv) {
  const { values: v } = parseArgs({
    args: argv,
    options: {
      channel: { type: "string" },
      dmg: { type: "string" },
      previous: { type: "string", multiple: true, default: [] },
      "ed-public-key": { type: "string" },
      "sparkle-bin": { type: "string" },
      output: { type: "string" },
      cache: { type: "string" },
      account: { type: "string" },
      "ed-key-file": { type: "string" },
    },
  });
  if (
    !isChannel(v.channel) ||
    [v.dmg, v["ed-public-key"], v["sparkle-bin"], v.output].includes(undefined) ||
    (v.account === undefined) === (v["ed-key-file"] === undefined)
  ) {
    console.error(USAGE);
    return 2;
  }
  // Ctrl-C ends the running step; the images are still detached.
  const stop = new AbortController();
  for (const name of ["SIGINT", "SIGTERM"]) process.on(name, () => stop.abort());
  const { signal } = stop;
  const receipt = await makeDeltas({
    channel: v.channel,
    image: v.dmg,
    previous: v.previous.map((name) => {
      try {
        const json = JSON.parse(readFileSync(name, "utf8"));
        // A saved channel record works too: its release is what counts.
        return { name, release: json.release ?? json };
      } catch (error) {
        return { name, error };
      }
    }),
    edPublicKey: v["ed-public-key"],
    output: v.output,
    cache: v.cache ?? join(v.output, "published"),
    tools: macTools({
      sparkleBin: v["sparkle-bin"],
      signArgs: v.account === undefined ? ["--ed-key-file", v["ed-key-file"]] : ["--account", v.account],
      signal,
    }),
    signal,
    log: (line) => console.error(line),
  });
  console.log(JSON.stringify(receipt, null, 2));
  return signal.aborted ? 130 : 0;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (error) => {
      console.error(error);
      process.exit(1);
    },
  );
}
