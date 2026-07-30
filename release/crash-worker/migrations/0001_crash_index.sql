-- R2 owns minidump bytes. D1 owns the searchable index and the receipt proving
-- that those bytes were durably observed. "prepared" is intentionally visible:
-- it is a recoverable interrupted transition, never a claim that storage won.
CREATE TABLE crash_reports (
  report_id TEXT PRIMARY KEY,
  received_at TEXT NOT NULL,
  last_received_at TEXT NOT NULL,
  object_key TEXT NOT NULL UNIQUE,
  state TEXT NOT NULL CHECK (state IN ('prepared', 'stored', 'retiring')),
  transition_generation INTEGER NOT NULL DEFAULT 0
    CHECK (transition_generation >= 0),
  dump_size INTEGER NOT NULL CHECK (dump_size > 0),
  dump_sha256 TEXT NOT NULL UNIQUE,
  occurrence_count INTEGER NOT NULL DEFAULT 1 CHECK (occurrence_count > 0),
  product TEXT,
  version TEXT,
  process_type TEXT,
  platform TEXT,
  channel TEXT,
  privacy_policy_version TEXT NOT NULL,
  expires_at TEXT NOT NULL
);

CREATE INDEX crash_reports_state_received
  ON crash_reports(state, received_at);
CREATE INDEX crash_reports_expires
  ON crash_reports(state, expires_at);
CREATE INDEX crash_reports_product_version
  ON crash_reports(product, version);
