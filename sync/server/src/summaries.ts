// The table that the accounts' rows are in (summary.ts).
import type { Column, Summary, Totals } from "./summary.ts";

export const COLUMNS: Record<Column, string> = {
  email: "lower(email)", created: "created_at", devices: "device_count", storage: "store_bytes", uploads: "upload_count", uploaded: "last_upload_at",
  active: "last_active_at",
};
export interface Query { search: string; sort: Column; descending: boolean; limit: number; offset: number }

/**
 * Writes the row. The account doesn't remember everything: an object that was unloaded has forgotten when a device last only read, and older accounts
 * never noted when they were made. So what the row knows better stays, and is returned.
 */
export async function saveSummary(db: D1Database, summary: Summary, now: number): Promise<Pick<Summary, "createdAt" | "lastActiveAt">> {
  const { accountId, email, createdAt, deviceCount, storeBytes, uploadCount, lastUploadAt, lastActiveAt } = summary;
  const row = await db
    .prepare(
      `INSERT INTO accounts_summary
          (account_id, email, created_at, device_count, store_bytes, upload_count, last_upload_at, last_active_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT (account_id) DO UPDATE SET email = excluded.email, created_at = min(created_at, excluded.created_at),
          device_count = excluded.device_count, store_bytes = excluded.store_bytes, upload_count = excluded.upload_count,
          last_upload_at = excluded.last_upload_at, last_active_at = max(last_active_at, excluded.last_active_at), updated_at = excluded.updated_at
        RETURNING created_at AS createdAt, last_active_at AS lastActiveAt`)
    .bind(accountId, email, createdAt, deviceCount, storeBytes, uploadCount, lastUploadAt, lastActiveAt, now)
    .first<Pick<Summary, "createdAt" | "lastActiveAt">>();
  return row!;
}

/** When the row says that the account was last used. 0 if there's no row, or if it missed a change of the address or the devices. */
export async function savedActive(db: D1Database, { accountId, email, deviceCount }: Summary): Promise<number> {
  const row = await db
    .prepare("SELECT last_active_at AS lastActiveAt FROM accounts_summary WHERE account_id = ? AND email = ? AND device_count = ?")
    .bind(accountId, email, deviceCount)
    .first<Pick<Summary, "lastActiveAt">>();
  return row?.lastActiveAt ?? 0;
}

export async function removeSummary(db: D1Database, accountId: string): Promise<void> {
  await db.prepare("DELETE FROM accounts_summary WHERE account_id = ?").bind(accountId).run();
}

/** `matching` is how many accounts the search finds. The totals are about all of them. */
export async function listSummaries(
  db: D1Database, { search, sort, descending, limit, offset }: Query, storeLimit: number, now: number,
): Promise<{ totals: Totals; matching: number; accounts: (Summary & { updatedAt: number })[] }> {
  const found = "(?1 = '' OR instr(lower(email), lower(?1)) > 0)";
  const day = 24 * 3_600_000;
  const [totals, matching, accounts] = await db.batch<any>([
    db
      .prepare(
        `SELECT count(*) AS accounts, coalesce(sum(last_active_at > ?1), 0) AS activeDay, coalesce(sum(last_active_at > ?2), 0) AS activeWeek,
          coalesce(sum(store_bytes), 0) AS storeBytes, coalesce(sum(store_bytes > ?3), 0) AS overHalf FROM accounts_summary`)
      .bind(now - day, now - 7 * day, storeLimit / 2),
    db.prepare(`SELECT count(*) AS matching FROM accounts_summary WHERE ${found}`).bind(search),
    db
      .prepare(
        `SELECT account_id AS accountId, email, created_at AS createdAt, device_count AS deviceCount, store_bytes AS storeBytes,
          upload_count AS uploadCount, last_upload_at AS lastUploadAt, last_active_at AS lastActiveAt, updated_at AS updatedAt
          FROM accounts_summary WHERE ${found} ORDER BY ${COLUMNS[sort]} ${descending ? "DESC" : "ASC"}, account_id LIMIT ?2 OFFSET ?3`)
      .bind(search, limit, offset),
  ]);
  return { totals: totals!.results[0], matching: matching!.results[0].matching, accounts: accounts!.results };
}
