import { gzipSync } from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import {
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
  state: "prepared" | "stored";
  dump_size: number;
  dump_sha256: string;
  occurrence_count: number;
  expires_at: string;
};

class FakeD1 {
  rows = new Map<string, Row>();
  failFinalizeOnce = false;

  prepare(sql: string) {
    const database = this;
    let values: unknown[] = [];
    return {
      bind(...bound: unknown[]) {
        values = bound;
        return this;
      },
      async run() {
        if (sql === SQL.prepare) {
          const hash = String(values[5]);
          if (!database.rows.has(hash)) {
            database.rows.set(hash, {
              report_id: String(values[0]),
              received_at: String(values[1]),
              last_received_at: String(values[2]),
              object_key: String(values[3]),
              state: "prepared",
              dump_size: Number(values[4]),
              dump_sha256: hash,
              occurrence_count: 1,
              product: values[6],
              version: values[7],
              process_type: values[8],
              platform: values[9],
              channel: values[10],
              privacy_policy_version: values[11],
              expires_at: String(values[12]),
            });
          }
        } else if (sql === SQL.finalize) {
          if (database.failFinalizeOnce) {
            database.failFinalizeOnce = false;
            throw new Error("injected finalize failure");
          }
          const row = database.rows.get(String(values[0]));
          if (row) row.state = "stored";
        } else if (sql === SQL.increment) {
          const row = database.rows.get(String(values[1]));
          if (row) {
            row.occurrence_count += 1;
            row.last_received_at = String(values[0]);
          }
        } else if (sql === SQL.remove) {
          const row = [...database.rows.values()]
            .find((candidate) => candidate.report_id === values[0]);
          if (row) database.rows.delete(row.dump_sha256);
        } else {
          throw new Error(`unexpected run SQL: ${sql}`);
        }
        return { success: true };
      },
      async first<T>() {
        if (sql !== SQL.select) throw new Error(`unexpected first SQL: ${sql}`);
        return (database.rows.get(String(values[0])) ?? null) as T | null;
      },
      async all<T>() {
        const boundary = String(values[0]);
        let rows: Row[];
        if (sql === SQL.expired) {
          rows = [...database.rows.values()].filter(
            (row) => row.state === "stored" && row.expires_at <= boundary,
          );
        } else if (sql === SQL.prepared) {
          rows = [...database.rows.values()].filter(
            (row) => row.state === "prepared" && row.received_at <= boundary,
          );
        } else {
          throw new Error(`unexpected all SQL: ${sql}`);
        }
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

  async put(
    key: string,
    value: Uint8Array,
    options?: R2PutOptions,
  ): Promise<R2Object> {
    this.objects.set(key, {
      bytes: new Uint8Array(value),
      customMetadata: options?.customMetadata,
    });
    return (await this.head(key))!;
  }

  async head(key: string): Promise<R2Object | null> {
    const object = this.objects.get(key);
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
    this.objects.delete(key);
  }
}

function env(overrides: Partial<Env> = {}): Env {
  return {
    MINIDUMPS: new FakeR2() as unknown as R2Bucket,
    CRASH_INDEX: new FakeD1() as unknown as D1Database,
    CRASH_REPORTING_ENABLED: "true",
    PRIVACY_POLICY_VERSION: "2026-07-30",
    RETENTION_DAYS: "30",
    MINIDUMP_DATA_LOCATION: "EU",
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
    expect((bindings.CRASH_INDEX as unknown as FakeD1).rows.size).toBe(0);
  });

  it("accepts Crashpad gzip, receipts R2, and indexes only the allowlist", async () => {
    const bindings = env();
    const response = await handleRequest(
      await request(multipart(), true),
      bindings,
    );
    expect(response.status).toBe(200);

    const database = bindings.CRASH_INDEX as unknown as FakeD1;
    const [row] = [...database.rows.values()];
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

  it("leaves a visible prepare and scheduled reconciliation repairs it", async () => {
    const bindings = env();
    const database = bindings.CRASH_INDEX as unknown as FakeD1;
    database.failFinalizeOnce = true;
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});

    const first = await handleRequest(await request(multipart()), bindings);
    expect(first.status).toBe(500);
    const [prepared] = [...database.rows.values()];
    expect(prepared.state).toBe("prepared");
    expect(
      (bindings.MINIDUMPS as unknown as FakeR2).objects.has(prepared.object_key),
    ).toBe(true);

    prepared.received_at = "2000-01-01T00:00:00.000Z";
    await handleScheduled(bindings);
    expect(prepared.state).toBe("stored");
    errorLog.mockRestore();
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
    expect((bindings.CRASH_INDEX as unknown as FakeD1).rows.size).toBe(0);
  });

  it("rejects non-minidump bytes before any write", async () => {
    const bindings = env();
    const form = multipart((data) => {
      data.set("upload_file_minidump", new File(["nope"], "dump.dmp"));
    });
    const response = await handleRequest(await request(form), bindings);
    expect(response.status).toBe(400);
    expect(await response.json()).toEqual({ error: "invalid_minidump" });
    expect((bindings.CRASH_INDEX as unknown as FakeD1).rows.size).toBe(0);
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
    expect((bindings.CRASH_INDEX as unknown as FakeD1).rows.size).toBe(0);
  });

  it("deletes R2 before its expired D1 index receipt", async () => {
    const bindings = env();
    const response = await handleRequest(await request(multipart()), bindings);
    expect(response.status).toBe(200);
    const database = bindings.CRASH_INDEX as unknown as FakeD1;
    const [row] = [...database.rows.values()];
    row.expires_at = "2000-01-01T00:00:00.000Z";

    await handleScheduled(bindings);
    expect((bindings.MINIDUMPS as unknown as FakeR2).objects.size).toBe(0);
    expect(database.rows.size).toBe(0);
  });
});
