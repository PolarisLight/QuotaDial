CREATE TABLE IF NOT EXISTS provider_quota_observations (
  provider TEXT NOT NULL,
  model_group TEXT NOT NULL,
  window_id TEXT NOT NULL,
  resets_at INTEGER NOT NULL,
  observed_at INTEGER NOT NULL,
  remaining REAL NOT NULL CHECK (remaining >= 0 AND remaining <= 100),
  PRIMARY KEY (provider, model_group, window_id, resets_at, observed_at)
) WITHOUT ROWID;
