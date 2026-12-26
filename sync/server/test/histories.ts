// What random histories of uploads need, and the model they're compared with: it never forgets anything.
import { DAY } from "../src/db.ts";
import type { Upload } from "../src/store.ts";
import type { SyncRecord } from "../src/wire.ts";

/** Mulberry32, so that a failure can be repeated. */
export function random(seed: number) {
  const next = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
  const below = (limit: number) => Math.floor(next() * limit);
  return { next, below, pick: <T>(list: T[]) => list[below(list.length)]! };
}

export const DAYS = [0, 0, 0, 0, 5, 30, 90, 400];
export const expired = (record: SyncRecord, at: number, now: number) => record.days > 0 && at + record.days * DAY <= now;

/** Records with `days` have no old versions, so an earlier moment only has the others. */
export const lasting = (uploads: Upload[]): Upload[] => uploads.map((upload) => ({ ...upload, records: upload.records.filter(({ days }) => days === 0) }));

/** What a device has after processing everything up to a moment, without what's past its days by now. */
export function stateAt(uploads: Upload[], moment: number, now: number): Map<string, string> {
  const state = new Map<string, { record: SyncRecord; at: number }>();
  for (const { at, records } of uploads) if (at <= moment) for (const record of records) state.set(record.id, { record, at });
  return new Map([...state].filter(([, { record, at }]) => !expired(record, at, now)).map(([id, { record }]) => [id, record.sealed]));
}
