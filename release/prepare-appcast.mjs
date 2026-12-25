// Offline. The operator signs the resulting XML with Sparkle 2.11 sign_update.
import { readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";
import {
  CHANNELS,
  artifactUrl,
  checkDeltas,
  createAppcast,
  isChannel,
  validateSchema,
} from "./channel-record.mjs";
import { RECORD_SCHEMA } from "./publisher.mjs";

const { values: v } = parseArgs({
  options: Object.fromEntries(
    [
      "channel",
      "output",
      "receipt",
      "manifest",
      "signature",
      "notes",
      "secant",
      "chromium",
      "minimum-os",
      "release",
      "deltas",
    ].map((k) => [k, { type: "string" }]),
  ),
});
if (!isChannel(v.channel) || !v.output?.endsWith(".xml"))
  throw Error("Expected --channel and --output file.xml");
let release, notes;
if (v.receipt) {
  if (!v.release || !v.notes || !v.signature || !v.manifest) throw Error("Incomplete release inputs");
  const read = (file) => JSON.parse(readFileSync(file, "utf8"));
  const r = read(v.receipt),
    m = read(v.manifest);
  if (
    r.state !== "locally_verified_candidate_not_published" ||
    r.channel !== v.channel ||
    r.arch !== "arm64" ||
    r.version !== m.current ||
    m.channel !== r.channel ||
    !r.sparkle_enabled ||
    m.artifacts.length !== 1 ||
    m.artifacts[0].arch !== r.arch
  )
    throw Error("Expected matching verified package and Sparkle-enabled receipt");
  const build = Number(r.cf_bundle_version);
  const artifact = m.artifacts[0];
  release = {
    channel: r.channel,
    arch: r.arch,
    bundle_id: CHANNELS[r.channel].bundleId,
    display_version: r.version,
    build,
    minimum_os: v["minimum-os"],
    created_at: m.generated_at,
    source: { tangent: r.source_commit, secant: v.secant, chromium: v.chromium },
    artifact: {
      url: artifactUrl(r.channel, build, r.arch),
      length: artifact.size,
      sha256: artifact.sha256,
      ed_signature: readFileSync(v.signature, "utf8").trim(),
    },
  };
  if (v.deltas) {
    // make-deltas.mjs may have found none that work. Then the release goes out without.
    const made = read(v.deltas);
    if (made.deltas.length !== 0) {
      if (made.channel !== r.channel || made.build !== build || made.image_sha256 !== artifact.sha256)
        throw Error("The deltas were made for another image. Make them again or leave out --deltas");
      release.deltas = made.deltas;
    }
  }
  const problems = validateSchema(release, RECORD_SCHEMA.$defs.release, RECORD_SCHEMA);
  if (!problems.length) problems.push(...checkDeltas(release));
  if (problems.length) throw Error(problems.join("\n"));
  notes = readFileSync(v.notes, "utf8");
} else if (Object.keys(v).length !== 2) throw Error("Empty feeds take only --channel and --output");
const xml = createAppcast(v.channel, release, notes);
if (release) writeFileSync(v.release, JSON.stringify(release, null, 2) + "\n", { flag: "wx" });
writeFileSync(v.output, xml, { flag: "wx" });
