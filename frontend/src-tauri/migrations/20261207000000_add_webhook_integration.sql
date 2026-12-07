-- Webhook integration: single-row settings + durable delivery outbox.
CREATE TABLE IF NOT EXISTS webhook_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0,
    url TEXT,
    privacy_mode TEXT NOT NULL DEFAULT 'excerpts',
    owner_aliases TEXT NOT NULL DEFAULT '["Derrick","Serna","Derrick Serna"]',
    excluded_keywords TEXT NOT NULL DEFAULT '["confidential","confidencial","off the record","privado","[private]"]',
    timezone TEXT NOT NULL DEFAULT 'America/Bogota',
    grace_seconds INTEGER NOT NULL DEFAULT 60,
    updated_at TEXT
);

INSERT OR IGNORE INTO webhook_settings (id) VALUES (1);

CREATE TABLE IF NOT EXISTS webhook_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    event_type TEXT,
    meeting_id TEXT,
    meeting_title TEXT,
    payload TEXT NOT NULL,
    status TEXT NOT NULL,
    attempts INTEGER DEFAULT 0,
    next_attempt_at TEXT,
    last_error TEXT,
    last_status_code INTEGER,
    created_at TEXT,
    delivered_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_webhook_outbox_status_next ON webhook_outbox (status, next_attempt_at);
