// The rules on Node's own SQLite, without Cloudflare.
import { DatabaseSync, type StatementSync } from "node:sqlite";
import type { Db } from "../src/db.ts";

export interface TestDb extends Db { transaction<T>(work: () => T): T }

export function openDb(): TestDb {
  const db = new DatabaseSync(":memory:");
  const statements = new Map<string, StatementSync>();
  const prepare = (query: string) => {
    let statement = statements.get(query);
    if (!statement) statements.set(query, (statement = db.prepare(query)));
    return statement;
  };
  return {
    has: (table) => prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?").all(table).length > 0,
    all: <T>(query: string, ...values: (string | number | null)[]) => prepare(query).all(...values) as T[],
    run: (query, ...values) => void (query.startsWith("CREATE") ? db.exec(query) : prepare(query).run(...values)),
    transaction(work) {
      db.exec("BEGIN");
      try {
        const result = work();
        db.exec("COMMIT");
        return result;
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
    },
  };
}
