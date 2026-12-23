/**
 * Receives Crashpad's multipart upload, stores the minidump in private R2, and
 * records a deliberately small operational index in D1.
 *
 * A minidump is not "just diagnostics": stacks and copied memory can contain
 * URLs, form contents, tokens, document fragments, and other user data. That is
 * why this Worker does not turn on when bindings happen to exist. Five explicit
 * settings (collection enabled, published policy version, retention,
 * resource location, and abuse controls) are the activation gateway. They gate
 * taking reports in. Deleting them on time depends on none of them: switching
 * collection off must never keep old reports.
 *
 * Authority and failure shape:
 *   - R2 owns bytes.
 *   - D1 owns searchable metadata and transition state.
 *   - Ingest is INSERT/claim prepared -> R2 put -> R2 HEAD -> UPDATE stored.
 *   - Retention is claim retiring -> R2 delete -> R2 HEAD -> D1 delete.
 *   - Both transitions use D1 generations as exact cross-system receipts.
 *
 * A failure before R2 leaves a harmless prepared row. A failure after R2 leaves
 * a recoverable prepared row; an identical Crashpad retry or the scheduled
 * reconciler verifies the object and finalizes it. The service never answers
 * 2xx until D1 says "stored", so partial success cannot look complete.
 *
 * Anyone can post here, so what they can cost is bounded twice: uploads per
 * minute from one address (counted by Cloudflare, stored nowhere here), and
 * reports and bytes per day from everyone (one D1 row a day, claimed before
 * anything is stored).
 */

export interface Env {
  MINIDUMPS: R2Bucket;
  CRASH_INDEX: D1Database;
  UPLOAD_LIMIT: RateLimit;
  CRASH_REPORTING_ENABLED: string;
  PRIVACY_POLICY_VERSION: string;
  RETENTION_DAYS: string;
  MINIDUMP_DATA_LOCATION: string;
  ABUSE_CONTROLS_ACKNOWLEDGED: string;
}

interface PrivacyConfig {
  policyVersion: string;
  retentionDays: number;
  dataLocation: string;
}

interface ParsedCrash {
  bytes: Uint8Array;
  sha256: string;
  sha256Bytes: ArrayBuffer;
  metadata: Record<string, string>;
}

interface CrashRow {
  report_id: string;
  received_at: string;
  last_received_at: string;
  object_key: string;
  state: "prepared" | "stored" | "retiring";
  transition_generation: number;
  dump_size: number;
  dump_sha256: string;
  occurrence_count: number;
  product: string | null;
  version: string | null;
  process_type: string | null;
  platform: string | null;
  channel: string | null;
  privacy_policy_version: string;
  expires_at: string;
}

interface MaintenanceCursor {
  job: "retention" | "reconcile_prepared";
  generation: string;
  eligible_before: string;
  active_after: string;
  cursor_value: string;
  cursor_report_id: string;
}

export interface MaintenancePage {
  selected: number;
  complete: boolean;
}

export interface MaintenanceResult {
  retention: MaintenancePage;
  reconciliation: MaintenancePage;
}

const MAX_WIRE_BYTES = 25 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES = 21 * 1024 * 1024;
const MAX_MINIDUMP_BYTES = 20 * 1024 * 1024;
// Crashpad sends every crash key as a field of its own, and the browser
// process has far more than a hundred. All but INDEX_FIELDS are dropped here.
const MAX_FORM_FIELDS = 1024;
const MAX_FIELD_BYTES = 64 * 1024;
const MAX_METADATA_BYTES = 1024 * 1024;
// What the app and the privacy page promise.
const MAX_RETENTION_DAYS = 90;
const DATA_LOCATION = "eu";
/** What one day may bring in, from everyone together. */
export const DAILY_LIMIT = { reports: 3_000, bytes: 3 * 1024 ** 3 } as const;
// Worst case per scheduled invocation:
//   retention:     5 cursor/page queries + 8 * 4 row queries = 37
//   reconciliation: 5 cursor/page queries + 3 * 2 row queries = 11
// Total: 48 when both overlapping-cursor verifications fire, leaving two
// queries of headroom below D1 Free's limit of 50.
const RETENTION_BATCH_SIZE = 8;
const RECONCILE_BATCH_SIZE = 3;
const MINIDUMP_FIELD = "upload_file_minidump";
const NOT_SET = "not-set";

// Crashpad may submit hundreds of annotations. Index only fields useful for
// version/process triage; accepting a form field is not permission to persist
// it. In particular URL, GUID/client ID, command line, and arbitrary crash keys
// remain only inside the minidump and are never copied into D1.
const INDEX_FIELDS: Record<string, keyof Pick<
  CrashRow,
  "product" | "version" | "process_type" | "platform" | "channel"
>> = {
  prod: "product",
  ver: "version",
  ptype: "process_type",
  plat: "platform",
  channel: "channel",
};

export const SQL = {
  // Atomic: of two uploads racing for the last place, one changes no row.
  admit: `INSERT INTO crash_intake (day, reports, bytes) VALUES (?1, 1, ?2)
    ON CONFLICT (day) DO UPDATE
    SET reports = reports + 1, bytes = bytes + ?2
    WHERE reports < ?3 AND bytes + ?2 <= ?4`,
  prepare: `INSERT OR IGNORE INTO crash_reports (
    report_id, received_at, last_received_at, object_key, state, dump_size,
    dump_sha256, occurrence_count, product, version, process_type, platform,
    channel, privacy_policy_version, expires_at
  ) VALUES (?, ?, ?, ?, 'prepared', ?, ?, 1, ?, ?, ?, ?, ?, ?, ?)`,
  select: "SELECT * FROM crash_reports WHERE dump_sha256 = ?",
  claimUpload: `UPDATE crash_reports
    SET state = 'prepared',
        transition_generation = transition_generation + 1,
        last_received_at = MAX(last_received_at, ?)
    WHERE dump_sha256 = ?
      AND state IN ('prepared', 'stored')
      AND expires_at > ?`,
  incrementOccurrence: `UPDATE crash_reports
    SET occurrence_count = occurrence_count + 1
    WHERE dump_sha256 = ?
      AND state IN ('prepared', 'stored')
      AND expires_at > ?`,
  finalize: `UPDATE crash_reports SET state = 'stored'
    WHERE dump_sha256 = ? AND state = 'prepared'`,
  expired: `SELECT * FROM crash_reports
    WHERE expires_at <= ?
      AND (
        state IN ('stored', 'retiring')
        OR (state = 'prepared' AND last_received_at <= ?)
      )
      AND (
        expires_at > ?
        OR (expires_at = ? AND report_id > ?)
      )
    ORDER BY expires_at, report_id
    LIMIT ?`,
  claimRetention: `UPDATE crash_reports
    SET state = 'retiring',
        transition_generation = transition_generation + 1
    WHERE report_id = ?
      AND state = ?
      AND transition_generation = ?
      AND expires_at <= ?
      AND (state != 'prepared' OR last_received_at <= ?)`,
  prepared: `SELECT * FROM crash_reports
    WHERE state = 'prepared'
      AND last_received_at <= ?
      AND expires_at > ?
      AND (
        last_received_at > ?
        OR (last_received_at = ? AND report_id > ?)
      )
    ORDER BY last_received_at, report_id
    LIMIT ?`,
  removePrepared: `DELETE FROM crash_reports
    WHERE report_id = ?
      AND state = 'prepared'
      AND transition_generation = ?`,
  removeRetiring: `DELETE FROM crash_reports
    WHERE report_id = ?
      AND state = 'retiring'
      AND transition_generation = ?`,
  cursorInit: `INSERT OR IGNORE INTO crash_maintenance_cursors (
      job, generation, eligible_before, active_after,
      cursor_value, cursor_report_id
    ) VALUES (?, ?, ?, ?, '', '')`,
  cursorSelect: `SELECT * FROM crash_maintenance_cursors WHERE job = ?`,
  cursorAdvance: `UPDATE crash_maintenance_cursors
    SET cursor_value = ?, cursor_report_id = ?
    WHERE job = ? AND generation = ?
      AND (
        cursor_value < ?
        OR (cursor_value = ? AND cursor_report_id < ?)
      )`,
  cursorComplete: `DELETE FROM crash_maintenance_cursors
    WHERE job = ? AND generation = ?`,
} as const;

class HttpError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

function jsonError(status: number, code: string): Response {
  return new Response(JSON.stringify({ error: code }), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function assertPrivacyConfig(env: Env): PrivacyConfig {
  const unresolved: string[] = [];
  const requireDecision = (name: keyof Env): string => {
    const value = String(env[name] ?? "").trim();
    if (!value || value.includes(NOT_SET)) {
      unresolved.push(name);
    }
    return value;
  };

  const enabled = requireDecision("CRASH_REPORTING_ENABLED");
  const policyVersion = requireDecision("PRIVACY_POLICY_VERSION");
  const retentionText = requireDecision("RETENTION_DAYS");
  const dataLocation = requireDecision("MINIDUMP_DATA_LOCATION");
  const abuseControls = requireDecision("ABUSE_CONTROLS_ACKNOWLEDGED");

  if (unresolved.length > 0) {
    throw new HttpError(
      503,
      "collection_not_configured",
      `settings are not set: ${unresolved.join(", ")}`,
    );
  }
  if (enabled !== "true") {
    throw new HttpError(
      503,
      "crash_reporting_disabled",
      "crash collection is not enabled",
    );
  }
  if (abuseControls !== "true") {
    throw new HttpError(
      503,
      "abuse_controls_not_acknowledged",
      "edge rate limiting and budget alarms are not acknowledged",
    );
  }

  const retentionDays = Number(retentionText);
  if (
    !Number.isInteger(retentionDays) ||
    retentionDays < 1 ||
    retentionDays > MAX_RETENTION_DAYS
  ) {
    throw new HttpError(
      503,
      "invalid_retention_policy",
      `RETENTION_DAYS must be an integer from 1 to ${MAX_RETENTION_DAYS}`,
    );
  }

  if (dataLocation !== DATA_LOCATION) {
    throw new HttpError(
      503,
      "invalid_data_location",
      `MINIDUMP_DATA_LOCATION must be ${DATA_LOCATION}`,
    );
  }

  return { policyVersion, retentionDays, dataLocation };
}

async function readLimited(
  stream: ReadableStream<Uint8Array> | null,
  limit: number,
  code: string,
): Promise<Uint8Array> {
  if (stream === null) {
    throw new HttpError(400, "empty_body", "request body is required");
  }
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) {
        break;
      }
      size += value.byteLength;
      if (size > limit) {
        await reader.cancel();
        throw new HttpError(413, code, `body exceeds ${limit} bytes`);
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const result = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) {
    result.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return result;
}

async function decodeBody(request: Request): Promise<Uint8Array> {
  const contentLength = request.headers.get("content-length");
  if (contentLength !== null) {
    const declared = Number(contentLength);
    if (!Number.isFinite(declared) || declared < 0) {
      throw new HttpError(400, "invalid_content_length", "invalid content-length");
    }
    if (declared > MAX_WIRE_BYTES) {
      throw new HttpError(413, "wire_body_too_large", "wire body is too large");
    }
  }

  const wire = await readLimited(
    request.body,
    MAX_WIRE_BYTES,
    "wire_body_too_large",
  );
  const encoding = (request.headers.get("content-encoding") ?? "identity")
    .trim()
    .toLowerCase();
  if (encoding === "identity" || encoding === "") {
    if (wire.byteLength > MAX_DECOMPRESSED_BYTES) {
      throw new HttpError(
        413,
        "decompressed_body_too_large",
        "multipart body is too large",
      );
    }
    return wire;
  }
  if (encoding !== "gzip") {
    throw new HttpError(
      415,
      "unsupported_content_encoding",
      "only identity and gzip are accepted",
    );
  }

  let decoded: ReadableStream<Uint8Array>;
  try {
    decoded = new Blob([wire])
      .stream()
      .pipeThrough(new DecompressionStream("gzip"));
  } catch {
    throw new HttpError(400, "invalid_gzip", "gzip body could not be decoded");
  }
  try {
    return await readLimited(
      decoded,
      MAX_DECOMPRESSED_BYTES,
      "decompressed_body_too_large",
    );
  } catch (error) {
    if (error instanceof HttpError) {
      throw error;
    }
    throw new HttpError(400, "invalid_gzip", "gzip body could not be decoded");
  }
}

function hex(bytes: ArrayBuffer): string {
  return [...new Uint8Array(bytes)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

async function parseCrashpad(request: Request): Promise<ParsedCrash> {
  const contentType = request.headers.get("content-type") ?? "";
  if (!contentType.toLowerCase().startsWith("multipart/form-data;")) {
    throw new HttpError(
      415,
      "expected_multipart",
      "Crashpad must send multipart/form-data",
    );
  }

  const body = await decodeBody(request);
  let form: FormData;
  try {
    form = await new Response(body, {
      headers: { "content-type": contentType },
    }).formData();
  } catch {
    throw new HttpError(400, "invalid_multipart", "multipart body is invalid");
  }

  let minidump: File | null = null;
  let fields = 0;
  let metadataBytes = 0;
  const metadata: Record<string, string> = {};
  for (const [name, value] of form.entries()) {
    fields += 1;
    if (fields > MAX_FORM_FIELDS) {
      throw new HttpError(413, "too_many_fields", "too many multipart fields");
    }
    if (value instanceof File) {
      if (name !== MINIDUMP_FIELD || minidump !== null) {
        // Crashpad can support attachments, but Tangent has made no privacy
        // decision to collect them. Rejecting is safer than silently retaining.
        throw new HttpError(
          400,
          "attachments_not_allowed",
          "only the single minidump file is accepted",
        );
      }
      minidump = value;
      continue;
    }

    const fieldBytes = new TextEncoder().encode(value).byteLength;
    metadataBytes += fieldBytes;
    if (fieldBytes > MAX_FIELD_BYTES || metadataBytes > MAX_METADATA_BYTES) {
      throw new HttpError(413, "metadata_too_large", "metadata is too large");
    }
    const indexKey = INDEX_FIELDS[name];
    if (indexKey !== undefined) {
      metadata[indexKey] = value.slice(0, 256);
    }
  }

  if (minidump === null) {
    throw new HttpError(400, "minidump_missing", `${MINIDUMP_FIELD} is required`);
  }
  if (minidump.size === 0 || minidump.size > MAX_MINIDUMP_BYTES) {
    throw new HttpError(
      413,
      "minidump_size_invalid",
      "minidump is empty or too large",
    );
  }

  const bytes = new Uint8Array(await minidump.arrayBuffer());
  if (
    bytes.byteLength < 4 ||
    bytes[0] !== 0x4d ||
    bytes[1] !== 0x44 ||
    bytes[2] !== 0x4d ||
    bytes[3] !== 0x50
  ) {
    throw new HttpError(400, "invalid_minidump", "minidump magic is not MDMP");
  }
  const sha256Bytes = await crypto.subtle.digest("SHA-256", bytes);
  return { bytes, sha256: hex(sha256Bytes), sha256Bytes, metadata };
}

async function limitSender(request: Request, env: Env): Promise<void> {
  const key = request.headers.get("cf-connecting-ip") ?? "unknown";
  const { success } = await env.UPLOAD_LIMIT.limit({ key });
  if (!success) {
    throw new HttpError(429, "too_many_uploads", "one address sends too much");
  }
}

/** Claims this report's place in today's intake, before anything is stored. */
async function admit(env: Env, size: number): Promise<void> {
  const day = new Date().toISOString().slice(0, 10);
  const claimed = await env.CRASH_INDEX
    .prepare(SQL.admit)
    .bind(day, size, DAILY_LIMIT.reports, DAILY_LIMIT.bytes)
    .run();
  if (claimed.meta.changes !== 1) {
    // Worth an alarm: either a very bad release or somebody's nonsense.
    console.error("crash_daily_limit_reached");
    throw new HttpError(429, "daily_limit_reached", "today's intake is full");
  }
}

function objectMatches(row: CrashRow, object: R2Object | null): boolean {
  return object !== null &&
    object.size === row.dump_size &&
    object.customMetadata?.sha256 === row.dump_sha256 &&
    object.customMetadata?.report_id === row.report_id;
}

async function finalizeStored(env: Env, row: CrashRow): Promise<void> {
  const result = await env.CRASH_INDEX
    .prepare(SQL.finalize)
    .bind(row.dump_sha256)
    .run();
  if (!result.success) {
    throw new Error("D1 finalize failed");
  }
  const receipt = await env.CRASH_INDEX
    .prepare(SQL.select)
    .bind(row.dump_sha256)
    .first<CrashRow>();
  if (receipt?.state !== "stored") {
    throw new Error("D1 did not receipt stored state");
  }
}

async function storeCrash(
  parsed: ParsedCrash,
  env: Env,
  privacy: PrivacyConfig,
): Promise<string> {
  const now = new Date();
  const receivedAt = now.toISOString();
  const expiresAt = new Date(
    now.getTime() + privacy.retentionDays * 86_400_000,
  ).toISOString();
  const reportId = parsed.sha256;
  const datePrefix = receivedAt.slice(0, 10).replaceAll("-", "/");
  const objectKey = `minidumps/${datePrefix}/${reportId}.dmp`;

  const prepared = await env.CRASH_INDEX.prepare(SQL.prepare).bind(
    reportId,
    receivedAt,
    receivedAt,
    objectKey,
    parsed.bytes.byteLength,
    parsed.sha256,
    parsed.metadata.product ?? null,
    parsed.metadata.version ?? null,
    parsed.metadata.process_type ?? null,
    parsed.metadata.platform ?? null,
    parsed.metadata.channel ?? null,
    privacy.policyVersion,
    expiresAt,
  ).run();
  if (!prepared.success) {
    throw new Error("D1 prepare failed");
  }
  const inserted = prepared.meta.changes === 1;
  if (!inserted) {
    const claimed = await env.CRASH_INDEX
      .prepare(SQL.claimUpload)
      .bind(receivedAt, parsed.sha256, receivedAt)
      .run();
    if (!claimed.success) {
      throw new Error("D1 duplicate occurrence claim failed");
    }
    if (claimed.meta.changes !== 1) {
      throw new HttpError(
        503,
        "report_retiring",
        "the prior report is at or beyond its retention boundary",
      );
    }
  }

  const row = await env.CRASH_INDEX
    .prepare(SQL.select)
    .bind(parsed.sha256)
    .first<CrashRow>();
  if (row === null) {
    throw new Error("D1 prepare had no readable receipt");
  }
  if (row.state !== "prepared") {
    throw new HttpError(
      503,
      "report_retiring",
      "the report cannot be stored while retention owns it",
    );
  }

  const existing = await env.MINIDUMPS.head(row.object_key);
  if (existing !== null && !objectMatches(row, existing)) {
    // A hash-derived key pointing at different bytes is an integrity incident,
    // not permission to overwrite the only evidence of what happened.
    throw new Error("R2 object does not match its prepared D1 receipt");
  }
  if (existing === null) {
    await env.MINIDUMPS.put(row.object_key, parsed.bytes, {
      sha256: parsed.sha256Bytes,
      httpMetadata: { contentType: "application/octet-stream" },
      customMetadata: {
        report_id: row.report_id,
        sha256: row.dump_sha256,
        privacy_policy_version: row.privacy_policy_version,
        data_location_receipt: privacy.dataLocation,
        expires_at: row.expires_at,
      },
    });
  }

  const storageReceipt = await env.MINIDUMPS.head(row.object_key);
  if (!objectMatches(row, storageReceipt)) {
    throw new Error("R2 HEAD did not receipt the expected minidump");
  }
  await finalizeStored(env, row);
  if (!inserted) {
    const incremented = await env.CRASH_INDEX
      .prepare(SQL.incrementOccurrence)
      .bind(parsed.sha256, receivedAt)
      .run();
    if (incremented.meta.changes !== 1) {
      throw new Error("D1 duplicate occurrence receipt failed");
    }
  }
  return row.report_id;
}

export async function handleRequest(request: Request, env: Env): Promise<Response> {
  try {
    const privacy = assertPrivacyConfig(env);
    const url = new URL(request.url);
    if (url.pathname !== "/v1/crashes") {
      return jsonError(404, "not_found");
    }
    if (request.method !== "POST") {
      return jsonError(405, "method_not_allowed");
    }

    await limitSender(request, env);
    const parsed = await parseCrashpad(request);
    await admit(env, parsed.bytes.byteLength);
    const reportId = await storeCrash(parsed, env, privacy);
    // Crashpad accepts the response body as the server report ID. It is a
    // content hash, contains no user metadata, and makes retries idempotent.
    return new Response(reportId, {
      status: 200,
      headers: {
        "content-type": "text/plain; charset=utf-8",
        "cache-control": "no-store",
      },
    });
  } catch (error) {
    if (error instanceof HttpError) {
      return jsonError(error.status, error.code);
    }
    // Do not interpolate the exception: platform/storage errors can include
    // object keys or binding details. One stable code is enough for alarms.
    console.error("crash_ingest_failed");
    return jsonError(500, "storage_transition_failed");
  }
}

async function loadMaintenanceCursor(
  env: Env,
  job: MaintenanceCursor["job"],
  eligibleBefore: string,
  activeAfter: string,
): Promise<MaintenanceCursor> {
  const initialized = await env.CRASH_INDEX
    .prepare(SQL.cursorInit)
    .bind(job, crypto.randomUUID(), eligibleBefore, activeAfter)
    .run();
  if (!initialized.success) {
    throw new Error(`D1 ${job} cursor initialization failed`);
  }
  const cursor = await env.CRASH_INDEX
    .prepare(SQL.cursorSelect)
    .bind(job)
    .first<MaintenanceCursor>();
  if (cursor === null) {
    throw new Error(`D1 ${job} cursor has no readable receipt`);
  }
  return cursor;
}

function cursorAtOrAfter(
  cursor: MaintenanceCursor,
  value: string,
  reportId: string,
): boolean {
  return cursor.cursor_value > value ||
    (cursor.cursor_value === value && cursor.cursor_report_id >= reportId);
}

async function finishMaintenancePage(
  env: Env,
  cursor: MaintenanceCursor,
  selected: number,
  pageSize: number,
  value: string,
  reportId: string,
): Promise<MaintenancePage> {
  const complete = selected < pageSize;
  const statement = complete ? SQL.cursorComplete : SQL.cursorAdvance;
  const bound = complete
    ? [cursor.job, cursor.generation]
    : [
      value,
      reportId,
      cursor.job,
      cursor.generation,
      value,
      value,
      reportId,
    ];
  const result = await env.CRASH_INDEX.prepare(statement).bind(...bound).run();
  if (!result.success) {
    throw new Error(`D1 ${cursor.job} cursor write failed`);
  }
  if (result.meta.changes === 0) {
    // An overlapping invocation may already have completed this generation or
    // advanced it farther. Verify that benign stale-writer case; never let an
    // old invocation move a newly-created generation.
    const receipt = await env.CRASH_INDEX
      .prepare(SQL.cursorSelect)
      .bind(cursor.job)
      .first<MaintenanceCursor>();
    if (
      receipt !== null &&
      receipt.generation === cursor.generation &&
      (!complete && !cursorAtOrAfter(receipt, value, reportId))
    ) {
      throw new Error(`D1 ${cursor.job} cursor did not advance`);
    }
    if (
      receipt !== null &&
      receipt.generation === cursor.generation &&
      complete
    ) {
      throw new Error(`D1 ${cursor.job} cursor did not complete`);
    }
  }
  return { selected, complete };
}

async function reconcilePreparedPage(
  env: Env,
  before: string,
  now: string,
): Promise<MaintenancePage> {
  const cursor = await loadMaintenanceCursor(
    env,
    "reconcile_prepared",
    before,
    now,
  );
  const result = await env.CRASH_INDEX
    .prepare(SQL.prepared)
    .bind(
      cursor.eligible_before,
      cursor.active_after,
      cursor.cursor_value,
      cursor.cursor_value,
      cursor.cursor_report_id,
      RECONCILE_BATCH_SIZE,
    )
    .all<CrashRow>();

  for (const row of result.results) {
    const object = await env.MINIDUMPS.head(row.object_key);
    if (object === null) {
      // The generation is the exact receipt observed before HEAD. A retry
      // increments it before touching R2, so this rollback cannot delete the
      // authority row underneath a concurrent upload.
      const removed = await env.CRASH_INDEX
        .prepare(SQL.removePrepared)
        .bind(row.report_id, row.transition_generation)
        .run();
      if (removed.meta.changes === 1) {
        const receipt = await env.CRASH_INDEX
          .prepare(SQL.select)
          .bind(row.dump_sha256)
          .first<CrashRow>();
        if (receipt !== null) {
          throw new Error("D1 did not receipt prepared-row rollback");
        }
      }
    } else if (objectMatches(row, object)) {
      await finalizeStored(env, row);
    } else {
      // Preserve both sides for investigation until policy expiry. Retention
      // still retires the bytes after expiry regardless of this mismatch.
      console.error("crash_reconcile_integrity_mismatch");
    }
  }

  const last = result.results.at(-1);
  return finishMaintenancePage(
    env,
    cursor,
    result.results.length,
    RECONCILE_BATCH_SIZE,
    last?.last_received_at ?? cursor.cursor_value,
    last?.report_id ?? cursor.cursor_report_id,
  );
}

async function retireRow(
  env: Env,
  cursor: MaintenanceCursor,
  selected: CrashRow,
): Promise<void> {
  let row = selected;
  if (row.state !== "retiring") {
    const claimed = await env.CRASH_INDEX
      .prepare(SQL.claimRetention)
      .bind(
        row.report_id,
        row.state,
        row.transition_generation,
        cursor.eligible_before,
        cursor.active_after,
      )
      .run();
    if (claimed.meta.changes !== 1) {
      return;
    }
    const receipt = await env.CRASH_INDEX
      .prepare(SQL.select)
      .bind(row.dump_sha256)
      .first<CrashRow>();
    if (receipt?.state !== "retiring") {
      throw new Error("D1 did not receipt retention ownership");
    }
    row = receipt;
  }

  // D1 claims retirement before the R2 effect. Ingestion cannot write or
  // answer 2xx through `retiring`. The D1 row remains until a HEAD receipt
  // proves the private bytes are gone, so interruption stays recoverable.
  await env.MINIDUMPS.delete(row.object_key);
  if (await env.MINIDUMPS.head(row.object_key) !== null) {
    throw new Error("R2 did not receipt minidump deletion");
  }
  const removed = await env.CRASH_INDEX
    .prepare(SQL.removeRetiring)
    .bind(row.report_id, row.transition_generation)
    .run();
  if (removed.meta.changes === 0) {
    const receipt = await env.CRASH_INDEX
      .prepare(SQL.select)
      .bind(row.dump_sha256)
      .first<CrashRow>();
    if (receipt !== null) {
      throw new Error("D1 retention receipt changed unexpectedly");
    }
  }
}

async function enforceRetentionPage(
  env: Env,
  now: string,
  stalePrepare: string,
): Promise<MaintenancePage> {
  const cursor = await loadMaintenanceCursor(
    env,
    "retention",
    now,
    stalePrepare,
  );
  const result = await env.CRASH_INDEX
    .prepare(SQL.expired)
    .bind(
      cursor.eligible_before,
      cursor.active_after,
      cursor.cursor_value,
      cursor.cursor_value,
      cursor.cursor_report_id,
      RETENTION_BATCH_SIZE,
    )
    .all<CrashRow>();

  for (const row of result.results) {
    try {
      await retireRow(env, cursor, row);
    } catch {
      // The row stays, so the next scan takes it up again. One that can't be
      // deleted must not keep the ones behind it.
      console.error("crash_retention_row_failed");
    }
  }

  const last = result.results.at(-1);
  return finishMaintenancePage(
    env,
    cursor,
    result.results.length,
    RETENTION_BATCH_SIZE,
    last?.expires_at ?? cursor.cursor_value,
    last?.report_id ?? cursor.cursor_report_id,
  );
}

export async function handleScheduled(env: Env): Promise<MaintenanceResult> {
  const now = new Date();
  const stalePrepare = new Date(now.getTime() - 60 * 60 * 1000).toISOString();
  const nowText = now.toISOString();
  const retention = await enforceRetentionPage(env, nowText, stalePrepare);
  const reconciliation = await reconcilePreparedPage(
    env,
    stalePrepare,
    nowText,
  );
  return { retention, reconciliation };
}

export default {
  fetch: handleRequest,
  async scheduled(
    _controller: ScheduledController,
    env: Env,
    ctx: ExecutionContext,
  ): Promise<void> {
    ctx.waitUntil(handleScheduled(env));
  },
} satisfies ExportedHandler<Env>;
