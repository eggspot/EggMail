CREATE TABLE recent_event (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    event_type TEXT NOT NULL,
    recipient_domain TEXT NOT NULL,
    detail TEXT
) STRICT;

CREATE TABLE stat_aggregate (
    daily INTEGER NOT NULL,
    period_start INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    sending_domain TEXT NOT NULL,
    recipient_domain TEXT NOT NULL,
    accepted INTEGER NOT NULL,
    delivered INTEGER NOT NULL,
    deferred INTEGER NOT NULL,
    hard_bounce INTEGER NOT NULL,
    soft_bounce INTEGER NOT NULL,
    expired INTEGER NOT NULL,
    complained INTEGER NOT NULL,
    rejected INTEGER NOT NULL,
    suppressed INTEGER NOT NULL,
    PRIMARY KEY (daily, period_start, tenant_id, sending_domain, recipient_domain)
) STRICT, WITHOUT ROWID;

CREATE TABLE stat_meta (
    key TEXT NOT NULL,
    value INTEGER NOT NULL,
    PRIMARY KEY (key)
) STRICT;

CREATE TABLE webhook_attempt (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    outbox_id BLOB NOT NULL,
    endpoint_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    at INTEGER NOT NULL,
    status_code INTEGER,
    duration_ms INTEGER NOT NULL,
    error_class TEXT,
    response_snippet TEXT
) STRICT;

CREATE INDEX ix_webhook_attempt_at ON webhook_attempt (at);

CREATE INDEX ix_webhook_attempt_tenant_id_endpoint_id_seq ON webhook_attempt (tenant_id, endpoint_id, seq);

CREATE TABLE transfer_chunk_stats (
    switch_id BLOB NOT NULL,
    chunk_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    rows INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
) STRICT;
