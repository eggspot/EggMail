CREATE TABLE acme_account (
    id BLOB NOT NULL,
    directory_url TEXT NOT NULL,
    email TEXT NOT NULL,
    account_key_protected BLOB NOT NULL,
    account_url TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_acme_account_directory_url ON acme_account (directory_url);

CREATE TABLE acme_renewal (
    certificate_name TEXT NOT NULL,
    status TEXT NOT NULL,
    last_attempt_at INTEGER,
    next_attempt_at INTEGER,
    failures INTEGER NOT NULL,
    last_error TEXT,
    challenge_state_json TEXT,
    advice_json TEXT,
    PRIMARY KEY (certificate_name)
) STRICT;

CREATE TABLE api_key (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    name TEXT NOT NULL,
    prefix TEXT NOT NULL,
    key_hash BLOB NOT NULL,
    scopes TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_api_key_key_hash ON api_key (key_hash);

CREATE INDEX ix_api_key_tenant_id ON api_key (tenant_id);

CREATE TABLE certificate (
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    subjects_json TEXT NOT NULL,
    not_before INTEGER NOT NULL,
    not_after INTEGER NOT NULL,
    chain_pem TEXT NOT NULL,
    private_key_protected BLOB NOT NULL,
    source TEXT NOT NULL,
    thumbprint TEXT NOT NULL,
    active INTEGER NOT NULL,
    version INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_certificate_name ON certificate (name);

CREATE INDEX ix_certificate_version ON certificate (version);

CREATE TABLE dkim_key (
    id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    selector TEXT NOT NULL,
    private_key_protected BLOB NOT NULL,
    public_key_base64 TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    active INTEGER NOT NULL,
    retired_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_dkim_key_domain_id ON dkim_key (domain_id);

CREATE TABLE domain (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    name TEXT NOT NULL,
    status INTEGER NOT NULL,
    return_path_host TEXT,
    return_path_verified INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_checked_at INTEGER,
    next_check_at INTEGER,
    consecutive_failures INTEGER NOT NULL,
    temporary_failure_since INTEGER,
    sending_paused INTEGER NOT NULL,
    last_error TEXT,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_domain_name ON domain (name);

CREATE INDEX ix_domain_next_check_at ON domain (next_check_at);

CREATE INDEX ix_domain_tenant_id ON domain (tenant_id);

CREATE TABLE lease (
    name TEXT NOT NULL,
    owner TEXT NOT NULL,
    lease_until INTEGER NOT NULL,
    fencing_token INTEGER NOT NULL,
    PRIMARY KEY (name)
) STRICT;

CREATE TABLE relay_route (
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL,
    tls_mode TEXT NOT NULL,
    user_name TEXT,
    password_protected BLOB,
    priority INTEGER NOT NULL,
    enabled INTEGER NOT NULL,
    domains_json TEXT NOT NULL,
    sending_domains_json TEXT NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE TABLE setting (
    tenant_id BLOB NOT NULL,
    key TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, key)
) STRICT;

CREATE TABLE smtp_credential (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    user_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_smtp_credential_tenant_id ON smtp_credential (tenant_id);

CREATE UNIQUE INDEX ix_smtp_credential_user_name ON smtp_credential (user_name);

CREATE TABLE suppression (
    tenant_id BLOB NOT NULL,
    address TEXT NOT NULL,
    reason INTEGER NOT NULL,
    source TEXT,
    created_at INTEGER NOT NULL,
    message_id BLOB,
    PRIMARY KEY (tenant_id, address)
) STRICT;

CREATE TABLE switch_state (
    id INTEGER NOT NULL,
    switch_id BLOB NOT NULL,
    role TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    detail TEXT,
    PRIMARY KEY (id)
) STRICT;

CREATE TABLE tenant (
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    store_attachments INTEGER NOT NULL,
    external_id TEXT,
    quota_bytes INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_tenant_slug ON tenant (slug);

CREATE UNIQUE INDEX ix_tenant_external_id ON tenant (external_id) WHERE external_id IS NOT NULL;

CREATE TABLE tls_policy (
    id BLOB NOT NULL,
    domain_pattern TEXT NOT NULL,
    level INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_tls_policy_domain_pattern ON tls_policy (domain_pattern);

CREATE TABLE webhook_endpoint (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    url TEXT NOT NULL,
    secret_protected BLOB NOT NULL,
    event_types_json TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    disabled_reason TEXT,
    disabled_at INTEGER,
    created_at INTEGER NOT NULL,
    failing_since INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_webhook_endpoint_tenant_id ON webhook_endpoint (tenant_id);

CREATE TABLE dashboard_user (
    id BLOB NOT NULL,
    user_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role INTEGER NOT NULL,
    tenant_id BLOB,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    external_id TEXT,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_dashboard_user_user_name ON dashboard_user (user_name);

CREATE UNIQUE INDEX ix_dashboard_user_tenant_id_external_id ON dashboard_user (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE TABLE dashboard_session (
    id_hash BLOB NOT NULL,
    user_id BLOB NOT NULL,
    csrf_token TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    is_remembered INTEGER NOT NULL,
    PRIMARY KEY (id_hash)
) STRICT;

CREATE INDEX ix_dashboard_session_user_id ON dashboard_session (user_id);

CREATE INDEX ix_dashboard_session_expires_at ON dashboard_session (expires_at);

CREATE TABLE transfer_chunk_config (
    switch_id BLOB NOT NULL,
    chunk_id TEXT NOT NULL,
    table_name TEXT NOT NULL,
    rows INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
) STRICT;

CREATE TABLE domain_record_check (
    domain_id BLOB NOT NULL,
    record_key TEXT NOT NULL,
    status TEXT NOT NULL,
    found TEXT,
    checked_at INTEGER NOT NULL,
    PRIMARY KEY (domain_id, record_key)
) STRICT;

CREATE TABLE tls_rpt_bucket (
    id BLOB NOT NULL,
    day INTEGER NOT NULL,
    policy_domain TEXT NOT NULL,
    data_json TEXT NOT NULL,
    attempts INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_tls_rpt_bucket_day_policy_domain ON tls_rpt_bucket (day, policy_domain);

CREATE TABLE sending_counter (
    scope INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    domain TEXT NOT NULL,
    window_kind INTEGER NOT NULL,
    window_index INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (scope, tenant_id, domain, window_kind, window_index)
) STRICT;

CREATE TABLE inbound_domain_settings (
    domain_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    enabled INTEGER NOT NULL,
    dmarc_action INTEGER NOT NULL,
    max_message_bytes INTEGER,
    max_messages_per_minute INTEGER,
    max_messages_per_minute_per_remote INTEGER,
    max_stored_bytes INTEGER,
    retention_days INTEGER,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (domain_id)
) STRICT;

CREATE INDEX ix_inbound_domain_settings_tenant_id ON inbound_domain_settings (tenant_id);

CREATE INDEX ix_inbound_domain_settings_enabled ON inbound_domain_settings (enabled);

CREATE TABLE inbound_route (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL,
    enabled INTEGER NOT NULL,
    match_kind INTEGER NOT NULL,
    local_part TEXT,
    plus_addressing INTEGER NOT NULL,
    action_kind INTEGER NOT NULL,
    webhook_endpoint_id BLOB,
    webhook_format INTEGER NOT NULL,
    forward_to_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_inbound_route_domain_id_sort_order_id ON inbound_route (domain_id, sort_order, id);

CREATE INDEX ix_inbound_route_tenant_id ON inbound_route (tenant_id);

CREATE INDEX ix_inbound_route_webhook_endpoint_id ON inbound_route (webhook_endpoint_id);

CREATE TABLE verp_key (
    key_id INTEGER NOT NULL,
    key_protected BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    activates_at INTEGER NOT NULL,
    retired_at INTEGER,
    PRIMARY KEY (key_id)
) STRICT;

CREATE TABLE encryption_key (
    key_id INTEGER NOT NULL,
    wrapped_key BLOB NOT NULL,
    wrapped_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (key_id)
) STRICT;

CREATE TABLE object_encryption_key (
    key_id INTEGER NOT NULL,
    key_protected BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (key_id)
) STRICT;

CREATE TABLE mailbox (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    address TEXT NOT NULL,
    display_name TEXT NOT NULL,
    status INTEGER NOT NULL,
    quota_bytes INTEGER,
    daily_send_limit INTEGER,
    external_id TEXT,
    created_at INTEGER NOT NULL,
    deleted_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_mailbox_tenant_id_address ON mailbox (tenant_id, address);

CREATE UNIQUE INDEX ix_mailbox_tenant_id_external_id ON mailbox (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE INDEX ix_mailbox_domain_id ON mailbox (domain_id);

CREATE INDEX ix_mailbox_deleted_at ON mailbox (deleted_at) WHERE deleted_at IS NOT NULL;

CREATE TABLE mailbox_address (
    address TEXT NOT NULL,
    mailbox_id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    is_primary INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (address)
) STRICT;

CREATE INDEX ix_mailbox_address_mailbox_id ON mailbox_address (mailbox_id);

CREATE INDEX ix_mailbox_address_domain_id ON mailbox_address (domain_id);

CREATE TABLE mailbox_member (
    mailbox_id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    permission INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, user_id)
) STRICT;

CREATE INDEX ix_mailbox_member_user_id ON mailbox_member (user_id);

CREATE TABLE mailbox_signature (
    mailbox_id BLOB NOT NULL,
    html TEXT NOT NULL,
    on_new_mail INTEGER NOT NULL,
    on_replies INTEGER NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id)
) STRICT;

CREATE TABLE user_external_login (
    provider TEXT NOT NULL,
    subject TEXT NOT NULL,
    user_id BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (provider, subject)
) STRICT;

CREATE INDEX ix_user_external_login_user_id ON user_external_login (user_id);

CREATE TABLE admin_api_key (
    id BLOB NOT NULL,
    name TEXT NOT NULL,
    prefix TEXT NOT NULL,
    key_hash BLOB NOT NULL,
    scopes TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_admin_api_key_key_hash ON admin_api_key (key_hash);

CREATE TABLE user_access_token (
    token_hash BLOB NOT NULL,
    user_id BLOB NOT NULL,
    agent_connection_id BLOB,
    audience TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (token_hash)
) STRICT;

CREATE INDEX ix_user_access_token_user_id ON user_access_token (user_id);

CREATE INDEX ix_user_access_token_agent_connection_id ON user_access_token (agent_connection_id);

CREATE INDEX ix_user_access_token_expires_at ON user_access_token (expires_at);

CREATE TABLE app_password (
    id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    name TEXT NOT NULL,
    password_hash BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_app_password_password_hash ON app_password (password_hash);

CREATE INDEX ix_app_password_user_id ON app_password (user_id);

CREATE TABLE agent_connection (
    id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    name TEXT NOT NULL,
    mailbox_ids_json TEXT NOT NULL,
    can_draft INTEGER NOT NULL,
    can_organize INTEGER NOT NULL,
    send_mode INTEGER NOT NULL,
    recipient_rule INTEGER NOT NULL,
    recipients_json TEXT NOT NULL,
    daily_send_limit INTEGER NOT NULL,
    client_id TEXT,
    key_hash BLOB,
    refresh_token_hash BLOB,
    previous_refresh_token_hash BLOB,
    refresh_token_rotated_at INTEGER,
    refresh_secret BLOB,
    send_day INTEGER NOT NULL,
    send_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at INTEGER,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_agent_connection_user_id ON agent_connection (user_id);

CREATE UNIQUE INDEX ix_agent_connection_key_hash ON agent_connection (key_hash) WHERE key_hash IS NOT NULL;

CREATE UNIQUE INDEX ix_agent_connection_refresh_token_hash ON agent_connection (refresh_token_hash) WHERE refresh_token_hash IS NOT NULL;

CREATE INDEX ix_agent_connection_previous_refresh_token_hash ON agent_connection (previous_refresh_token_hash) WHERE previous_refresh_token_hash IS NOT NULL;

CREATE TABLE oauth_client (
    client_id TEXT NOT NULL,
    name TEXT NOT NULL,
    redirect_uris_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (client_id)
) STRICT;

CREATE INDEX ix_oauth_client_created_at ON oauth_client (created_at);

CREATE TABLE oauth_code (
    code_hash BLOB NOT NULL,
    agent_connection_id BLOB NOT NULL,
    client_id TEXT NOT NULL,
    redirect_uri TEXT NOT NULL,
    code_challenge TEXT NOT NULL,
    resource TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (code_hash)
) STRICT;

CREATE INDEX ix_oauth_code_expires_at ON oauth_code (expires_at);

CREATE TABLE mail_import (
    id BLOB NOT NULL,
    mailbox_id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    source INTEGER NOT NULL,
    state INTEGER NOT NULL,
    source_name TEXT NOT NULL,
    connection_protected BLOB,
    progress_json TEXT NOT NULL,
    total_messages INTEGER NOT NULL,
    copied_messages INTEGER NOT NULL,
    skipped_messages INTEGER NOT NULL,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    finished_at INTEGER,
    lease_owner TEXT,
    lease_until INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE INDEX ix_mail_import_mailbox_id_created_at ON mail_import (mailbox_id, created_at);

CREATE INDEX ix_mail_import_state_lease_until ON mail_import (state, lease_until);

CREATE TABLE gateway_link (
    id BLOB NOT NULL,
    tenant_id BLOB NOT NULL,
    user_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    is_shared INTEGER NOT NULL,
    name TEXT NOT NULL,
    secret_hash BLOB NOT NULL,
    send_day INTEGER NOT NULL,
    send_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_connected_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_gateway_link_secret_hash ON gateway_link (secret_hash);

CREATE INDEX ix_gateway_link_domain_id ON gateway_link (domain_id);

CREATE INDEX ix_gateway_link_user_id ON gateway_link (user_id);

CREATE TABLE gateway_address (
    address TEXT NOT NULL,
    link_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (address)
) STRICT;

CREATE INDEX ix_gateway_address_link_id ON gateway_address (link_id);

CREATE INDEX ix_gateway_address_domain_id ON gateway_address (domain_id);

CREATE TABLE gateway_former_address (
    address TEXT NOT NULL,
    user_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    PRIMARY KEY (address)
) STRICT;

CREATE INDEX ix_gateway_former_address_user_id ON gateway_former_address (user_id);

CREATE INDEX ix_gateway_former_address_domain_id ON gateway_former_address (domain_id);

CREATE TABLE gateway_link_request (
    secret_hash BLOB NOT NULL,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    asked_from TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (secret_hash)
) STRICT;

CREATE UNIQUE INDEX ix_gateway_link_request_code ON gateway_link_request (code);

CREATE INDEX ix_gateway_link_request_expires_at ON gateway_link_request (expires_at);

CREATE TABLE gateway_correspondent (
    link_id BLOB NOT NULL,
    address TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (link_id, address)
) STRICT;

CREATE TABLE gateway_connection (
    id BLOB NOT NULL,
    url TEXT NOT NULL,
    name TEXT NOT NULL,
    secret_protected BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    is_shared INTEGER NOT NULL,
    address TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (id)
) STRICT;

CREATE UNIQUE INDEX ix_gateway_connection_domain_id ON gateway_connection (domain_id);

CREATE TABLE usage_snapshot (
    day INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    mailbox_id BLOB NOT NULL,
    mailbox_bytes INTEGER NOT NULL,
    inbound_bytes INTEGER NOT NULL,
    history_bytes INTEGER NOT NULL,
    message_count INTEGER NOT NULL,
    PRIMARY KEY (day, tenant_id, domain_id, mailbox_id)
) STRICT;

CREATE INDEX ix_usage_snapshot_tenant_id_day ON usage_snapshot (tenant_id, day);

CREATE TABLE history_usage (
    day INTEGER NOT NULL,
    tenant_id BLOB NOT NULL,
    domain_id BLOB NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (day, tenant_id, domain_id)
) STRICT, WITHOUT ROWID;
