ALTER TABLE mail_state ADD COLUMN is_on_hold INTEGER NOT NULL DEFAULT 0;

CREATE TABLE mail_rule (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    sort_order INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    rule_json TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE TABLE mailbox_preference (
    mailbox_id BLOB NOT NULL,
    auto_reply_json TEXT,
    forward_json TEXT,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id)
) STRICT;

CREATE TABLE auto_reply_sent (
    mailbox_id BLOB NOT NULL,
    address TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, address)
) STRICT;

CREATE INDEX ix_auto_reply_sent_sent_at ON auto_reply_sent (sent_at);

CREATE TABLE mail_label (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    keyword TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE UNIQUE INDEX ix_mail_label_mailbox_id_keyword ON mail_label (mailbox_id, keyword);

CREATE TABLE mail_template (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    subject TEXT NOT NULL,
    html TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE TABLE mail_timer (
    mailbox_id BLOB NOT NULL,
    message_id BLOB NOT NULL,
    kind INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    user_id BLOB NOT NULL,
    return_folder_id BLOB,
    PRIMARY KEY (mailbox_id, message_id)
) STRICT;

CREATE INDEX ix_mail_timer_due_at ON mail_timer (due_at);

CREATE TABLE held_message (
    mailbox_id BLOB NOT NULL,
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    body_id BLOB NOT NULL,
    received_at INTEGER NOT NULL,
    removed_at INTEGER NOT NULL,
    subject TEXT,
    from_name TEXT,
    from_address TEXT,
    addresses_json TEXT NOT NULL,
    snippet TEXT NOT NULL,
    size INTEGER NOT NULL,
    attachment_count INTEGER NOT NULL,
    structure_json TEXT NOT NULL,
    terms TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT;

CREATE INDEX ix_held_message_mailbox_id_received_at ON held_message (mailbox_id, received_at);

CREATE INDEX ix_held_message_mailbox_id_body_id ON held_message (mailbox_id, body_id);
