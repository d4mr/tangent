-- One row about each account, for the dashboard (src/admin). The accounts write it themselves, and it can be made again from them at any time.
-- Only what's listed here belongs in it: never records, keys, proofs, device names or tokens. All times are in milliseconds.
CREATE TABLE accounts_summary (
  account_id TEXT PRIMARY KEY,
  email TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  device_count INTEGER NOT NULL,
  store_bytes INTEGER NOT NULL,
  upload_count INTEGER NOT NULL,
  last_upload_at INTEGER,
  last_active_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX accounts_summary_last_active_at ON accounts_summary (last_active_at DESC);
CREATE INDEX accounts_summary_store_bytes ON accounts_summary (store_bytes DESC);
CREATE INDEX accounts_summary_email ON accounts_summary (email);
