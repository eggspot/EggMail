CREATE TABLE api_idempotency_key (
    tenant_id BLOB NOT NULL,
    idempotency_key TEXT NOT NULL,
    message_id BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    fingerprint TEXT,
    PRIMARY KEY (tenant_id, idempotency_key)
) STRICT;

CREATE INDEX ix_api_idempotency_key_expires_at ON api_idempotency_key (expires_at);

CREATE TABLE delivery_queue (
    id BLOB NOT NULL,
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    envelope_from TEXT NOT NULL,
    recipient TEXT NOT NULL,
    recipient_domain TEXT NOT NULL,
    sending_domain TEXT,
    source INTEGER NOT NULL,
    attempt INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    lease_owner TEXT,
    lease_until INTEGER NOT NULL,
    last_error TEXT,
    possible_duplicate INTEGER NOT NULL,
    transfer_switch_id BLOB,
    headers_utf8 INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_delivery_queue_due_at_id ON delivery_queue (due_at, id);

CREATE INDEX ix_delivery_queue_expires_at_id ON delivery_queue (expires_at, id);

CREATE INDEX ix_delivery_queue_tenant_id_due_at_id ON delivery_queue (tenant_id, due_at, id);

CREATE INDEX ix_delivery_queue_message_id ON delivery_queue (message_id);

CREATE INDEX ix_delivery_queue_tenant_id_sending_domain ON delivery_queue (tenant_id, sending_domain) WHERE source = 4;

CREATE TABLE message_spool (
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    raw BLOB NOT NULL,
    size INTEGER NOT NULL,
    pending_recipients INTEGER NOT NULL,
    retain_raw INTEGER NOT NULL,
    awaiting_retention INTEGER NOT NULL,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (message_id)
) STRICT;

CREATE INDEX ix_message_spool_awaiting_retention ON message_spool (awaiting_retention) WHERE awaiting_retention;

CREATE TABLE sent_mail_outcome (
    id BLOB NOT NULL,
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    sender TEXT NOT NULL,
    recipient TEXT,
    state INTEGER NOT NULL,
    smtp_code INTEGER,
    enhanced_code TEXT,
    message TEXT,
    mx_host TEXT,
    at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE TABLE webhook_outbox (
    id BLOB NOT NULL,
    endpoint_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    event_type TEXT NOT NULL,
    event_id BLOB NOT NULL,
    payload_json TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    next_attempt_at INTEGER NOT NULL,
    state INTEGER NOT NULL,
    lease_owner TEXT,
    lease_until INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    finished_at INTEGER,
    transfer_switch_id BLOB,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_webhook_outbox_finished_at ON webhook_outbox (finished_at) WHERE finished_at IS NOT NULL;

CREATE INDEX ix_webhook_outbox_next_attempt_at ON webhook_outbox (next_attempt_at) WHERE state = 0;

CREATE TABLE transfer_chunk_queue (
    switch_id BLOB NOT NULL,
    chunk_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    rows INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
) STRICT;

CREATE TABLE inbound_message (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    domain TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    remote_address TEXT NOT NULL,
    helo TEXT,
    tls_used INTEGER NOT NULL,
    envelope_from TEXT NOT NULL,
    envelope_to TEXT NOT NULL,
    subject TEXT,
    size INTEGER NOT NULL,
    spf INTEGER NOT NULL,
    spf_domain TEXT,
    spf_helo INTEGER NOT NULL,
    dkim INTEGER NOT NULL,
    dkim_domain TEXT,
    dmarc INTEGER NOT NULL,
    dmarc_policy TEXT,
    arc INTEGER NOT NULL,
    disposition INTEGER NOT NULL,
    route_id BLOB,
    action_kind INTEGER NOT NULL,
    action_state INTEGER NOT NULL,
    action_attempts INTEGER NOT NULL,
    retry_generation INTEGER NOT NULL,
    action_next_attempt_at INTEGER,
    action_finished_at INTEGER,
    action_last_error TEXT,
    action_note TEXT,
    forward_message_id BLOB,
    has_raw INTEGER NOT NULL,
    lease_owner TEXT,
    claim_sequence INTEGER NOT NULL,
    lease_until INTEGER NOT NULL,
    transfer_switch_id BLOB,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_inbound_message_tenant_id_id ON inbound_message (tenant_id, id);

CREATE INDEX ix_inbound_message_tenant_id_envelope_to_id ON inbound_message (tenant_id, envelope_to, id);

CREATE INDEX ix_inbound_message_domain_id_received_at ON inbound_message (domain_id, received_at);

CREATE INDEX ix_inbound_message_domain_id_id ON inbound_message (domain_id, id);

CREATE INDEX ix_inbound_message_action_next_attempt_at_id ON inbound_message (action_next_attempt_at, id) WHERE action_state = 0 AND action_kind <> 4;

CREATE INDEX ix_inbound_message_received_at ON inbound_message (received_at) WHERE action_state <> 0;

CREATE INDEX ix_inbound_message_tenant_id_action_next_attempt_at_id ON inbound_message (tenant_id, action_next_attempt_at, id) WHERE action_state = 0 AND action_kind <> 4;

CREATE INDEX ix_inbound_message_route_id_action_next_attempt_at_id ON inbound_message (route_id, action_next_attempt_at, id) WHERE action_state = 0 AND action_kind = 4;

CREATE TABLE inbound_message_raw (
    message_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    raw BLOB NOT NULL,
    object_key TEXT,
    PRIMARY KEY (message_id)
) STRICT;

CREATE INDEX ix_inbound_message_raw_message_id ON inbound_message_raw (message_id) WHERE object_key IS NULL;

CREATE INDEX ix_inbound_message_raw_object_key ON inbound_message_raw (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE object_deletion_queue (
    object_key TEXT NOT NULL,
    delete_after INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    PRIMARY KEY (object_key)
) STRICT;

CREATE INDEX ix_object_deletion_queue_delete_after ON object_deletion_queue (delete_after);
