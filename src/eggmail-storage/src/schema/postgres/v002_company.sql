ALTER TABLE tenant ADD COLUMN policy_json text COLLATE "C";

ALTER TABLE tenant ADD COLUMN sending_address_id uuid;

ALTER TABLE dashboard_user ADD COLUMN display_name text COLLATE "C";

ALTER TABLE dashboard_user ADD COLUMN scopes text COLLATE "C";

ALTER TABLE dashboard_user ADD COLUMN has_second_factor boolean NOT NULL DEFAULT false;

ALTER TABLE dashboard_session ADD COLUMN address text COLLATE "C";

ALTER TABLE dashboard_session ADD COLUMN program text COLLATE "C";

ALTER TABLE dashboard_session ADD COLUMN signed_in_by text COLLATE "C" NOT NULL DEFAULT 'password';

ALTER TABLE mail_state ADD COLUMN is_on_hold boolean NOT NULL DEFAULT false;

CREATE TABLE second_factor (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    kind bigint NOT NULL,
    name text COLLATE "C" NOT NULL,
    secret_protected bytea,
    credential bytea,
    public_key bytea,
    sign_count bigint NOT NULL,
    last_step bigint NOT NULL,
    created_at timestamptz NOT NULL,
    last_used_at timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_second_factor_user_id ON second_factor (user_id);

CREATE UNIQUE INDEX ix_second_factor_credential ON second_factor (credential) WHERE credential IS NOT NULL;

CREATE TABLE recovery_code (
    code_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (code_hash)
);

CREATE INDEX ix_recovery_code_user_id ON recovery_code (user_id);

CREATE TABLE pending_sign_in (
    token_hash bytea NOT NULL,
    user_id uuid,
    challenge bytea NOT NULL,
    is_remembered boolean NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (token_hash)
);

CREATE INDEX ix_pending_sign_in_expires_at ON pending_sign_in (expires_at);

CREATE TABLE identity_provider (
    tenant_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    issuer text COLLATE "C" NOT NULL,
    client_id text COLLATE "C" NOT NULL,
    client_secret_protected bytea,
    links_by_address boolean NOT NULL,
    enabled boolean NOT NULL,
    created_at timestamptz NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id)
);

CREATE TABLE audit_entry (
    id uuid NOT NULL,
    at timestamptz NOT NULL,
    tenant_id uuid NOT NULL,
    actor_kind bigint NOT NULL,
    actor_id uuid,
    actor_name text COLLATE "C" NOT NULL,
    address text COLLATE "C",
    action text COLLATE "C" NOT NULL,
    object_kind text COLLATE "C" NOT NULL,
    object_key text COLLATE "C",
    object_name text COLLATE "C",
    detail_json text COLLATE "C" NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_audit_entry_tenant_id_id ON audit_entry (tenant_id, id);

CREATE INDEX ix_audit_entry_at ON audit_entry (at);

CREATE TABLE sender_rule (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    mailbox_id uuid NOT NULL,
    pattern text COLLATE "C" NOT NULL,
    is_trusted boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_sender_rule_tenant_id_mailbox_id_pattern ON sender_rule (tenant_id, mailbox_id, pattern);

CREATE TABLE company_rule (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    sort_order bigint NOT NULL,
    name text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    direction bigint NOT NULL,
    rule_json text COLLATE "C" NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_company_rule_tenant_id_sort_order_id ON company_rule (tenant_id, sort_order, id);

CREATE TABLE mail_group (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    name text COLLATE "C" NOT NULL,
    who_may_write bigint NOT NULL,
    is_moderated boolean NOT NULL,
    external_id text COLLATE "C",
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_mail_group_address ON mail_group (address);

CREATE INDEX ix_mail_group_tenant_id_address ON mail_group (tenant_id, address);

CREATE INDEX ix_mail_group_domain_id ON mail_group (domain_id);

CREATE UNIQUE INDEX ix_mail_group_tenant_id_external_id ON mail_group (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE TABLE mail_group_member (
    group_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    is_moderator boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (group_id, address)
);

CREATE INDEX ix_mail_group_member_address ON mail_group_member (address);

CREATE TABLE legal_hold (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    mailbox_ids_json text COLLATE "C" NOT NULL,
    created_by text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    released_at timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_legal_hold_tenant_id ON legal_hold (tenant_id);

CREATE TABLE dmarc_report (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    reporter text COLLATE "C" NOT NULL,
    report_name text COLLATE "C" NOT NULL,
    begins_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL,
    policy_json text COLLATE "C" NOT NULL,
    received_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_dmarc_report_domain_id_reporter_report_name ON dmarc_report (domain_id, reporter, report_name);

CREATE INDEX ix_dmarc_report_tenant_id_begins_at ON dmarc_report (tenant_id, begins_at);

CREATE INDEX ix_dmarc_report_begins_at ON dmarc_report (begins_at);

CREATE TABLE dmarc_report_row (
    dmarc_report_id uuid NOT NULL,
    position bigint NOT NULL,
    source text COLLATE "C" NOT NULL,
    message_count bigint NOT NULL,
    disposition text COLLATE "C" NOT NULL,
    dkim text COLLATE "C" NOT NULL,
    spf text COLLATE "C" NOT NULL,
    header_from text COLLATE "C" NOT NULL,
    PRIMARY KEY (dmarc_report_id, position)
);

CREATE TABLE dmarc_observation (
    day bigint NOT NULL,
    policy_domain text COLLATE "C" NOT NULL,
    source text COLLATE "C" NOT NULL,
    header_from text COLLATE "C" NOT NULL,
    envelope_from text COLLATE "C" NOT NULL,
    disposition text COLLATE "C" NOT NULL,
    dkim text COLLATE "C" NOT NULL,
    spf text COLLATE "C" NOT NULL,
    policy_json text COLLATE "C" NOT NULL,
    message_count bigint NOT NULL,
    PRIMARY KEY (day, policy_domain, source, header_from, envelope_from, disposition, dkim, spf)
);

CREATE TABLE push_subscription (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    endpoint text COLLATE "C" NOT NULL,
    client_key bytea NOT NULL,
    auth_secret bytea NOT NULL,
    program text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_push_subscription_user_id ON push_subscription (user_id);

CREATE UNIQUE INDEX ix_push_subscription_endpoint ON push_subscription (endpoint);

CREATE TABLE user_preference (
    user_id uuid NOT NULL,
    value_json text COLLATE "C" NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (user_id)
);

CREATE TABLE sending_address (
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    address text COLLATE "C" NOT NULL,
    host_name text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_sending_address_address ON sending_address (address);

CREATE TABLE collection (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    kind bigint NOT NULL,
    name text COLLATE "C" NOT NULL,
    color text COLLATE "C",
    change_sequence bigint NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_collection_user_id ON collection (user_id);

CREATE TABLE collection_item (
    collection_id uuid NOT NULL,
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    uid text COLLATE "C" NOT NULL,
    content text COLLATE "C" NOT NULL,
    starts_at timestamptz,
    ends_at timestamptz,
    is_recurring boolean NOT NULL,
    search_text text COLLATE "C" NOT NULL,
    change_sequence bigint NOT NULL,
    deleted_at timestamptz,
    PRIMARY KEY (collection_id, id)
);

CREATE UNIQUE INDEX ix_collection_item_collection_id_name ON collection_item (collection_id, name);

CREATE INDEX ix_collection_item_collection_id_change_sequence ON collection_item (collection_id, change_sequence);

CREATE INDEX ix_collection_item_collection_id_uid ON collection_item (collection_id, uid);

CREATE TABLE collection_share (
    collection_id uuid NOT NULL,
    user_id uuid NOT NULL,
    can_write boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (collection_id, user_id)
);

CREATE INDEX ix_collection_share_user_id ON collection_share (user_id);

CREATE TABLE mail_rule (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    sort_order bigint NOT NULL,
    name text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    rule_json text COLLATE "C" NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, id)
);

CREATE TABLE mailbox_preference (
    mailbox_id uuid NOT NULL,
    auto_reply_json text COLLATE "C",
    forward_json text COLLATE "C",
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id)
);

CREATE TABLE auto_reply_sent (
    mailbox_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    sent_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, address)
);

CREATE INDEX ix_auto_reply_sent_sent_at ON auto_reply_sent (sent_at);

CREATE TABLE mail_label (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    color text COLLATE "C" NOT NULL,
    keyword text COLLATE "C" NOT NULL,
    PRIMARY KEY (mailbox_id, id)
);

CREATE UNIQUE INDEX ix_mail_label_mailbox_id_keyword ON mail_label (mailbox_id, keyword);

CREATE TABLE mail_template (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    subject text COLLATE "C" NOT NULL,
    html text COLLATE "C" NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, id)
);

CREATE TABLE mail_timer (
    mailbox_id uuid NOT NULL,
    message_id uuid NOT NULL,
    kind bigint NOT NULL,
    due_at timestamptz NOT NULL,
    user_id uuid NOT NULL,
    return_folder_id uuid,
    PRIMARY KEY (mailbox_id, message_id)
);

CREATE INDEX ix_mail_timer_due_at ON mail_timer (due_at);

CREATE TABLE held_message (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    body_id uuid NOT NULL,
    received_at timestamptz NOT NULL,
    removed_at timestamptz NOT NULL,
    subject text COLLATE "C",
    from_name text COLLATE "C",
    from_address text COLLATE "C",
    addresses_json text COLLATE "C" NOT NULL,
    snippet text COLLATE "C" NOT NULL,
    size bigint NOT NULL,
    attachment_count bigint NOT NULL,
    structure_json text COLLATE "C" NOT NULL,
    terms text COLLATE "C" NOT NULL,
    PRIMARY KEY (mailbox_id, id)
);

CREATE INDEX ix_held_message_mailbox_id_received_at ON held_message (mailbox_id, received_at);

CREATE INDEX ix_held_message_mailbox_id_body_id ON held_message (mailbox_id, body_id);
