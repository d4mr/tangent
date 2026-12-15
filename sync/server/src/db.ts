export type Value = string | number | null;

/** All the rules need from a database. The caller runs each call in one transaction. */
export interface Db {
  has(table: string): boolean;
  all<T>(query: string, ...values: Value[]): T[];
  run(query: string, ...values: Value[]): void;
}

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;
export const WEEK = 7 * DAY;
export const MIB = 1024 * 1024;
