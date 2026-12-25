/**
 * The one validity gateway for Tangent channel records and signed appcasts.
 *
 * Shared, dependency-free and Web-Crypto-only, so the serving Worker and the
 * operator publisher (release/publisher.mjs) run the SAME rules. The record
 * schema is release/manifest.schema.json; this module adds the cross-field
 * rules it cannot express and the key/URL derivations both sides must agree
 * on. See release/APPCAST.md for the authority ledger.
 */

export const CHANNELS = Object.freeze({
  nightly: Object.freeze({
    bundleId: "place.tangent.browser.nightly",
    dmgName: "Tangent-Nightly",
  }),
  stable: Object.freeze({
    bundleId: "place.tangent.browser",
    dmgName: "Tangent",
  }),
});
export const ARCHES = Object.freeze(["arm64"]);
export const MINIMUM_MACOS_MAJOR = 14;
/** A release names at most this many deltas, newest starting build first. */
export const MAX_DELTAS = 3;
/** The Worker states its MAX_DELTAS here. One without the header refuses a record with deltas. */
export const DELTAS_HEADER = "x-tangent-max-deltas";
export const DOWNLOAD_ORIGIN = "https://downloads.tangent.place";
export const UPDATES_ORIGIN = "https://updates.tangent.place";
const SPARKLE_NS = "http://www.andymatuschak.org/xml-namespaces/sparkle";

export function isChannel(value) {
  return typeof value === "string" && Object.hasOwn(CHANNELS, value);
}
export function isArch(value) {
  return typeof value === "string" && ARCHES.includes(value);
}

export const recordKey = (channel, arch) => `channels/${channel}/${arch}.json`;
export const feedKey = (channel, arch, sha256) => `feeds/${channel}/${arch}/${sha256}.xml`;
export const historyKey = (channel, arch, revision, sha256) =>
  `history/${channel}/${arch}/${String(revision).padStart(10, "0")}-${sha256}.json`;
export const artifactKey = (channel, build, arch) =>
  `releases/${channel}/${build}/${arch}/${CHANNELS[channel].dmgName}-${build}.dmg`;
export const artifactUrl = (channel, build, arch) =>
  `${DOWNLOAD_ORIGIN}/${artifactKey(channel, build, arch)}`;
export const deltaKey = (channel, build, arch, fromBuild) =>
  `releases/${channel}/${build}/${arch}/${CHANNELS[channel].dmgName}-${build}-from-${fromBuild}.delta`;
export const deltaUrl = (channel, build, arch, fromBuild) =>
  `${DOWNLOAD_ORIGIN}/${deltaKey(channel, build, arch, fromBuild)}`;
export const appcastUrl = (channel, arch) => `${UPDATES_ORIGIN}/macos/${channel}/${arch}/appcast.xml`;
export const releaseJsonUrl = (channel, arch) =>
  `${UPDATES_ORIGIN}/macos/${channel}/${arch}/release.json`;

export async function sha256Hex(bytes) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Generic validator for the JSON-Schema subset used by manifest.schema.json. */
export function validateSchema(value, schema, root = schema, path = "$") {
  if (typeof schema.$ref === "string") {
    const match = /^#\/\$defs\/([A-Za-z0-9_]+)$/.exec(schema.$ref);
    if (match === null || root.$defs?.[match[1]] === undefined) {
      throw new Error(`unsupported schema $ref ${schema.$ref}`);
    }
    return validateSchema(value, root.$defs[match[1]], root, path);
  }
  const problems = [];
  const problem = (message) => problems.push(`${path}: ${message}`);
  if ("const" in schema && value !== schema.const) {
    problem(`must equal ${JSON.stringify(schema.const)}`);
  }
  if (Array.isArray(schema.enum) && !schema.enum.includes(value)) {
    problem(`must be one of ${schema.enum.map((v) => JSON.stringify(v)).join(", ")}`);
  }
  if (schema.type !== undefined && !matchesType(value, schema.type)) {
    problem(`must be ${schema.type}`);
    return problems;
  }
  if (schema.type === "object") {
    for (const name of schema.required ?? []) {
      if (!Object.hasOwn(value, name)) problems.push(`${path}.${name}: is required`);
    }
    for (const [name, child] of Object.entries(value)) {
      const childSchema = Object.hasOwn(schema.properties ?? {}, name)
        ? schema.properties[name]
        : undefined;
      if (childSchema === undefined) {
        if (schema.additionalProperties === false) {
          problems.push(`${path}.${name}: additional property is not allowed`);
        }
        continue;
      }
      problems.push(...validateSchema(child, childSchema, root, `${path}.${name}`));
    }
  }
  if (schema.type === "array") {
    if (schema.minItems !== undefined && value.length < schema.minItems) {
      problem(`must contain at least ${schema.minItems} item(s)`);
    }
    // Stop here: an oversized list is not walked.
    if (schema.maxItems !== undefined && value.length > schema.maxItems) {
      problem(`must contain at most ${schema.maxItems} item(s)`);
      return problems;
    }
    value.forEach((item, index) => {
      problems.push(...validateSchema(item, schema.items ?? {}, root, `${path}[${index}]`));
    });
  }
  if (typeof value === "string") {
    if (schema.minLength !== undefined && value.trim().length < schema.minLength) {
      problem(`must contain at least ${schema.minLength} non-blank character(s)`);
    }
    if (schema.pattern !== undefined && !new RegExp(schema.pattern).test(value)) {
      problem(`must match ${schema.pattern}`);
    }
    if (schema.format === "date-time" && !isRfc3339DateTime(value)) {
      problem("must be an RFC 3339 date-time");
    }
    if (schema.format === "uri" && !isAbsoluteUri(value)) {
      problem("must be an absolute URI");
    }
  }
  if (typeof value === "number") {
    if (schema.minimum !== undefined && value < schema.minimum) {
      problem(`must be at least ${schema.minimum}`);
    }
    if (schema.maximum !== undefined && value > schema.maximum) {
      problem(`must be at most ${schema.maximum}`);
    }
  }
  return problems;
}

/** Schema + cross-field rules. Empty array means safe to serve. */
export function validateChannelRecord(record, schema) {
  const problems = validateSchema(record, schema);
  if (problems.length !== 0) return problems;
  const { channel, arch, state, release, halt } = record;
  const highest = record.highest_issued_build;

  if (record.feed.key !== feedKey(channel, arch, record.feed.sha256)) {
    problems.push(`$.feed.key: must be ${feedKey(channel, arch, record.feed.sha256)}`);
  }
  if (state === "empty" && (release !== undefined || halt !== undefined)) {
    problems.push("$.state: an empty channel carries neither release nor halt");
  }
  if (state === "active") {
    if (release === undefined) problems.push("$.release: is required when active");
    if (halt !== undefined) problems.push("$.halt: is not allowed when active");
    if (release !== undefined && release.build !== highest) {
      problems.push(`$.release.build: an active release must be the highest issued build ${highest}`);
    }
  }
  if (state === "halted") {
    if (halt === undefined) {
      problems.push("$.halt: is required when halted");
    } else {
      if (halt.build > highest) {
        problems.push("$.halt.build: cannot exceed highest_issued_build");
      }
      if (release !== undefined && release.build >= halt.build) {
        problems.push("$.release.build: a halted channel's fallback must predate the halted build");
      }
    }
  }
  if (release !== undefined) problems.push(...validateRelease(release, channel, arch, highest));
  return problems;
}

export function validateRelease(release, channel, arch, highest) {
  const problems = [];
  if (release.channel !== channel) problems.push("$.release.channel: does not match record");
  if (release.arch !== arch) problems.push("$.release.arch: does not match record");
  if (release.bundle_id !== CHANNELS[channel].bundleId) {
    problems.push(`$.release.bundle_id: ${channel} must be ${CHANNELS[channel].bundleId}`);
  }
  if (release.build > highest) {
    problems.push("$.release.build: cannot exceed highest_issued_build");
  }
  const expectedUrl = artifactUrl(channel, release.build, arch);
  if (release.artifact.url !== expectedUrl) {
    problems.push(`$.release.artifact.url: must be the immutable ${expectedUrl}`);
  }
  if (Number(release.minimum_os.split(".")[0]) < MINIMUM_MACOS_MAJOR) {
    problems.push(`$.release.minimum_os: must be at least ${MINIMUM_MACOS_MAJOR}.0`);
  }
  problems.push(...checkDeltas(release));
  return problems;
}

/**
 * The rule for `release.deltas`, beyond its schema: older builds only, each once,
 * newest first, at the derived URL, and at most half the full image. A copy that
 * cannot use its delta downloads the full image after it, so a big one costs more
 * than it saves.
 */
export function checkDeltas(release) {
  const problems = [];
  let newer = release.build;
  (release.deltas ?? []).forEach((delta, index) => {
    const at = `$.release.deltas[${index}]`;
    if (delta.from_build >= newer) {
      problems.push(`${at}.from_build: must be below ${newer}`);
    }
    newer = delta.from_build;
    const expectedUrl = deltaUrl(release.channel, release.build, release.arch, delta.from_build);
    if (delta.url !== expectedUrl) {
      problems.push(`${at}.url: must be the immutable ${expectedUrl}`);
    }
    if (delta.length * 2 > release.artifact.length) {
      problems.push(`${at}.length: must be at most half the full image`);
    }
  });
  return problems;
}

// Tangent accepts one fixed XML dialect. Reconstruct the whole document,
// including the URL and enclosure, so comments, duplicate elements, alternate
// namespaces or external entities cannot change what Sparkle sees.
export function createAppcast(channel, release, notes = "") {
  if (!isChannel(channel)) throw Error("Invalid channel");
  const escaped = notes.trim().replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  if (release && (!escaped || escaped.length > 32000 || /[\x00-\x08\x0b-\x1f]/.test(escaped)))
    throw Error("Expected plain text release notes");
  return render(channel, release, escaped);
}

function render(channel, r, escaped) {
  const item = r
    ? `    <item>
      <title>Tangent ${r.display_version}</title>
      <pubDate>${new Date(r.created_at).toUTCString()}</pubDate>
      <sparkle:version>${r.build}</sparkle:version>
      <sparkle:shortVersionString>${r.display_version}</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>${r.minimum_os}</sparkle:minimumSystemVersion>
${channel === "stable" ? "      <sparkle:phasedRolloutInterval>86400</sparkle:phasedRolloutInterval>\n" : ""}      <description sparkle:format="plain-text">${escaped}</description>
      <enclosure url="${r.artifact.url}" length="${r.artifact.length}" type="application/octet-stream" sparkle:edSignature="${r.artifact.ed_signature}"/>
${renderDeltas(r)}    </item>
`
    : "";
  return `<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="${SPARKLE_NS}">
  <channel>
    <title>Tangent</title>
    <sparkle:bundleIdentifier>${CHANNELS[channel].bundleId}</sparkle:bundleIdentifier>
${item}  </channel>
</rss>
`;
}

function renderDeltas(r) {
  if (r.deltas === undefined) return "";
  const enclosures = r.deltas.map(
    (d) =>
      `        <enclosure url="${d.url}" sparkle:deltaFrom="${d.from_build}" length="${d.length}" type="application/octet-stream" sparkle:edSignature="${d.ed_signature}"/>\n`,
  );
  return `      <sparkle:deltas>\n${enclosures.join("")}      </sparkle:deltas>\n`;
}

export function checkAppcast(bytes, record) {
  if (bytes.length > 256 * 1024) return ["appcast: too large"];
  let xml;
  try {
    xml = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return ["appcast: is not valid UTF-8"];
  }
  const trailer = xml.indexOf("<!-- sparkle-signatures:");
  if (trailer < 0) return ["appcast: missing feed signature block"];
  const content = xml.slice(0, trailer);
  if (content.includes("<sparkle:releaseNotesLink")) return ["appcast: notes must be embedded"];
  const notes =
    /<description sparkle:format="plain-text">([^<]*)<\/description>/.exec(content)?.[1] ?? "";
  if (record.release && !notes.trim()) return ["appcast: expected exactly one item with release notes"];
  if (
    /&(?!amp;|lt;|gt;)|[\x00-\x08\x0b-\x1f]/.test(notes) ||
    content !== render(record.channel, record.release, notes)
  )
    return ["appcast: XML differs from the approved channel, build or enclosure"];
  return [];
}

function matchesType(value, type) {
  switch (type) {
    case "object":
      return value !== null && typeof value === "object" && !Array.isArray(value);
    case "array":
      return Array.isArray(value);
    case "string":
      return typeof value === "string";
    case "integer":
      return Number.isSafeInteger(value);
    case "number":
      return typeof value === "number" && Number.isFinite(value);
    case "boolean":
      return typeof value === "boolean";
    default:
      throw new Error(`unsupported schema type: ${String(type)}`);
  }
}

function isRfc3339DateTime(value) {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.exec(
    value,
  );
  if (m === null || !Number.isFinite(Date.parse(value))) return false;
  const [, year, month, day, hour, minute, second] = m.map(Number);
  if (month < 1 || month > 12 || hour > 23 || minute > 59 || second > 59) return false;
  return new Date(Date.UTC(year, month - 1, day)).getUTCDate() === day;
}

function isAbsoluteUri(value) {
  try {
    return new URL(value).protocol.length > 1;
  } catch {
    return false;
  }
}
