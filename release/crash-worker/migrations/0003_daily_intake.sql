-- How much each day brought in, over all senders. A row is claimed before the
-- report is stored, so junk can fill a day but never the bucket. It says
-- nothing about anyone.
CREATE TABLE crash_intake (
  day TEXT PRIMARY KEY,
  reports INTEGER NOT NULL CHECK (reports > 0),
  bytes INTEGER NOT NULL CHECK (bytes > 0)
);
