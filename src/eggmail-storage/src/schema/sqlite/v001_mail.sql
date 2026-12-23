CREATE TABLE mail_state (
    mailbox_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    change_sequence INTEGER NOT NULL,
    oldest_change INTEGER NOT NULL,
    used_bytes INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    last_uid_validity INTEGER NOT NULL,
    send_day INTEGER NOT NULL,
    send_count INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id)
) STRICT;

CREATE INDEX ix_mail_state_tenant_id ON mail_state (tenant_id);

CREATE TABLE mail_folder (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    role INTEGER NOT NULL,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    uid_next INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    unseen_count INTEGER NOT NULL,
    subscribed INTEGER NOT NULL,
    change_sequence INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT, WITHOUT ROWID;

CREATE UNIQUE INDEX ix_mail_folder_mailbox_id_name_key ON mail_folder (mailbox_id, name_key);

CREATE TABLE mail_folder_thread (
    mailbox_id BLOB NOT NULL,
    folder_id BLOB NOT NULL,
    thread_id BLOB NOT NULL,
    latest_message_id BLOB NOT NULL,
    latest_at INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    unseen_count INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id, thread_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_mail_folder_thread_mailbox_id_folder_id_latest_at_thread_id ON mail_folder_thread (mailbox_id, folder_id, latest_at, thread_id);

CREATE TABLE mail_message (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    thread_id BLOB NOT NULL,
    folder_id BLOB NOT NULL,
    uid INTEGER NOT NULL,
    change_sequence INTEGER NOT NULL,
    added_sequence INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    received_at INTEGER NOT NULL,
    sent_at INTEGER,
    discarded_at INTEGER,
    message_id_header TEXT,
    in_reply_to TEXT,
    reference_ids TEXT,
    subject TEXT,
    from_name TEXT,
    from_address TEXT,
    addresses_json TEXT NOT NULL,
    snippet TEXT NOT NULL,
    size INTEGER NOT NULL,
    seen INTEGER NOT NULL,
    flagged INTEGER NOT NULL,
    answered INTEGER NOT NULL,
    forwarded INTEGER NOT NULL,
    draft INTEGER NOT NULL,
    deleted INTEGER NOT NULL,
    keywords TEXT NOT NULL,
    attachment_count INTEGER NOT NULL,
    structure_json TEXT NOT NULL,
    body_id BLOB NOT NULL,
    verdict_json TEXT,
    outbound_message_id BLOB,
    delivery_json TEXT,
    search_key INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE UNIQUE INDEX ix_mail_message_mailbox_id_folder_id_uid ON mail_message (mailbox_id, folder_id, uid);

CREATE INDEX ix_mail_message_mailbox_id_thread_id_received_at ON mail_message (mailbox_id, thread_id, received_at);

CREATE INDEX ix_mail_message_mailbox_id_change_sequence ON mail_message (mailbox_id, change_sequence);

CREATE INDEX ix_mail_message_mailbox_id_message_id_header ON mail_message (mailbox_id, message_id_header);

CREATE INDEX ix_mail_message_mailbox_id_body_id ON mail_message (mailbox_id, body_id);

CREATE INDEX ix_mail_message_mailbox_id_search_key ON mail_message (mailbox_id, search_key);

CREATE INDEX ix_mail_message_outbound_message_id ON mail_message (outbound_message_id) WHERE outbound_message_id IS NOT NULL;

CREATE INDEX ix_mail_message_discarded_at ON mail_message (discarded_at) WHERE discarded_at IS NOT NULL;

CREATE TABLE mail_body (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    object_key TEXT,
    raw BLOB NOT NULL,
    header BLOB,
    size INTEGER NOT NULL,
    digest BLOB NOT NULL,
    reference_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE INDEX ix_mail_body_mailbox_id_digest ON mail_body (mailbox_id, digest);

CREATE INDEX ix_mail_body_created_at ON mail_body (created_at) WHERE object_key IS NULL;

CREATE INDEX ix_mail_body_object_key ON mail_body (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE mail_removal (
    mailbox_id BLOB NOT NULL,
    folder_id BLOB NOT NULL,
    uid INTEGER NOT NULL,
    message_id BLOB NOT NULL,
    change_sequence INTEGER NOT NULL,
    moved INTEGER NOT NULL,
    removed_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id, uid)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_mail_removal_mailbox_id_change_sequence ON mail_removal (mailbox_id, change_sequence);

CREATE INDEX ix_mail_removal_removed_at ON mail_removal (removed_at);

CREATE TABLE mail_search (
    mailbox_id BLOB NOT NULL,
    message_id BLOB NOT NULL,
    search_key INTEGER NOT NULL,
    terms TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, message_id)
) STRICT;

CREATE TABLE mail_contact (
    mailbox_id BLOB NOT NULL,
    address TEXT NOT NULL,
    name TEXT,
    times_written INTEGER NOT NULL,
    last_written_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, address)
) STRICT, WITHOUT ROWID;

CREATE TABLE mail_upload (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    file_name TEXT NOT NULL,
    content_type TEXT NOT NULL,
    content BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE INDEX ix_mail_upload_expires_at ON mail_upload (expires_at);

CREATE TABLE mail_approval (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    draft_id BLOB NOT NULL,
    agent_connection_id BLOB NOT NULL,
    fingerprint TEXT NOT NULL,
    state INTEGER NOT NULL,
    requested_at INTEGER NOT NULL,
    decided_by_user_id BLOB,
    decided_at INTEGER,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE INDEX ix_mail_approval_agent_connection_id_requested_at ON mail_approval (agent_connection_id, requested_at);

CREATE TABLE agent_activity (
    agent_connection_id BLOB NOT NULL,
    id BLOB NOT NULL,
    mailbox_id BLOB,
    at INTEGER NOT NULL,
    action TEXT NOT NULL,
    detail TEXT,
    refused INTEGER NOT NULL,
    PRIMARY KEY (agent_connection_id, id)
) STRICT;

CREATE INDEX ix_agent_activity_at ON agent_activity (at);

CREATE TABLE object_deletion_mail (
    object_key TEXT NOT NULL,
    delete_after INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    PRIMARY KEY (object_key)
) STRICT;

CREATE INDEX ix_object_deletion_mail_delete_after ON object_deletion_mail (delete_after);

CREATE TABLE transfer_chunk_mail (
    switch_id BLOB NOT NULL,
    chunk_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    rows INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
) STRICT;

CREATE VIRTUAL TABLE mail_search_fts USING fts5(
    terms,
    content='',
    contentless_delete=1,
    detail=none,
    tokenize="unicode61 remove_diacritics 0 categories 'L* N* Co Cn'"
);

CREATE TRIGGER mail_search_after_insert AFTER INSERT ON mail_search BEGIN
    INSERT INTO mail_search_fts (rowid, terms) VALUES (new.search_key, new.terms);
END;

CREATE TRIGGER mail_search_after_delete AFTER DELETE ON mail_search BEGIN
    DELETE FROM mail_search_fts WHERE rowid = old.search_key;
END;
