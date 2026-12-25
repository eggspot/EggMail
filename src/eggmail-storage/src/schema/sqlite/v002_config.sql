ALTER TABLE tenant ADD COLUMN policy_json TEXT;

ALTER TABLE tenant ADD COLUMN sending_address_id BLOB;

ALTER TABLE dashboard_user ADD COLUMN display_name TEXT;

ALTER TABLE dashboard_user ADD COLUMN scopes TEXT;

ALTER TABLE dashboard_user ADD COLUMN has_second_factor INTEGER NOT NULL DEFAULT 0;

ALTER TABLE dashboard_session ADD COLUMN address TEXT;

ALTER TABLE dashboard_session ADD COLUMN program TEXT;

ALTER TABLE dashboard_session ADD COLUMN signed_in_by TEXT NOT NULL DEFAULT 'password';

CREATE TABLE second_factor (
    id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    kind INTEGER NOT NULL,
    name TEXT NOT NULL,
    secret_protected BLOB,
    credential BLOB,
    public_key BLOB,
    sign_count INTEGER NOT NULL,
    last_step INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_second_factor_user_id ON second_factor (user_id);

CREATE UNIQUE INDEX ix_second_factor_credential ON second_factor (credential) WHERE credential IS NOT NULL;

CREATE TABLE recovery_code (
    code_hash BLOB NOT NULL,
    user_id BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (code_hash)
) STRICT;

CREATE INDEX ix_recovery_code_user_id ON recovery_code (user_id);

CREATE TABLE pending_sign_in (
    token_hash BLOB NOT NULL,
    user_id BLOB,
    challenge BLOB NOT NULL,
    is_remembered INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (token_hash)
) STRICT;

CREATE INDEX ix_pending_sign_in_expires_at ON pending_sign_in (expires_at);

CREATE TABLE identity_provider (
    tenant_id BLOB NOT NULL,
    name TEXT NOT NULL,
    issuer TEXT NOT NULL,
    client_id TEXT NOT NULL,
    client_secret_protected BLOB,
    links_by_address INTEGER NOT NULL,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id)
) STRICT;

CREATE TABLE audit_entry (
    id BLOB NOT NULL,
    at INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    actor_kind INTEGER NOT NULL,
    actor_id BLOB,
    actor_name TEXT NOT NULL,
    address TEXT,
    action TEXT NOT NULL,
    object_kind TEXT NOT NULL,
    object_key TEXT,
    object_name TEXT,
    detail_json TEXT NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_audit_entry_tenant_id_id ON audit_entry (tenant_id, id);

CREATE INDEX ix_audit_entry_at ON audit_entry (at);

CREATE TABLE sender_rule (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    mailbox_id BLOB NOT NULL,
    pattern TEXT NOT NULL,
    is_trusted INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_sender_rule_tenant_id_mailbox_id_pattern ON sender_rule (tenant_id, mailbox_id, pattern);

CREATE TABLE company_rule (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    sort_order INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    direction INTEGER NOT NULL,
    rule_json TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_company_rule_tenant_id_sort_order_id ON company_rule (tenant_id, sort_order, id);

CREATE TABLE mail_group (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    address TEXT NOT NULL,
    name TEXT NOT NULL,
    who_may_write INTEGER NOT NULL,
    is_moderated INTEGER NOT NULL,
    external_id TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_mail_group_address ON mail_group (address);

CREATE INDEX ix_mail_group_tenant_id_address ON mail_group (tenant_id, address);

CREATE INDEX ix_mail_group_domain_id ON mail_group (domain_id);

CREATE UNIQUE INDEX ix_mail_group_tenant_id_external_id ON mail_group (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE TABLE mail_group_member (
    group_id BLOB NOT NULL,
    address TEXT NOT NULL,
    is_moderator INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (group_id, address)
) STRICT;

CREATE INDEX ix_mail_group_member_address ON mail_group_member (address);

CREATE TABLE legal_hold (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    name TEXT NOT NULL,
    mailbox_ids_json TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    released_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_legal_hold_tenant_id ON legal_hold (tenant_id);

CREATE TABLE dmarc_report (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    reporter TEXT NOT NULL,
    report_name TEXT NOT NULL,
    begins_at INTEGER NOT NULL,
    ends_at INTEGER NOT NULL,
    policy_json TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_dmarc_report_domain_id_reporter_report_name ON dmarc_report (domain_id, reporter, report_name);

CREATE INDEX ix_dmarc_report_tenant_id_begins_at ON dmarc_report (tenant_id, begins_at);

CREATE INDEX ix_dmarc_report_begins_at ON dmarc_report (begins_at);

CREATE TABLE dmarc_report_row (
    dmarc_report_id BLOB NOT NULL,
    position INTEGER NOT NULL,
    source TEXT NOT NULL,
    message_count INTEGER NOT NULL,
    disposition TEXT NOT NULL,
    dkim TEXT NOT NULL,
    spf TEXT NOT NULL,
    header_from TEXT NOT NULL,
    PRIMARY KEY (dmarc_report_id, position)
) STRICT;

CREATE TABLE dmarc_observation (
    day INTEGER NOT NULL,
    policy_domain TEXT NOT NULL,
    source TEXT NOT NULL,
    header_from TEXT NOT NULL,
    envelope_from TEXT NOT NULL,
    disposition TEXT NOT NULL,
    dkim TEXT NOT NULL,
    spf TEXT NOT NULL,
    policy_json TEXT NOT NULL,
    message_count INTEGER NOT NULL,
    PRIMARY KEY (day, policy_domain, source, header_from, envelope_from, disposition, dkim, spf)
) STRICT;

CREATE TABLE push_subscription (
    id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    endpoint TEXT NOT NULL,
    client_key BLOB NOT NULL,
    auth_secret BLOB NOT NULL,
    program TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_push_subscription_user_id ON push_subscription (user_id);

CREATE UNIQUE INDEX ix_push_subscription_endpoint ON push_subscription (endpoint);

CREATE TABLE user_preference (
    user_id BLOB NOT NULL,
    value_json TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (user_id)
) STRICT;

CREATE TABLE sending_address (
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    host_name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_sending_address_address ON sending_address (address);

CREATE TABLE collection (
    id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    kind INTEGER NOT NULL,
    name TEXT NOT NULL,
    color TEXT,
    change_sequence INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_collection_user_id ON collection (user_id);

CREATE TABLE collection_item (
    collection_id BLOB NOT NULL,
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    uid TEXT NOT NULL,
    content TEXT NOT NULL,
    starts_at INTEGER,
    ends_at INTEGER,
    is_recurring INTEGER NOT NULL,
    search_text TEXT NOT NULL,
    change_sequence INTEGER NOT NULL,
    deleted_at INTEGER,
    PRIMARY KEY (collection_id, id)
) STRICT;

CREATE UNIQUE INDEX ix_collection_item_collection_id_name ON collection_item (collection_id, name);

CREATE INDEX ix_collection_item_collection_id_change_sequence ON collection_item (collection_id, change_sequence);

CREATE INDEX ix_collection_item_collection_id_uid ON collection_item (collection_id, uid);

CREATE TABLE collection_share (
    collection_id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    can_write INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (collection_id, user_id)
) STRICT;

CREATE INDEX ix_collection_share_user_id ON collection_share (user_id);
