-- Scheduled cleanup is intentionally paged across Worker invocations. The
-- cursor owns one fixed eligibility snapshot and advances only after the R2
-- effects and D1 receipts for a page have completed. `generation` prevents an
-- overlapping stale invocation from advancing a newly-created scan.
CREATE TABLE crash_maintenance_cursors (
  job TEXT PRIMARY KEY CHECK (job IN ('retention', 'reconcile_prepared')),
  generation TEXT NOT NULL,
  eligible_before TEXT NOT NULL,
  active_after TEXT NOT NULL,
  cursor_value TEXT NOT NULL,
  cursor_report_id TEXT NOT NULL
);
