CREATE TABLE acme_account (
    id uuid NOT NULL,
    directory_url text COLLATE "C" NOT NULL,
    email text COLLATE "C" NOT NULL,
    account_key_protected bytea NOT NULL,
    account_url text COLLATE "C",
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_acme_account_directory_url ON acme_account (directory_url);

CREATE TABLE acme_renewal (
    certificate_name text COLLATE "C" NOT NULL,
    status text COLLATE "C" NOT NULL,
    last_attempt_at timestamptz,
    next_attempt_at timestamptz,
    failures integer NOT NULL,
    last_error text COLLATE "C",
    challenge_state_json text COLLATE "C",
    advice_json text COLLATE "C",
    PRIMARY KEY (certificate_name)
);

CREATE TABLE api_key (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    prefix text COLLATE "C" NOT NULL,
    key_hash bytea NOT NULL,
    scopes text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_api_key_key_hash ON api_key (key_hash);

CREATE INDEX ix_api_key_tenant_id ON api_key (tenant_id);

CREATE TABLE certificate (
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    subjects_json text COLLATE "C" NOT NULL,
    not_before timestamptz NOT NULL,
    not_after timestamptz NOT NULL,
    chain_pem text COLLATE "C" NOT NULL,
    private_key_protected bytea NOT NULL,
    source text COLLATE "C" NOT NULL,
    thumbprint text COLLATE "C" NOT NULL,
    active boolean NOT NULL,
    version bigint NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_certificate_name ON certificate (name);

CREATE INDEX ix_certificate_version ON certificate (version);

CREATE TABLE dkim_key (
    id uuid NOT NULL,
    domain_id uuid NOT NULL,
    selector text COLLATE "C" NOT NULL,
    private_key_protected bytea NOT NULL,
    public_key_base64 text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    active boolean NOT NULL,
    retired_at timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_dkim_key_domain_id ON dkim_key (domain_id);

CREATE TABLE domain (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    status smallint NOT NULL,
    return_path_host text COLLATE "C",
    return_path_verified boolean NOT NULL,
    created_at timestamptz NOT NULL,
    last_checked_at timestamptz,
    next_check_at timestamptz,
    consecutive_failures integer NOT NULL,
    temporary_failure_since timestamptz,
    sending_paused boolean NOT NULL,
    last_error text COLLATE "C",
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_domain_name ON domain (name);

CREATE INDEX ix_domain_next_check_at ON domain (next_check_at);

CREATE INDEX ix_domain_tenant_id ON domain (tenant_id);

CREATE TABLE lease (
    name text COLLATE "C" NOT NULL,
    owner text COLLATE "C" NOT NULL,
    lease_until timestamptz NOT NULL,
    fencing_token bigint NOT NULL,
    PRIMARY KEY (name)
);

CREATE TABLE relay_route (
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    host text COLLATE "C" NOT NULL,
    port integer NOT NULL,
    tls_mode text COLLATE "C" NOT NULL,
    user_name text COLLATE "C",
    password_protected bytea,
    priority integer NOT NULL,
    enabled boolean NOT NULL,
    domains_json text COLLATE "C" NOT NULL,
    sending_domains_json text COLLATE "C" NOT NULL,
    PRIMARY KEY (id)
);

CREATE TABLE setting (
    tenant_id uuid NOT NULL,
    key text COLLATE "C" NOT NULL,
    value_json text COLLATE "C" NOT NULL,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, key)
);

CREATE TABLE smtp_credential (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    user_name text COLLATE "C" NOT NULL,
    password_hash text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_smtp_credential_tenant_id ON smtp_credential (tenant_id);

CREATE UNIQUE INDEX ix_smtp_credential_user_name ON smtp_credential (user_name);

CREATE TABLE suppression (
    tenant_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    reason smallint NOT NULL,
    source text COLLATE "C",
    created_at timestamptz NOT NULL,
    message_id uuid,
    PRIMARY KEY (tenant_id, address)
);

CREATE TABLE switch_state (
    id integer NOT NULL,
    switch_id uuid NOT NULL,
    role text COLLATE "C" NOT NULL,
    state text COLLATE "C" NOT NULL,
    updated_at timestamptz NOT NULL,
    detail text COLLATE "C",
    PRIMARY KEY (id)
);

CREATE TABLE tenant (
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    slug text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    created_at timestamptz NOT NULL,
    store_attachments boolean NOT NULL,
    external_id text COLLATE "C",
    quota_bytes bigint,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_tenant_slug ON tenant (slug);

CREATE UNIQUE INDEX ix_tenant_external_id ON tenant (external_id) WHERE external_id IS NOT NULL;

CREATE TABLE tls_policy (
    id uuid NOT NULL,
    domain_pattern text COLLATE "C" NOT NULL,
    level smallint NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_tls_policy_domain_pattern ON tls_policy (domain_pattern);

CREATE TABLE webhook_endpoint (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    url text COLLATE "C" NOT NULL,
    secret_protected bytea NOT NULL,
    event_types_json text COLLATE "C" NOT NULL,
    enabled boolean NOT NULL,
    disabled_reason text COLLATE "C",
    disabled_at timestamptz,
    created_at timestamptz NOT NULL,
    failing_since timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_webhook_endpoint_tenant_id ON webhook_endpoint (tenant_id);

CREATE TABLE dashboard_user (
    id uuid NOT NULL,
    user_name text COLLATE "C" NOT NULL,
    password_hash text COLLATE "C" NOT NULL,
    role smallint NOT NULL,
    tenant_id uuid,
    enabled boolean NOT NULL,
    created_at timestamptz NOT NULL,
    external_id text COLLATE "C",
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_dashboard_user_user_name ON dashboard_user (user_name);

CREATE UNIQUE INDEX ix_dashboard_user_tenant_id_external_id ON dashboard_user (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE TABLE dashboard_session (
    id_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    csrf_token text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    is_remembered boolean NOT NULL,
    PRIMARY KEY (id_hash)
);

CREATE INDEX ix_dashboard_session_user_id ON dashboard_session (user_id);

CREATE INDEX ix_dashboard_session_expires_at ON dashboard_session (expires_at);

CREATE TABLE transfer_chunk_config (
    switch_id uuid NOT NULL,
    chunk_id text COLLATE "C" NOT NULL,
    table_name text COLLATE "C" NOT NULL,
    rows bigint NOT NULL,
    checksum text COLLATE "C" NOT NULL,
    applied_at timestamptz NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
);

CREATE TABLE domain_record_check (
    domain_id uuid NOT NULL,
    record_key text COLLATE "C" NOT NULL,
    status text COLLATE "C" NOT NULL,
    found text COLLATE "C",
    checked_at timestamptz NOT NULL,
    PRIMARY KEY (domain_id, record_key)
);

CREATE TABLE tls_rpt_bucket (
    id uuid NOT NULL,
    day integer NOT NULL,
    policy_domain text COLLATE "C" NOT NULL,
    data_json text COLLATE "C" NOT NULL,
    attempts integer NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_tls_rpt_bucket_day_policy_domain ON tls_rpt_bucket (day, policy_domain);

CREATE TABLE sending_counter (
    scope smallint NOT NULL,
    tenant_id uuid NOT NULL,
    domain text COLLATE "C" NOT NULL,
    window_kind smallint NOT NULL,
    window_index bigint NOT NULL,
    count bigint NOT NULL,
    PRIMARY KEY (scope, tenant_id, domain, window_kind, window_index)
);

CREATE TABLE replica_heartbeat (
    replica_name text COLLATE "C" NOT NULL,
    beat_at timestamptz NOT NULL,
    PRIMARY KEY (replica_name)
);

CREATE TABLE replica_signal (
    signal_kind smallint NOT NULL,
    signal_key text COLLATE "C" NOT NULL,
    replica_name text COLLATE "C" NOT NULL,
    raised_at timestamptz NOT NULL,
    valid_until timestamptz NOT NULL,
    cooldown_ms bigint NOT NULL,
    PRIMARY KEY (signal_kind, signal_key, replica_name)
);

CREATE INDEX ix_replica_signal_valid_until ON replica_signal (valid_until);

CREATE TABLE auth_failure (
    key_digest text COLLATE "C" NOT NULL,
    bucket_index bigint NOT NULL,
    failure_count bigint NOT NULL,
    PRIMARY KEY (key_digest, bucket_index)
);

CREATE INDEX ix_auth_failure_bucket_index ON auth_failure (bucket_index);

CREATE TABLE inbound_domain_settings (
    domain_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    enabled boolean NOT NULL,
    dmarc_action smallint NOT NULL,
    max_message_bytes bigint,
    max_messages_per_minute integer,
    max_messages_per_minute_per_remote integer,
    max_stored_bytes bigint,
    retention_days integer,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (domain_id)
);

CREATE INDEX ix_inbound_domain_settings_tenant_id ON inbound_domain_settings (tenant_id);

CREATE INDEX ix_inbound_domain_settings_enabled ON inbound_domain_settings (enabled);

CREATE TABLE inbound_route (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    sort_order integer NOT NULL,
    enabled boolean NOT NULL,
    match_kind smallint NOT NULL,
    local_part text COLLATE "C",
    plus_addressing boolean NOT NULL,
    action_kind smallint NOT NULL,
    webhook_endpoint_id uuid,
    webhook_format smallint NOT NULL,
    forward_to_json text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_inbound_route_domain_id_sort_order_id ON inbound_route (domain_id, sort_order, id);

CREATE INDEX ix_inbound_route_tenant_id ON inbound_route (tenant_id);

CREATE INDEX ix_inbound_route_webhook_endpoint_id ON inbound_route (webhook_endpoint_id);

CREATE TABLE verp_key (
    key_id integer NOT NULL,
    key_protected bytea NOT NULL,
    created_at timestamptz NOT NULL,
    activates_at timestamptz NOT NULL,
    retired_at timestamptz,
    PRIMARY KEY (key_id)
);

CREATE TABLE encryption_key (
    key_id integer NOT NULL,
    wrapped_key bytea NOT NULL,
    wrapped_by text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (key_id)
);

CREATE TABLE object_encryption_key (
    key_id bigint NOT NULL,
    key_protected bytea NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (key_id)
);

CREATE TABLE mailbox (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    display_name text COLLATE "C" NOT NULL,
    status smallint NOT NULL,
    quota_bytes bigint,
    daily_send_limit integer,
    external_id text COLLATE "C",
    created_at timestamptz NOT NULL,
    deleted_at timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_mailbox_tenant_id_address ON mailbox (tenant_id, address);

CREATE UNIQUE INDEX ix_mailbox_tenant_id_external_id ON mailbox (tenant_id, external_id) WHERE external_id IS NOT NULL;

CREATE INDEX ix_mailbox_domain_id ON mailbox (domain_id);

CREATE INDEX ix_mailbox_deleted_at ON mailbox (deleted_at) WHERE deleted_at IS NOT NULL;

CREATE TABLE mailbox_address (
    address text COLLATE "C" NOT NULL,
    mailbox_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    is_primary boolean NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (address)
);

CREATE INDEX ix_mailbox_address_mailbox_id ON mailbox_address (mailbox_id);

CREATE INDEX ix_mailbox_address_domain_id ON mailbox_address (domain_id);

CREATE TABLE mailbox_member (
    mailbox_id uuid NOT NULL,
    user_id uuid NOT NULL,
    permission smallint NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, user_id)
);

CREATE INDEX ix_mailbox_member_user_id ON mailbox_member (user_id);

CREATE TABLE mailbox_signature (
    mailbox_id uuid NOT NULL,
    html text COLLATE "C" NOT NULL,
    on_new_mail boolean NOT NULL,
    on_replies boolean NOT NULL,
    changed_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id)
);

CREATE TABLE user_external_login (
    provider text COLLATE "C" NOT NULL,
    subject text COLLATE "C" NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (provider, subject)
);

CREATE INDEX ix_user_external_login_user_id ON user_external_login (user_id);

CREATE TABLE admin_api_key (
    id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    prefix text COLLATE "C" NOT NULL,
    key_hash bytea NOT NULL,
    scopes text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_admin_api_key_key_hash ON admin_api_key (key_hash);

CREATE TABLE user_access_token (
    token_hash bytea NOT NULL,
    user_id uuid NOT NULL,
    agent_connection_id uuid,
    audience text COLLATE "C",
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (token_hash)
);

CREATE INDEX ix_user_access_token_user_id ON user_access_token (user_id);

CREATE INDEX ix_user_access_token_agent_connection_id ON user_access_token (agent_connection_id);

CREATE INDEX ix_user_access_token_expires_at ON user_access_token (expires_at);

CREATE TABLE app_password (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    password_hash bytea NOT NULL,
    created_at timestamptz NOT NULL,
    last_used_at timestamptz,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_app_password_password_hash ON app_password (password_hash);

CREATE INDEX ix_app_password_user_id ON app_password (user_id);

CREATE TABLE agent_connection (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    name text COLLATE "C" NOT NULL,
    mailbox_ids_json text COLLATE "C" NOT NULL,
    can_draft boolean NOT NULL,
    can_organize boolean NOT NULL,
    send_mode smallint NOT NULL,
    recipient_rule smallint NOT NULL,
    recipients_json text COLLATE "C" NOT NULL,
    daily_send_limit integer NOT NULL,
    client_id text COLLATE "C",
    key_hash bytea,
    refresh_token_hash bytea,
    previous_refresh_token_hash bytea,
    refresh_token_rotated_at timestamptz,
    refresh_secret bytea,
    send_day integer NOT NULL,
    send_count integer NOT NULL,
    created_at timestamptz NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz,
    PRIMARY KEY (id)
);

CREATE INDEX ix_agent_connection_user_id ON agent_connection (user_id);

CREATE UNIQUE INDEX ix_agent_connection_key_hash ON agent_connection (key_hash) WHERE key_hash IS NOT NULL;

CREATE UNIQUE INDEX ix_agent_connection_refresh_token_hash ON agent_connection (refresh_token_hash) WHERE refresh_token_hash IS NOT NULL;

CREATE INDEX ix_agent_connection_previous_refresh_token_hash ON agent_connection (previous_refresh_token_hash) WHERE previous_refresh_token_hash IS NOT NULL;

CREATE TABLE oauth_client (
    client_id text COLLATE "C" NOT NULL,
    name text COLLATE "C" NOT NULL,
    redirect_uris_json text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (client_id)
);

CREATE INDEX ix_oauth_client_created_at ON oauth_client (created_at);

CREATE TABLE oauth_code (
    code_hash bytea NOT NULL,
    agent_connection_id uuid NOT NULL,
    client_id text COLLATE "C" NOT NULL,
    redirect_uri text COLLATE "C" NOT NULL,
    code_challenge text COLLATE "C" NOT NULL,
    resource text COLLATE "C" NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (code_hash)
);

CREATE INDEX ix_oauth_code_expires_at ON oauth_code (expires_at);

CREATE TABLE mail_import (
    id uuid NOT NULL,
    mailbox_id uuid NOT NULL,
    user_id uuid NOT NULL,
    source smallint NOT NULL,
    state smallint NOT NULL,
    source_name text COLLATE "C" NOT NULL,
    connection_protected bytea,
    progress_json text COLLATE "C" NOT NULL,
    total_messages bigint NOT NULL,
    copied_messages bigint NOT NULL,
    skipped_messages bigint NOT NULL,
    last_error text COLLATE "C",
    created_at timestamptz NOT NULL,
    finished_at timestamptz,
    lease_owner text COLLATE "C",
    lease_until timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_mail_import_mailbox_id_created_at ON mail_import (mailbox_id, created_at);

CREATE INDEX ix_mail_import_state_lease_until ON mail_import (state, lease_until);

CREATE TABLE gateway_link (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    user_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    is_shared boolean NOT NULL,
    name text COLLATE "C" NOT NULL,
    secret_hash bytea NOT NULL,
    send_day integer NOT NULL,
    send_count integer NOT NULL,
    created_at timestamptz NOT NULL,
    last_connected_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_gateway_link_secret_hash ON gateway_link (secret_hash);

CREATE INDEX ix_gateway_link_domain_id ON gateway_link (domain_id);

CREATE INDEX ix_gateway_link_user_id ON gateway_link (user_id);

CREATE TABLE gateway_address (
    address text COLLATE "C" NOT NULL,
    link_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (address)
);

CREATE INDEX ix_gateway_address_link_id ON gateway_address (link_id);

CREATE INDEX ix_gateway_address_domain_id ON gateway_address (domain_id);

CREATE TABLE gateway_former_address (
    address text COLLATE "C" NOT NULL,
    user_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    PRIMARY KEY (address)
);

CREATE INDEX ix_gateway_former_address_user_id ON gateway_former_address (user_id);

CREATE INDEX ix_gateway_former_address_domain_id ON gateway_former_address (domain_id);

CREATE TABLE gateway_link_request (
    secret_hash bytea NOT NULL,
    code text COLLATE "C" NOT NULL,
    name text COLLATE "C" NOT NULL,
    asked_from text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (secret_hash)
);

CREATE UNIQUE INDEX ix_gateway_link_request_code ON gateway_link_request (code);

CREATE INDEX ix_gateway_link_request_expires_at ON gateway_link_request (expires_at);

CREATE TABLE gateway_correspondent (
    link_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (link_id, address)
);

CREATE TABLE gateway_connection (
    id uuid NOT NULL,
    url text COLLATE "C" NOT NULL,
    name text COLLATE "C" NOT NULL,
    secret_protected bytea NOT NULL,
    domain_id uuid NOT NULL,
    is_shared boolean NOT NULL,
    address text COLLATE "C" NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_gateway_connection_domain_id ON gateway_connection (domain_id);

CREATE TABLE usage_snapshot (
    day integer NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    mailbox_id uuid NOT NULL,
    mailbox_bytes bigint NOT NULL,
    inbound_bytes bigint NOT NULL,
    history_bytes bigint NOT NULL,
    message_count bigint NOT NULL,
    PRIMARY KEY (day, tenant_id, domain_id, mailbox_id)
);

CREATE INDEX ix_usage_snapshot_tenant_id_day ON usage_snapshot (tenant_id, day);

CREATE TABLE history_usage (
    day integer NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    bytes bigint NOT NULL,
    PRIMARY KEY (day, tenant_id, domain_id)
);

CREATE TABLE api_idempotency_key (
    tenant_id uuid NOT NULL,
    idempotency_key text COLLATE "C" NOT NULL,
    message_id uuid NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    fingerprint text COLLATE "C",
    PRIMARY KEY (tenant_id, idempotency_key)
);

CREATE INDEX ix_api_idempotency_key_expires_at ON api_idempotency_key (expires_at);

CREATE TABLE delivery_queue (
    id uuid NOT NULL,
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    envelope_from text COLLATE "C" NOT NULL,
    recipient text COLLATE "C" NOT NULL,
    recipient_domain text COLLATE "C" NOT NULL,
    sending_domain text COLLATE "C",
    source smallint NOT NULL,
    attempt integer NOT NULL,
    due_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    lease_owner text COLLATE "C",
    lease_until timestamptz NOT NULL,
    last_error text COLLATE "C",
    possible_duplicate boolean NOT NULL,
    transfer_switch_id uuid,
    headers_utf8 boolean NOT NULL,
    PRIMARY KEY (id)
) WITH (fillfactor = 85, autovacuum_vacuum_scale_factor = 0.02, autovacuum_vacuum_threshold = 200, autovacuum_analyze_scale_factor = 0.05);

CREATE INDEX ix_delivery_queue_due_at_id ON delivery_queue (due_at, id);

CREATE INDEX ix_delivery_queue_expires_at_id ON delivery_queue (expires_at, id);

CREATE INDEX ix_delivery_queue_tenant_id_due_at_id ON delivery_queue (tenant_id, due_at, id);

CREATE INDEX ix_delivery_queue_message_id ON delivery_queue (message_id);

CREATE INDEX ix_delivery_queue_tenant_id_sending_domain ON delivery_queue (tenant_id, sending_domain) WHERE source = 4;

CREATE TABLE message_spool (
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    raw bytea NOT NULL,
    size bigint NOT NULL,
    pending_recipients integer NOT NULL,
    retain_raw boolean NOT NULL,
    awaiting_retention boolean NOT NULL,
    received_at timestamptz NOT NULL,
    PRIMARY KEY (message_id)
);

CREATE INDEX ix_message_spool_awaiting_retention ON message_spool (awaiting_retention) WHERE awaiting_retention;

CREATE TABLE sent_mail_outcome (
    id uuid NOT NULL,
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    sender text COLLATE "C" NOT NULL,
    recipient text COLLATE "C",
    state smallint NOT NULL,
    smtp_code integer,
    enhanced_code text COLLATE "C",
    message text COLLATE "C",
    mx_host text COLLATE "C",
    at timestamptz NOT NULL,
    PRIMARY KEY (id)
);

CREATE TABLE webhook_outbox (
    id uuid NOT NULL,
    endpoint_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    event_type text COLLATE "C" NOT NULL,
    event_id uuid NOT NULL,
    payload_json text COLLATE "C" NOT NULL,
    attempt integer NOT NULL,
    next_attempt_at timestamptz NOT NULL,
    state smallint NOT NULL,
    lease_owner text COLLATE "C",
    lease_until timestamptz NOT NULL,
    created_at timestamptz NOT NULL,
    finished_at timestamptz,
    transfer_switch_id uuid,
    PRIMARY KEY (id)
) WITH (fillfactor = 85, autovacuum_vacuum_scale_factor = 0.05);

CREATE INDEX ix_webhook_outbox_finished_at ON webhook_outbox (finished_at) WHERE finished_at IS NOT NULL;

CREATE INDEX ix_webhook_outbox_next_attempt_at ON webhook_outbox (next_attempt_at) WHERE state = 0;

CREATE TABLE transfer_chunk_queue (
    switch_id uuid NOT NULL,
    chunk_id text COLLATE "C" NOT NULL,
    table_name text COLLATE "C" NOT NULL,
    rows bigint NOT NULL,
    checksum text COLLATE "C" NOT NULL,
    applied_at timestamptz NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
);

CREATE TABLE inbound_message (
    id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    domain_id uuid NOT NULL,
    domain text COLLATE "C" NOT NULL,
    received_at timestamptz NOT NULL,
    remote_address text COLLATE "C" NOT NULL,
    helo text COLLATE "C",
    tls_used boolean NOT NULL,
    envelope_from text COLLATE "C" NOT NULL,
    envelope_to text COLLATE "C" NOT NULL,
    subject text COLLATE "C",
    size bigint NOT NULL,
    spf smallint NOT NULL,
    spf_domain text COLLATE "C",
    spf_helo smallint NOT NULL,
    dkim smallint NOT NULL,
    dkim_domain text COLLATE "C",
    dmarc smallint NOT NULL,
    dmarc_policy text COLLATE "C",
    arc smallint NOT NULL,
    disposition smallint NOT NULL,
    route_id uuid,
    action_kind smallint NOT NULL,
    action_state smallint NOT NULL,
    action_attempts integer NOT NULL,
    retry_generation integer NOT NULL,
    action_next_attempt_at timestamptz,
    action_finished_at timestamptz,
    action_last_error text COLLATE "C",
    action_note text COLLATE "C",
    forward_message_id uuid,
    has_raw boolean NOT NULL,
    lease_owner text COLLATE "C",
    claim_sequence bigint NOT NULL,
    lease_until timestamptz NOT NULL,
    transfer_switch_id uuid,
    PRIMARY KEY (id)
) WITH (fillfactor = 85, autovacuum_vacuum_scale_factor = 0.05);

CREATE INDEX ix_inbound_message_tenant_id_id ON inbound_message (tenant_id, id);

CREATE INDEX ix_inbound_message_tenant_id_envelope_to_id ON inbound_message (tenant_id, envelope_to, id);

CREATE INDEX ix_inbound_message_domain_id_received_at ON inbound_message (domain_id, received_at);

CREATE INDEX ix_inbound_message_domain_id_id ON inbound_message (domain_id, id);

CREATE INDEX ix_inbound_message_action_next_attempt_at_id ON inbound_message (action_next_attempt_at, id) WHERE action_state = 0 AND action_kind <> 4;

CREATE INDEX ix_inbound_message_received_at ON inbound_message (received_at) WHERE action_state <> 0;

CREATE INDEX ix_inbound_message_tenant_id_action_next_attempt_at_id ON inbound_message (tenant_id, action_next_attempt_at, id) WHERE action_state = 0 AND action_kind <> 4;

CREATE INDEX ix_inbound_message_route_id_action_next_attempt_at_id ON inbound_message (route_id, action_next_attempt_at, id) WHERE action_state = 0 AND action_kind = 4;

CREATE TABLE inbound_message_raw (
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    raw bytea NOT NULL,
    object_key text COLLATE "C",
    PRIMARY KEY (message_id)
);

CREATE INDEX ix_inbound_message_raw_message_id ON inbound_message_raw (message_id) WHERE object_key IS NULL;

CREATE INDEX ix_inbound_message_raw_object_key ON inbound_message_raw (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE object_deletion_queue (
    object_key text COLLATE "C" NOT NULL,
    delete_after timestamptz NOT NULL,
    attempts integer NOT NULL,
    PRIMARY KEY (object_key)
);

CREATE INDEX ix_object_deletion_queue_delete_after ON object_deletion_queue (delete_after);

CREATE TABLE recent_event (
    seq bigint GENERATED BY DEFAULT AS IDENTITY,
    at timestamptz NOT NULL,
    tenant_id uuid NOT NULL,
    event_type text COLLATE "C" NOT NULL,
    recipient_domain text COLLATE "C" NOT NULL,
    detail text COLLATE "C",
    PRIMARY KEY (seq)
);

CREATE TABLE stat_aggregate (
    daily boolean NOT NULL,
    period_start timestamptz NOT NULL,
    tenant_id uuid NOT NULL,
    sending_domain text COLLATE "C" NOT NULL,
    recipient_domain text COLLATE "C" NOT NULL,
    accepted bigint NOT NULL,
    delivered bigint NOT NULL,
    deferred bigint NOT NULL,
    hard_bounce bigint NOT NULL,
    soft_bounce bigint NOT NULL,
    expired bigint NOT NULL,
    complained bigint NOT NULL,
    rejected bigint NOT NULL,
    suppressed bigint NOT NULL,
    PRIMARY KEY (daily, period_start, tenant_id, sending_domain, recipient_domain)
);

CREATE TABLE stat_meta (
    key text COLLATE "C" NOT NULL,
    value bigint NOT NULL,
    PRIMARY KEY (key)
);

CREATE TABLE webhook_attempt (
    seq bigint GENERATED BY DEFAULT AS IDENTITY,
    outbox_id uuid NOT NULL,
    endpoint_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    at timestamptz NOT NULL,
    status_code integer,
    duration_ms bigint NOT NULL,
    error_class text COLLATE "C",
    response_snippet text COLLATE "C",
    PRIMARY KEY (seq)
);

CREATE INDEX ix_webhook_attempt_at ON webhook_attempt (at);

CREATE INDEX ix_webhook_attempt_tenant_id_endpoint_id_seq ON webhook_attempt (tenant_id, endpoint_id, seq);

CREATE TABLE transfer_chunk_stats (
    switch_id uuid NOT NULL,
    chunk_id text COLLATE "C" NOT NULL,
    table_name text COLLATE "C" NOT NULL,
    rows bigint NOT NULL,
    checksum text COLLATE "C" NOT NULL,
    applied_at timestamptz NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
);

CREATE TABLE message_content (
    day integer NOT NULL,
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    stored_bytes bigint NOT NULL,
    subject text COLLATE "C",
    text text COLLATE "C",
    html text COLLATE "C",
    attachments_json text COLLATE "C" NOT NULL,
    truncated boolean NOT NULL,
    PRIMARY KEY (day, message_id)
) PARTITION BY RANGE (day);

CREATE TABLE message_event (
    day integer NOT NULL,
    message_id uuid NOT NULL,
    event_id uuid NOT NULL,
    delivery_id uuid,
    tenant_id uuid NOT NULL,
    type smallint NOT NULL,
    at timestamptz NOT NULL,
    recipient text COLLATE "C",
    smtp_code integer,
    enhanced_code text COLLATE "C",
    message text COLLATE "C",
    mx_host text COLLATE "C",
    route text COLLATE "C",
    tls_json text COLLATE "C",
    PRIMARY KEY (day, message_id, event_id)
) PARTITION BY RANGE (day);

CREATE TABLE message_index (
    day integer NOT NULL,
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    received_at timestamptz NOT NULL,
    subject text COLLATE "C",
    envelope_from text COLLATE "C" NOT NULL,
    recipient_count integer NOT NULL,
    final_count integer NOT NULL,
    delivered_count integer NOT NULL,
    failed_count integer NOT NULL,
    status text COLLATE "C" NOT NULL,
    size bigint NOT NULL,
    content_recorded boolean NOT NULL,
    raw_retained boolean NOT NULL,
    message_id_header text COLLATE "C",
    tags text COLLATE "C",
    sending_domain_id uuid,
    PRIMARY KEY (day, message_id)
) PARTITION BY RANGE (day);

CREATE INDEX ix_message_index_tenant_id_day_message_id ON message_index (tenant_id, day, message_id);

CREATE INDEX ix_message_index_tenant_id_message_id_header ON message_index (tenant_id, message_id_header);

CREATE TABLE message_raw_retained (
    day integer NOT NULL,
    message_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    stored_bytes bigint NOT NULL,
    raw bytea NOT NULL,
    retained_at timestamptz NOT NULL,
    object_key text COLLATE "C",
    PRIMARY KEY (day, message_id)
) PARTITION BY RANGE (day);

CREATE INDEX ix_message_raw_retained_message_id ON message_raw_retained (message_id) WHERE object_key IS NULL;

CREATE INDEX ix_message_raw_retained_object_key ON message_raw_retained (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE message_recipient (
    day integer NOT NULL,
    message_id uuid NOT NULL,
    recipient text COLLATE "C" NOT NULL,
    PRIMARY KEY (day, message_id, recipient)
) PARTITION BY RANGE (day);

CREATE INDEX ix_message_recipient_recipient_day_message_id ON message_recipient (recipient, day, message_id);

CREATE TABLE transfer_chunk_history (
    switch_id uuid NOT NULL,
    chunk_id text COLLATE "C" NOT NULL,
    table_name text COLLATE "C" NOT NULL,
    rows bigint NOT NULL,
    checksum text COLLATE "C" NOT NULL,
    applied_at timestamptz NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
);

CREATE TABLE object_deletion_history (
    object_key text COLLATE "C" NOT NULL,
    delete_after timestamptz NOT NULL,
    attempts integer NOT NULL,
    PRIMARY KEY (object_key)
);

CREATE INDEX ix_object_deletion_history_delete_after ON object_deletion_history (delete_after);

CREATE TABLE mail_state (
    mailbox_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    change_sequence bigint NOT NULL,
    oldest_change bigint NOT NULL,
    used_bytes bigint NOT NULL,
    message_count bigint NOT NULL,
    last_uid_validity bigint NOT NULL,
    send_day integer NOT NULL,
    send_count integer NOT NULL,
    PRIMARY KEY (mailbox_id)
);

CREATE INDEX ix_mail_state_tenant_id ON mail_state (tenant_id);

CREATE TABLE mail_folder (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    role smallint NOT NULL,
    name text COLLATE "C" NOT NULL,
    name_key text COLLATE "C" NOT NULL,
    uid_validity bigint NOT NULL,
    uid_next bigint NOT NULL,
    message_count integer NOT NULL,
    unseen_count integer NOT NULL,
    subscribed boolean NOT NULL,
    change_sequence bigint NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) PARTITION BY HASH (mailbox_id);

CREATE UNIQUE INDEX ix_mail_folder_mailbox_id_name_key ON mail_folder (mailbox_id, name_key);

CREATE TABLE mail_folder_thread (
    mailbox_id uuid NOT NULL,
    folder_id uuid NOT NULL,
    thread_id uuid NOT NULL,
    latest_message_id uuid NOT NULL,
    latest_at timestamptz NOT NULL,
    message_count integer NOT NULL,
    unseen_count integer NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id, thread_id)
) PARTITION BY HASH (mailbox_id);

CREATE INDEX ix_mail_folder_thread_mailbox_id_folder_id_latest_at_thread_id ON mail_folder_thread (mailbox_id, folder_id, latest_at, thread_id);

CREATE TABLE mail_message (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    thread_id uuid NOT NULL,
    folder_id uuid NOT NULL,
    uid bigint NOT NULL,
    change_sequence bigint NOT NULL,
    added_sequence bigint NOT NULL,
    kind smallint NOT NULL,
    received_at timestamptz NOT NULL,
    sent_at timestamptz,
    discarded_at timestamptz,
    message_id_header text COLLATE "C",
    in_reply_to text COLLATE "C",
    reference_ids text COLLATE "C",
    subject text COLLATE "C",
    from_name text COLLATE "C",
    from_address text COLLATE "C",
    addresses_json text COLLATE "C" NOT NULL,
    snippet text COLLATE "C" NOT NULL,
    size bigint NOT NULL,
    seen boolean NOT NULL,
    flagged boolean NOT NULL,
    answered boolean NOT NULL,
    forwarded boolean NOT NULL,
    draft boolean NOT NULL,
    deleted boolean NOT NULL,
    keywords text COLLATE "C" NOT NULL,
    attachment_count integer NOT NULL,
    structure_json text COLLATE "C" NOT NULL,
    body_id uuid NOT NULL,
    verdict_json text COLLATE "C",
    outbound_message_id uuid,
    delivery_json text COLLATE "C",
    search_key bigint NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) PARTITION BY HASH (mailbox_id);

CREATE UNIQUE INDEX ix_mail_message_mailbox_id_folder_id_uid ON mail_message (mailbox_id, folder_id, uid);

CREATE INDEX ix_mail_message_mailbox_id_thread_id_received_at ON mail_message (mailbox_id, thread_id, received_at);

CREATE INDEX ix_mail_message_mailbox_id_change_sequence ON mail_message (mailbox_id, change_sequence);

CREATE INDEX ix_mail_message_mailbox_id_message_id_header ON mail_message (mailbox_id, message_id_header);

CREATE INDEX ix_mail_message_mailbox_id_body_id ON mail_message (mailbox_id, body_id);

CREATE INDEX ix_mail_message_mailbox_id_search_key ON mail_message (mailbox_id, search_key);

CREATE INDEX ix_mail_message_outbound_message_id ON mail_message (outbound_message_id) WHERE outbound_message_id IS NOT NULL;

CREATE INDEX ix_mail_message_discarded_at ON mail_message (discarded_at) WHERE discarded_at IS NOT NULL;

CREATE TABLE mail_body (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    object_key text COLLATE "C",
    raw bytea NOT NULL,
    header bytea,
    size bigint NOT NULL,
    digest bytea NOT NULL,
    reference_count integer NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) PARTITION BY HASH (mailbox_id);

CREATE INDEX ix_mail_body_mailbox_id_digest ON mail_body (mailbox_id, digest);

CREATE INDEX ix_mail_body_created_at ON mail_body (created_at) WHERE object_key IS NULL;

CREATE INDEX ix_mail_body_object_key ON mail_body (object_key) WHERE object_key IS NOT NULL;

CREATE TABLE mail_removal (
    mailbox_id uuid NOT NULL,
    folder_id uuid NOT NULL,
    uid bigint NOT NULL,
    message_id uuid NOT NULL,
    change_sequence bigint NOT NULL,
    moved boolean NOT NULL,
    removed_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id, uid)
) PARTITION BY HASH (mailbox_id);

CREATE INDEX ix_mail_removal_mailbox_id_change_sequence ON mail_removal (mailbox_id, change_sequence);

CREATE INDEX ix_mail_removal_removed_at ON mail_removal (removed_at);

CREATE TABLE mail_search (
    mailbox_id uuid NOT NULL,
    message_id uuid NOT NULL,
    search_key bigint NOT NULL,
    terms text COLLATE "C" NOT NULL,
    PRIMARY KEY (mailbox_id, message_id)
) PARTITION BY HASH (mailbox_id);

CREATE TABLE mail_contact (
    mailbox_id uuid NOT NULL,
    address text COLLATE "C" NOT NULL,
    name text COLLATE "C",
    times_written integer NOT NULL,
    last_written_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, address)
) PARTITION BY HASH (mailbox_id);

CREATE TABLE mail_upload (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    file_name text COLLATE "C" NOT NULL,
    content_type text COLLATE "C" NOT NULL,
    content bytea NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (mailbox_id, id)
);

CREATE INDEX ix_mail_upload_expires_at ON mail_upload (expires_at);

CREATE TABLE mail_approval (
    mailbox_id uuid NOT NULL,
    id uuid NOT NULL,
    draft_id uuid NOT NULL,
    agent_connection_id uuid NOT NULL,
    fingerprint text COLLATE "C" NOT NULL,
    state smallint NOT NULL,
    requested_at timestamptz NOT NULL,
    decided_by_user_id uuid,
    decided_at timestamptz,
    PRIMARY KEY (mailbox_id, id)
);

CREATE INDEX ix_mail_approval_agent_connection_id_requested_at ON mail_approval (agent_connection_id, requested_at);

CREATE TABLE agent_activity (
    agent_connection_id uuid NOT NULL,
    id uuid NOT NULL,
    mailbox_id uuid,
    at timestamptz NOT NULL,
    action text COLLATE "C" NOT NULL,
    detail text COLLATE "C",
    refused boolean NOT NULL,
    PRIMARY KEY (agent_connection_id, id)
);

CREATE INDEX ix_agent_activity_at ON agent_activity (at);

CREATE TABLE object_deletion_mail (
    object_key text COLLATE "C" NOT NULL,
    delete_after timestamptz NOT NULL,
    attempts integer NOT NULL,
    PRIMARY KEY (object_key)
);

CREATE INDEX ix_object_deletion_mail_delete_after ON object_deletion_mail (delete_after);

CREATE TABLE transfer_chunk_mail (
    switch_id uuid NOT NULL,
    chunk_id text COLLATE "C" NOT NULL,
    table_name text COLLATE "C" NOT NULL,
    rows bigint NOT NULL,
    checksum text COLLATE "C" NOT NULL,
    applied_at timestamptz NOT NULL,
    PRIMARY KEY (switch_id, chunk_id)
);

CREATE INDEX ix_mail_search_terms ON mail_search USING gin (array_to_tsvector(string_to_array(terms, ' ')));

FOR number IN 0..15 LOOP
    EXECUTE format('CREATE TABLE mail_folder_p%s PARTITION OF mail_folder FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_folder_thread_p%s PARTITION OF mail_folder_thread FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_message_p%s PARTITION OF mail_message FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_body_p%s PARTITION OF mail_body FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_removal_p%s PARTITION OF mail_removal FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_search_p%s PARTITION OF mail_search FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
    EXECUTE format('CREATE TABLE mail_contact_p%s PARTITION OF mail_contact FOR VALUES WITH (MODULUS 16, REMAINDER %s)', lpad(number::text, 2, '0'), number);
END LOOP;
