// What the operator can see of the accounts: who has one, when it was last used, and how much it holds. Each account writes one row about itself into a
// D1 database, so that nobody has to ask all of them. The row is only a copy of what the account knows. Syncing never reads it, and works without it.

export interface Summary {
  accountId: string;
  email: string;
  createdAt: number;
  /** Devices that are signed in. */
  deviceCount: number;
  /** The size and the number of uploads of the current store. */
  storeBytes: number;
  uploadCount: number;
  lastUploadAt: number | null;
  /** When a device last made a call. */
  lastActiveAt: number;
}

export interface Hour { hour: number; uploads: number; bytes: number; records: number }

/** One account in detail. `out` is when a device was signed out. */
export interface Stats extends Summary {
  storeLimitBytes: number;
  devices: { name: string; first: number; out: number | null }[];
  hours: Hour[];
}

export interface Totals { accounts: number; activeDay: number; activeWeek: number; storeBytes: number; overHalf: number }

/** What the list can be sorted by. */
export type Column = "email" | "created" | "devices" | "storage" | "uploads" | "uploaded" | "active";
