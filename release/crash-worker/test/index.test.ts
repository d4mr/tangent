import { gzipSync } from "node:zlib";
import { readFileSync } from "node:fs";
import {
  DatabaseSync,
  type SQLInputValue,
} from "node:sqlite";
import { URL as NodeURL } from "node:url";
import { describe, expect, it, vi } from "vitest";

import {
  DAILY_LIMIT,
  type Env,
  handleRequest,
  handleScheduled,
  SQL,
} from "../src/index";

type Row = Record<string, unknown> & {
  report_id: string;
  received_at: string;
  last_received_at: string;
  object_key: string;
  state: "prepared" | "stored" | "retiring";
  transition_generation: number;
  dump_size: number;
  dump_sha256: string;
  occurrence_count: number;
  expires_at: string;
};

const MIGRATION = [
  "0001_crash_index.sql",
  "0002_maintenance_cursors.sql",
  "0003_daily_intake.sql",
].map((name) =>
  readFileSync(new NodeURL(`../migrations/${name}`, import.meta.url), "utf8")
).join("\n");

function sqlValues(values: unknown[]): SQLInputValue[] {
  return values.map((value) => {
    if (
      value === null ||
      typeof value === "string" ||
      typeof value === "number" ||
      typeof value === "bigint" ||
      value instanceof Uint8Array
    ) {
      return value;
    }
    throw new Error(`unsupported test SQL value: ${String(value)}`);
  });
}

class SqliteD1 {
  private readonly database = new DatabaseSync(":memory:");
  failFinalizeOnce = false;
  queryCount = 0;
  private queryLimit = Number.POSITIVE_INFINITY;

  constructor() {
    this.database.exec(MIGRATION);
  }

  get size(): number {
    return Number(
      this.database.prepare("SELECT COUNT(*) AS count FROM crash_reports")
        .get()!.count,
    );
  }

  beginInvocation(queryLimit: number): void {
    this.queryCount = 0;
    this.queryLimit = queryLimit;
  }

  private recordQuery(): void {
    this.queryCount += 1;
    if (this.queryCount > this.queryLimit) {
      throw new Error(
        `D1 query limit exceeded: ${this.queryCount} > ${this.queryLimit}`,
      );
    }
  }

  rows(): Row[] {
    return this.database.prepare(
      "SELECT * FROM crash_reports ORDER BY report_id",
    ).all() as Row[];
  }

  /** Fills today's intake to `reports` and `bytes`. */
  fillToday(reports: number, bytes: number): void {
    this.database.prepare(
      "INSERT OR REPLACE INTO crash_intake (day, reports, bytes) VALUES (?, ?, ?)",
    ).run(new Date().toISOString().slice(0, 10), reports, bytes);
  }

  one(): Row {
    const rows = this.rows();
    if (rows.length !== 1) {
      throw new Error(`expected one crash row, found ${rows.length}`);
    }
    return rows[0];
  }

  update(reportId: string, changes: Partial<Row>): void {
    const allowed = new Set([
      "received_at",
      "last_received_at",
      "expires_at",
      "state",
      "transition_generation",
    ]);
    for (const [column, value] of Object.entries(changes)) {
      if (!allowed.has(column)) {
        throw new Error(`unsupported test update column: ${column}`);
      }
      this.database.prepare(
        `UPDATE crash_reports SET ${column} = ? WHERE report_id = ?`,
      ).run(...sqlValues([value, reportId]));
    }
  }

  seed(row: Row): void {
    this.database.prepare(`INSERT INTO crash_reports (
      report_id, received_at, last_received_at, object_key, state,
      transition_generation, dump_size, dump_sha256, occurrence_count,
      product, version, process_type, platform, channel,
      privacy_policy_version, expires_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`).run(
      ...sqlValues([
        row.report_id,
        row.received_at,
        row.last_received_at,
        row.object_key,
        row.state,
        row.transition_generation,
        row.dump_size,
        row.dump_sha256,
        row.occurrence_count,
        row.product ?? null,
        row.version ?? null,
        row.process_type ?? null,
        row.platform ?? null,
        row.channel ?? null,
        row.privacy_policy_version ?? "test-policy",
        row.expires_at,
      ]),
    );
  }

  prepare(sql: string) {
    const database = this;
    let values: unknown[] = [];
    return {
      bind(...bound: unknown[]) {
        values = bound;
        return this;
      },
      async run() {
        database.recordQuery();
        if (sql === SQL.finalize && database.failFinalizeOnce) {
          database.failFinalizeOnce = false;
          throw new Error("injected finalize failure");
        }
        const receipt = database.database.prepare(sql).run(
          ...sqlValues(values),
        );
        return {
          success: true,
          meta: { changes: Number(receipt.changes) },
          results: [],
        };
      },
      async first<T>() {
        database.recordQuery();
        if (sql !== SQL.select && sql !== SQL.cursorSelect) {
          throw new Error(`unexpected first SQL: ${sql}`);
        }
        return (
          database.database.prepare(sql).get(...sqlValues(values)) ?? null
        ) as T | null;
      },
      async all<T>() {
        database.recordQuery();
        if (sql !== SQL.expired && sql !== SQL.prepared) {
          throw new Error(`unexpected all SQL: ${sql}`);
        }
        const rows = database.database.prepare(sql).all(...sqlValues(values));
        return { success: true, results: rows as T[] };
      },
    };
  }
}

class FakeR2 {
  objects = new Map<string, {
    bytes: Uint8Array;
    customMetadata?: Record<string, string>;
  }>();
  failPutOnce = false;
  onPut: ((key: string) => Promise<void>) | null = null;
  onHead: ((key: string) => Promise<void>) | null = null;
  onDelete: ((key: string) => Promise<void>) | null = null;
  /** Keys that R2 refuses to delete. */
  stuck = new Set<string>();

  async put(
    key: string,
    value: Uint8Array,
    options?: R2PutOptions,
  ): Promise<R2Object> {
    if (this.failPutOnce) {
      this.failPutOnce = false;
      throw new Error("injected put failure");
    }
    this.objects.set(key, {
      bytes: new Uint8Array(value),
      customMetadata: options?.customMetadata,
    });
    if (this.onPut !== null) await this.onPut(key);
    return (await this.head(key))!;
  }

  async head(key: string): Promise<R2Object | null> {
    const object = this.objects.get(key);
    if (this.onHead !== null) await this.onHead(key);
    if (!object) return null;
    return {
      key,
      version: "test",
      size: object.bytes.byteLength,
      etag: "test",
      httpEtag: '"test"',
      uploaded: new Date(),
      checksums: {},
      storageClass: "Standard",
      customMetadata: object.customMetadata,
      writeHttpMetadata() {},
    } as unknown as R2Object;
  }

  async delete(key: string): Promise<void> {
    if (this.stuck.has(key)) throw new Error("injected delete failure");
    this.objects.delete(key);
    if (this.onDelete !== null) await this.onDelete(key);
  }
}

function deferred(): {
  promise: Promise<void>;
  resolve: () => void;
} {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

/** Lets `allowed` uploads of each sender through. */
class FakeLimit {
  readonly seen = new Map<string, number>();
  constructor(private readonly allowed = Number.POSITIVE_INFINITY) {}

  async limit({ key }: { key: string }): Promise<{ success: boolean }> {
    const count = (this.seen.get(key) ?? 0) + 1;
    this.seen.set(key, count);
    return { success: count <= this.allowed };
  }
}

function env(overrides: Partial<Env> = {}): Env {
  return {
    MINIDUMPS: new FakeR2() as unknown as R2Bucket,
    CRASH_INDEX: new SqliteD1() as unknown as D1Database,
    UPLOAD_LIMIT: new FakeLimit() as unknown as RateLimit,
    CRASH_REPORTING_ENABLED: "true",
    PRIVACY_POLICY_VERSION: "2026-07-30",
    RETENTION_DAYS: "30",
    MINIDUMP_DATA_LOCATION: "eu",
    ABUSE_CONTROLS_ACKNOWLEDGED: "true",
    ...overrides,
  };
}

function multipart(extra: (form: FormData) => void = () => {}): FormData {
  const form = new FormData();
  form.set(
    "upload_file_minidump",
    new File([new Uint8Array([0x4d, 0x44, 0x4d, 0x50, 1, 2, 3])], "dump.dmp"),
  );
  form.set("prod", "Tangent_Mac");
  form.set("ver", "0.1.0");
  form.set("ptype", "renderer");
  form.set("url", "https://private.example/account?token=secret");
  form.set("guid", "never-index-this");
  extra(form);
  return form;
}

async function request(
  form: FormData,
  gzip = false,
): Promise<Request> {
  const encoded = new Request("https://crash.tangent.place/v1/crashes", {
    method: "POST",
    body: form,
  });
  if (!gzip) return encoded;
  const bytes = gzipSync(new Uint8Array(await encoded.arrayBuffer()));
  return new Request(encoded.url, {
    method: "POST",
    headers: {
      "content-type": encoded.headers.get("content-type")!,
      "content-encoding": "gzip",
    },
    body: bytes,
  });
}

describe("Crashpad ingestion gateway", () => {
  it("models D1 cleanup ORDER BY and LIMIT instead of inventing stronger behavior", async () => {
    const database = new SqliteD1();
    for (let index = 0; index < 101; index += 1) {
      const hash = `hash-${index}`;
      database.seed({
        report_id: hash,
        received_at: new Date(Date.UTC(2000, 0, 1) + index * 1000).toISOString(),
        last_received_at: "2000-01-01T00:00:00.000Z",
        object_key: `minidumps/${hash}.dmp`,
        state: "stored",
        transition_generation: 0,
        dump_size: 7,
        dump_sha256: hash,
        occurrence_count: 1,
        expires_at: new Date(
          Date.UTC(2000, 0, 1) + (100 - index) * 1000,
        ).toISOString(),
      });
    }

    const result = await database.prepare(SQL.expired)
      .bind(
        "2001-01-01T00:00:00.000Z",
        "2001-01-01T00:00:00.000Z",
        "",
        "",
        "",
        100,
      )
      .all<Row>();
    expect(result.results).toHaveLength(100);
    expect(result.results[0].expires_at <= result.results[99].expires_at).toBe(true);
  });

  it("fails closed while the privacy settings are not set", async () => {
    const bindings = env({
      CRASH_REPORTING_ENABLED: "not-set",
      RETENTION_DAYS: "not-set",
    });
    const response = await handleRequest(await request(multipart()), bindings);
    expect(response.status).toBe(503);
    expect(await response.json()).toEqual({
      error: "collection_not_configured",
    });
    expect((bindings.CRASH_INDEX as unknown as SqliteD1).size).toBe(0);
  });

  it("accepts Crashpad gzip, receipts R2, and indexes only the allowlist", async () => {
    const bindings = env();
    const response = await handleRequest(
      await request(multipart(), true),
      bindings,
    );
    expect(response.status).toBe(200);

    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const row = database.one();
    expect(row.state).toBe("stored");
    expect(row.product).toBe("Tangent_Mac");
    expect(row.version).toBe("0.1.0");
    expect(row.process_type).toBe("renderer");
    expect(row).not.toHaveProperty("url");
    expect(row).not.toHaveProperty("guid");
    expect(
      (bindings.MINIDUMPS as unknown as FakeR2).objects.has(row.object_key),
    ).toBe(true);
  });

  it("takes a report with as many crash keys as the browser sends", async () => {
    const bindings = env();
    const form = multipart((data) => {
      for (let index = 0; index < 300; index += 1) {
        data.set(`switch-${index}`, "--some-switch=value");
      }
      data.set("variations", "x".repeat(20_000));
    });
    const response = await handleRequest(await request(form, true), bindings);
    expect(response.status).toBe(200);
    const row = (bindings.CRASH_INDEX as unknown as SqliteD1).one();
    expect(JSON.stringify(row)).not.toContain("some-switch");
  });

  it("refuses to keep reports longer or elsewhere than promised", async () => {
    for (
      const [changes, error] of [
        [{ RETENTION_DAYS: "91" }, "invalid_retention_policy"],
        [{ RETENTION_DAYS: "0" }, "invalid_retention_policy"],
        [{ MINIDUMP_DATA_LOCATION: "us" }, "invalid_data_location"],
        [{ CRASH_REPORTING_ENABLED: "false" }, "crash_reporting_disabled"],
        [{ ABUSE_CONTROLS_ACKNOWLEDGED: "no" }, "abuse_controls_not_acknowledged"],
      ] as const
    ) {
      const bindings = env(changes);
      const response = await handleRequest(await request(multipart()), bindings);
      expect(response.status).toBe(503);
      expect(await response.json()).toEqual({ error });
      expect((bindings.CRASH_INDEX as unknown as SqliteD1).size).toBe(0);
    }
  });

  it("keeps each report for the days it says", async () => {
    const bindings = env({ RETENTION_DAYS: "90" });
    await handleRequest(await request(multipart()), bindings);
    const row = (bindings.CRASH_INDEX as unknown as SqliteD1).one();
    expect(Date.parse(row.expires_at) - Date.parse(row.received_at))
      .toBe(90 * 86_400_000);
  });

  it("limits each sender without keeping who it was", async () => {
    const limit = new FakeLimit(2);
    const bindings = env({ UPLOAD_LIMIT: limit as unknown as RateLimit });
    const send = async (address: string) => {
      const upload = await request(multipart());
      upload.headers.set("cf-connecting-ip", address);
      return (await handleRequest(upload, bindings)).status;
    };
    expect(await send("192.0.2.1")).toBe(200);
    expect(await send("192.0.2.1")).toBe(200);
    expect(await send("192.0.2.1")).toBe(429);
    expect(await send("192.0.2.2")).toBe(200);
    expect([...limit.seen]).toEqual([["192.0.2.1", 3], ["192.0.2.2", 1]]);
    const kept = JSON.stringify([
      (bindings.CRASH_INDEX as unknown as SqliteD1).rows(),
      [...(bindings.MINIDUMPS as unknown as FakeR2).objects.values()],
    ]);
    expect(kept).not.toContain("192.0.2");
  });

  it("stores nothing more once a day's intake is full", async () => {
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    for (
      const [reports, bytes, status] of [
        [DAILY_LIMIT.reports - 1, 7, 200],
        [DAILY_LIMIT.reports, 7, 429],
        [1, DAILY_LIMIT.bytes - 7, 200],
        [1, DAILY_LIMIT.bytes - 6, 429],
      ]
    ) {
      const bindings = env();
      const database = bindings.CRASH_INDEX as unknown as SqliteD1;
      database.fillToday(reports, bytes);
      const response = await handleRequest(await request(multipart()), bindings);
      expect(response.status).toBe(status);
      const stored = status === 200 ? 1 : 0;
      expect(database.size).toBe(stored);
      expect((bindings.MINIDUMPS as unknown as FakeR2).objects.size).toBe(stored);
    }
    errorLog.mockRestore();
  });

  it("goes on deleting after collection is switched off", async () => {
    const bindings = env();
    await handleRequest(await request(multipart()), bindings);
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    database.update(database.one().report_id, {
      expires_at: "2000-01-01T00:00:00.000Z",
    });
    bindings.CRASH_REPORTING_ENABLED = "false";
    bindings.PRIVACY_POLICY_VERSION = "not-set";
    await handleScheduled(bindings);
    expect(database.size).toBe(0);
    expect((bindings.MINIDUMPS as unknown as FakeR2).objects.size).toBe(0);
  });

  it("deletes the others when one report can't be deleted, and that one later", async () => {
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    for (let index = 0; index < 20; index += 1) {
      const hash = `expired-${String(index).padStart(2, "0")}`;
      const key = `minidumps/${hash}.dmp`;
      database.seed({
        report_id: hash,
        received_at: "1999-01-01T00:00:00.000Z",
        last_received_at: "1999-01-01T00:00:00.000Z",
        object_key: key,
        state: "stored",
        transition_generation: 0,
        dump_size: 7,
        dump_sha256: hash,
        occurrence_count: 1,
        expires_at: "2000-01-01T00:00:00.000Z",
      });
      bucket.objects.set(key, { bytes: new Uint8Array(7) });
    }
    bucket.stuck.add("minidumps/expired-00.dmp");
    const scan = async () => {
      while (!(await handleScheduled(bindings)).retention.complete);
    };
    await scan();
    expect(database.rows().map((row) => row.report_id)).toEqual(["expired-00"]);
    bucket.stuck.clear();
    await scan();
    expect(database.size).toBe(0);
    expect(bucket.objects.size).toBe(0);
    errorLog.mockRestore();
  });

  it("leaves a visible prepare and scheduled reconciliation repairs it", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    database.failFinalizeOnce = true;
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});

    const first = await handleRequest(await request(multipart()), bindings);
    expect(first.status).toBe(500);
    const prepared = database.one();
    expect(prepared.state).toBe("prepared");
    expect(
      (bindings.MINIDUMPS as unknown as FakeR2).objects.has(prepared.object_key),
    ).toBe(true);

    database.update(prepared.report_id, {
      received_at: "2000-01-01T00:00:00.000Z",
      last_received_at: "2000-01-01T00:00:00.000Z",
    });
    await handleScheduled(bindings);
    expect(database.one().state).toBe("stored");
    errorLog.mockRestore();
  });

  it("does not let stale-prepare cleanup orphan bytes uploaded by a retry", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    bucket.failPutOnce = true;

    const interrupted = await handleRequest(await request(multipart()), bindings);
    expect(interrupted.status).toBe(500);
    const prepared = database.one();
    database.update(prepared.report_id, {
      received_at: "2000-01-01T00:00:00.000Z",
      last_received_at: "2000-01-01T00:00:00.000Z",
    });

    const headObserved = deferred();
    const releaseHead = deferred();
    bucket.onHead = async () => {
      bucket.onHead = null;
      headObserved.resolve();
      await releaseHead.promise;
    };
    const cleanup = handleScheduled(bindings);
    await headObserved.promise;

    const putObserved = deferred();
    const releasePut = deferred();
    bucket.onPut = async () => {
      bucket.onPut = null;
      putObserved.resolve();
      await releasePut.promise;
    };
    const retry = handleRequest(await request(multipart()), bindings);
    await putObserved.promise;
    releaseHead.resolve();
    await cleanup;
    releasePut.resolve();
    expect((await retry).status).toBe(200);

    expect(database.size).toBe(1);
    expect(bucket.objects.size).toBe(1);
    expect(database.one().state).toBe("stored");
    errorLog.mockRestore();
  });

  it("counts concurrent identical uploads exactly once per occurrence", async () => {
    const bindings = env();
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    const twoHeadsObserved = deferred();
    const releaseHeads = deferred();
    let heads = 0;
    bucket.onHead = async () => {
      heads += 1;
      if (heads === 2) {
        bucket.onHead = null;
        twoHeadsObserved.resolve();
      }
      await releaseHeads.promise;
    };

    const first = handleRequest(await request(multipart()), bindings);
    const second = handleRequest(await request(multipart()), bindings);
    await twoHeadsObserved.promise;
    releaseHeads.resolve();
    const responses = await Promise.all([first, second]);

    expect(responses.map((response) => response.status)).toEqual([200, 200]);
    const row = (bindings.CRASH_INDEX as unknown as SqliteD1).one();
    expect(row.occurrence_count).toBe(2);
  });

  it("rejects attachments instead of silently expanding collection", async () => {
    const bindings = env();
    const form = multipart((data) => {
      data.set("attachment_log", new File(["private log"], "log.txt"));
    });
    const response = await handleRequest(await request(form), bindings);
    expect(response.status).toBe(400);
    expect(await response.json()).toEqual({
      error: "attachments_not_allowed",
    });
    expect((bindings.CRASH_INDEX as unknown as SqliteD1).size).toBe(0);
  });

  it("rejects non-minidump bytes before any write", async () => {
    const bindings = env();
    const form = multipart((data) => {
      data.set("upload_file_minidump", new File(["nope"], "dump.dmp"));
    });
    const response = await handleRequest(await request(form), bindings);
    expect(response.status).toBe(400);
    expect(await response.json()).toEqual({ error: "invalid_minidump" });
    expect((bindings.CRASH_INDEX as unknown as SqliteD1).size).toBe(0);
  });

  it("enforces the wire-size gate before reading or storing a body", async () => {
    const bindings = env();
    const oversized = new Request(
      "https://crash.tangent.place/v1/crashes",
      {
        method: "POST",
        headers: {
          "content-type": "multipart/form-data; boundary=test",
          "content-length": String(25 * 1024 * 1024 + 1),
        },
        body: "x",
      },
    );
    const response = await handleRequest(oversized, bindings);
    expect(response.status).toBe(413);
    expect(await response.json()).toEqual({ error: "wire_body_too_large" });
    expect((bindings.CRASH_INDEX as unknown as SqliteD1).size).toBe(0);
  });

  it("deletes R2 before its expired D1 index receipt", async () => {
    const bindings = env();
    const response = await handleRequest(await request(multipart()), bindings);
    expect(response.status).toBe(200);
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const row = database.one();
    database.update(row.report_id, {
      expires_at: "2000-01-01T00:00:00.000Z",
    });

    await handleScheduled(bindings);
    expect((bindings.MINIDUMPS as unknown as FakeR2).objects.size).toBe(0);
    expect(database.size).toBe(0);
  });

  it("paginates retention across invocations within the free-plan D1 limit", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    for (let index = 0; index < 205; index += 1) {
      const hash = `expired-${String(index).padStart(3, "0")}`;
      const key = `minidumps/${hash}.dmp`;
      database.seed({
        report_id: hash,
        received_at: "1999-01-01T00:00:00.000Z",
        last_received_at: "1999-01-01T00:00:00.000Z",
        object_key: key,
        state: "stored",
        transition_generation: 0,
        dump_size: 7,
        dump_sha256: hash,
        occurrence_count: 1,
        expires_at: new Date(
          Date.UTC(2000, 0, 1) + index * 1000,
        ).toISOString(),
      });
      bucket.objects.set(key, {
        bytes: new Uint8Array(7),
        customMetadata: { report_id: hash, sha256: hash },
      });
    }

    let invocations = 0;
    let retentionComplete = false;
    while (!retentionComplete) {
      database.beginInvocation(50);
      const result = await handleScheduled(bindings);
      expect(result.retention.selected).toBeLessThanOrEqual(8);
      retentionComplete = result.retention.complete;
      expect(database.queryCount).toBeLessThanOrEqual(50);
      invocations += 1;
      expect(invocations).toBeLessThan(100);
    }
    expect(invocations).toBeGreaterThan(1);
    expect(database.size).toBe(0);
    expect(bucket.objects.size).toBe(0);
  });

  it("query-limit fixture rejects a maintenance invocation over budget", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    database.beginInvocation(1);
    await expect(handleScheduled(bindings)).rejects.toThrow(
      "D1 query limit exceeded",
    );
  });

  it("retires expired prepared rows even when their object receipt is corrupt", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    database.failFinalizeOnce = true;
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});

    expect(
      (await handleRequest(await request(multipart()), bindings)).status,
    ).toBe(500);
    const row = database.one();
    database.update(row.report_id, {
      received_at: "1999-01-01T00:00:00.000Z",
      last_received_at: "1999-01-01T00:00:00.000Z",
      expires_at: "2000-01-01T00:00:00.000Z",
    });
    bucket.objects.get(row.object_key)!.customMetadata!.sha256 = "corrupt";

    await handleScheduled(bindings);
    expect(database.size).toBe(0);
    expect(bucket.objects.size).toBe(0);
    errorLog.mockRestore();
  });

  it("never returns 200 while retention owns an object already deleted from R2", async () => {
    const bindings = env();
    expect(
      (await handleRequest(await request(multipart()), bindings)).status,
    ).toBe(200);
    const database = bindings.CRASH_INDEX as unknown as SqliteD1;
    const bucket = bindings.MINIDUMPS as unknown as FakeR2;
    const row = database.one();
    database.update(row.report_id, {
      expires_at: "2000-01-01T00:00:00.000Z",
    });

    const objectDeleted = deferred();
    const releaseDelete = deferred();
    bucket.onDelete = async () => {
      bucket.onDelete = null;
      objectDeleted.resolve();
      await releaseDelete.promise;
    };
    const cleanup = handleScheduled(bindings);
    await objectDeleted.promise;
    const retry = await handleRequest(await request(multipart()), bindings);
    expect(retry.status).not.toBe(200);
    releaseDelete.resolve();
    await cleanup;
  });
});
