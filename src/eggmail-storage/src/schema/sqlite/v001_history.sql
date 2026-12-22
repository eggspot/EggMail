CREATE TABLE message_content (
    day INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    subject TEXT,
    text TEXT,
    html TEXT,
    attachments_json TEXT NOT NULL,
    truncated INTEGER NOT NULL,
    stored_bytes INTEGER NOT NULL,
    PRIMARY KEY (day, message_id)
) STRICT;

CREATE TABLE message_event (
    day INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    event_id BLOB NOT NULL,
    delivery_id BLOB,
    tenant_id BLOB NOT NULL,
    type INTEGER NOT NULL,
    at INTEGER NOT NULL,
    recipient TEXT,
    smtp_code INTEGER,
    enhanced_code TEXT,
    message TEXT,
    mx_host TEXT,
    route TEXT,
    tls_json TEXT,
    PRIMARY KEY (day, message_id, event_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE message_index (
    day INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    received_at INTEGER NOT NULL,
    subject TEXT,
    envelope_from TEXT NOT NULL,
    recipient_count INTEGER NOT NULL,
    final_count INTEGER NOT NULL,
    delivered_count INTEGER NOT NULL,
    failed_count INTEGER NOT NULL,
    status TEXT NOT NULL,
    size INTEGER NOT NULL,
    content_recorded INTEGER NOT NULL,
    raw_retained INTEGER NOT NULL,
    message_id_header TEXT,
    tags TEXT,
    sending_domain_id BLOB,
    PRIMARY KEY (day, message_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_message_index_tenant_id_day_message_id ON message_index (tenant_id, day, message_id);

CREATE INDEX ix_message_index_tenant_id_message_id_header ON message_index (tenant_id, message_id_header);

CREATE TABLE message_raw_retained (
    day INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    raw BLOB NOT NULL,
    retained_at INTEGER NOT NULL,
    object_key TEXT,
    stored_bytes INTEGER NOT NULL,
    PRIMARY KEY (day, message_id)
) STRICT;

CREATE INDEX ix_message_raw_retained_message_id ON message_raw_retained (message_id) WHERE object_key IS NULL;

CREATE INDEX ix_message_raw_retained_object_key ON message_raw_retained (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE message_recipient (
    day INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    recipient TEXT NOT NULL,
    PRIMARY KEY (day, message_id, recipient)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_message_recipient_recipient_day_message_id ON message_recipient (recipient, day, message_id);

CREATE TABLE transfer_chunk_history (
    switch_id BLOB NOT NULL,
    chunk_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    rows INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
) STRICT;

CREATE TABLE object_deletion_history (
    object_key TEXT NOT NULL,
    delete_after INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    PRIMARY KEY (object_key)
) STRICT;

CREATE INDEX ix_object_deletion_history_delete_after ON object_deletion_history (delete_after);
