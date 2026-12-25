use super::stored::{Named, stored};
use crate::records::{
    AcmeAccount, AcmeRenewal, AdminApiKey, AgentConnection, ApiKey, AppPassword, AuditEntry, Collection,
    CollectionItem, CollectionShare, CompanyRule, DashboardSession, DashboardUser, DkimKey, DmarcObservation,
    DmarcReport, DmarcReportRow, Domain, DomainRecordCheck, EncryptionKey, ExternalLogin, GatewayAddress,
    GatewayConnection, GatewayLink, GatewayLinkRequest, HeldMessage, HistoryDay, IdentityProvider,
    InboundDomainSettings, InboundRoute, Lease, LegalHold, MailGroup, MailGroupMember, MailImport, MailLabel, MailRule,
    MailTemplate, MailTimer, Mailbox, MailboxAddress, MailboxMember, MailboxPreference, MailboxSignature, OAuthClient,
    OAuthCode, ObjectEncryptionKey, PendingSignIn, PushSubscription, RecoveryCode, RelayRoute, SecondFactor,
    SenderRule, SendingAddress, SendingCounter, SentMailOutcome, Setting, SmtpCredential, StoredCertificate,
    Suppression, SwitchRole, SwitchStage, SwitchState, Tenant, TlsPolicy, TlsReportBucket, UsageSnapshot,
    UserAccessToken, UserPreference, VerpKey, WebhookEndpoint,
};

impl Named for SwitchRole {
    fn of_stored_name(name: &str) -> Option<Self> {
        Self::of_name(name)
    }
}

impl Named for SwitchStage {
    fn of_stored_name(name: &str) -> Option<Self> {
        Self::of_name(name)
    }
}

stored!(Tenant in "tenant" by ["id"] {
    id: id,
    name: text,
    slug: text,
    enabled: flag,
    created_at: time,
    store_attachments: flag,
    external_id: opt_text,
    quota_bytes: opt_int,
    policy_json: opt_text,
    sending_address_id: opt_id,
});

stored!(ApiKey in "api_key" by ["id"] {
    id: id,
    tenant_id: id,
    name: text,
    prefix: text,
    key_hash: bytes,
    scopes: text,
    created_at: time,
    last_used_at: opt_time,
    revoked_at: opt_time,
});

stored!(SmtpCredential in "smtp_credential" by ["id"] {
    id: id,
    tenant_id: id,
    user_name: text,
    password_hash: text,
    enabled: flag,
    created_at: time,
});

stored!(Domain in "domain" by ["id"] {
    id: id,
    tenant_id: id,
    name: text,
    status: kind,
    return_path_host: opt_text,
    return_path_verified: flag,
    created_at: time,
    last_checked_at: opt_time,
    next_check_at: opt_time,
    consecutive_failures: int,
    temporary_failure_since: opt_time,
    sending_paused: flag,
    last_error: opt_text,
});

stored!(SentMailOutcome in "sent_mail_outcome" by ["id"] {
    id: id,
    message_id: id,
    tenant_id: id,
    sender: text,
    recipient: opt_text,
    state: kind,
    smtp_code: opt_small,
    enhanced_code: opt_text,
    message: opt_text,
    mx_host: opt_text,
    at: time,
});

stored!(DkimKey in "dkim_key" by ["id"] {
    id: id,
    domain_id: id,
    selector: text,
    private_key_protected: bytes,
    public_key_base64: text,
    created_at: time,
    active: flag,
    retired_at: opt_time,
});

stored!(VerpKey in "verp_key" by ["key_id"] {
    key_id: small,
    key_protected: bytes,
    created_at: time,
    activates_at: time,
    retired_at: opt_time,
});

stored!(EncryptionKey in "encryption_key" by ["key_id"] {
    key_id: int,
    wrapped_key: bytes,
    wrapped_by: text,
    created_at: time,
});

stored!(ObjectEncryptionKey in "object_encryption_key" by ["key_id"] {
    key_id: int,
    key_protected: bytes,
    created_at: time,
});

stored!(Suppression in "suppression" by ["tenant_id", "address"] {
    tenant_id: id,
    address: text,
    reason: kind,
    source: opt_text,
    created_at: time,
    message_id: opt_id,
});

stored!(WebhookEndpoint in "webhook_endpoint" by ["id"] {
    id: id,
    tenant_id: id,
    url: text,
    secret_protected: bytes,
    event_types as "event_types_json": json,
    enabled: flag,
    disabled_reason: opt_text,
    disabled_at: opt_time,
    created_at: time,
    failing_since: opt_time,
});

stored!(DashboardUser in "dashboard_user" by ["id"] {
    id: id,
    user_name: text,
    password_hash: text,
    role: kind,
    tenant_id: opt_id,
    enabled: flag,
    created_at: time,
    external_id: opt_text,
    display_name: opt_text,
    scopes: opt_text,
    has_second_factor: flag,
});

stored!(DashboardSession in "dashboard_session" by ["id_hash"] {
    id_hash: bytes,
    user_id: id,
    csrf_token: text,
    created_at: time,
    last_seen_at: time,
    expires_at: time,
    is_remembered: flag,
    address: opt_text,
    program: opt_text,
    signed_in_by: text,
});

stored!(Setting in "setting" by ["tenant_id", "key"] {
    key: text,
    tenant_id: owner,
    value_json: text,
    updated_at: time,
});

stored!(TlsPolicy in "tls_policy" by ["id"] {
    id: id,
    domain_pattern: text,
    level: kind,
});

stored!(RelayRoute in "relay_route" by ["id"] {
    id: id,
    name: text,
    host: text,
    port: small,
    tls_mode: text,
    user_name: opt_text,
    password_protected: opt_bytes,
    priority: int,
    enabled: flag,
    domains as "domains_json": json,
    sending_domains as "sending_domains_json": json,
});

stored!(StoredCertificate in "certificate" by ["id"] {
    id: id,
    name: text,
    subjects as "subjects_json": json,
    not_before: time,
    not_after: time,
    chain_pem: text,
    private_key_protected: bytes,
    source: text,
    thumbprint: text,
    active: flag,
    version: int,
    created_at: time,
});

stored!(AcmeAccount in "acme_account" by ["id"] {
    id: id,
    directory_url: text,
    email: text,
    account_key_protected: bytes,
    account_url: opt_text,
    created_at: time,
});

stored!(AcmeRenewal in "acme_renewal" by ["certificate_name"] {
    certificate_name: text,
    status: text,
    last_attempt_at: opt_time,
    next_attempt_at: opt_time,
    failures: int,
    last_error: opt_text,
    challenge_state_json: opt_text,
    advice_json: opt_text,
});

stored!(Lease in "lease" by ["name"] {
    name: text,
    owner: text,
    lease_until: time,
    fencing_token: int,
});

stored!(DomainRecordCheck in "domain_record_check" by ["domain_id", "record_key"] {
    domain_id: id,
    record_key: text,
    status: text,
    found: opt_text,
    checked_at: time,
});

stored!(TlsReportBucket in "tls_rpt_bucket" by ["id"] {
    id: id,
    day: int,
    policy_domain: text,
    data_json: text,
    attempts: int,
    created_at: time,
});

stored!(SendingCounter in "sending_counter" by ["scope", "tenant_id", "domain", "window_kind", "window_index"] {
    scope: kind,
    tenant_id: id,
    domain: text,
    window as "window_kind": kind,
    window_index: int,
    count: int,
});

stored!(SwitchState in "switch_state" by ["id"] {
    switch_id: id,
    role: name,
    stage as "state": name,
    updated_at: time,
    detail: opt_text,
});

stored!(InboundDomainSettings in "inbound_domain_settings" by ["domain_id"] {
    domain_id: id,
    tenant_id: id,
    enabled: flag,
    dmarc_action: kind,
    max_message_bytes: opt_int,
    max_messages_per_minute: opt_int,
    max_messages_per_minute_per_remote: opt_int,
    max_stored_bytes: opt_int,
    retention_days: opt_int,
    updated_at: time,
});

stored!(InboundRoute in "inbound_route" by ["id"] {
    id: id,
    tenant_id: id,
    domain_id: id,
    name: text,
    order as "sort_order": int,
    enabled: flag,
    match_kind: kind,
    local_part: opt_text,
    plus_addressing: flag,
    action_kind: kind,
    webhook_endpoint_id: opt_id,
    webhook_format: kind,
    forward_to as "forward_to_json": json,
    created_at: time,
    updated_at: time,
});

stored!(Mailbox in "mailbox" by ["id"] {
    id: id,
    tenant_id: id,
    domain_id: id,
    address: text,
    display_name: text,
    status: kind,
    quota_bytes: opt_int,
    daily_send_limit: opt_int,
    external_id: opt_text,
    created_at: time,
    deleted_at: opt_time,
});

stored!(MailboxAddress in "mailbox_address" by ["address"] {
    address: text,
    mailbox_id: id,
    tenant_id: id,
    domain_id: id,
    is_primary: flag,
    created_at: time,
});

stored!(MailboxMember in "mailbox_member" by ["mailbox_id", "user_id"] {
    mailbox_id: id,
    user_id: id,
    permission: kind,
    created_at: time,
});

stored!(MailboxSignature in "mailbox_signature" by ["mailbox_id"] {
    mailbox_id: id,
    html: text,
    on_new_mail: flag,
    on_replies: flag,
    changed_at: time,
});

stored!(ExternalLogin in "user_external_login" by ["provider", "subject"] {
    provider: text,
    subject: text,
    user_id: id,
    created_at: time,
});

stored!(AdminApiKey in "admin_api_key" by ["id"] {
    id: id,
    name: text,
    prefix: text,
    key_hash: bytes,
    scopes: text,
    created_at: time,
    last_used_at: opt_time,
    revoked_at: opt_time,
});

stored!(UserAccessToken in "user_access_token" by ["token_hash"] {
    token_hash: bytes,
    user_id: id,
    agent_connection_id: opt_id,
    audience: opt_text,
    created_at: time,
    expires_at: time,
});

stored!(AppPassword in "app_password" by ["id"] {
    id: id,
    user_id: id,
    name: text,
    password_hash: bytes,
    created_at: time,
    last_used_at: opt_time,
});

stored!(AgentConnection in "agent_connection" by ["id"] {
    id: id,
    user_id: id,
    name: text,
    mailbox_ids as "mailbox_ids_json": json,
    can_draft: flag,
    can_organize: flag,
    send_mode: kind,
    recipient_rule: kind,
    recipients as "recipients_json": json,
    daily_send_limit: int,
    client_id: opt_text,
    key_hash: opt_bytes,
    refresh_token_hash: opt_bytes,
    previous_refresh_token_hash: opt_bytes,
    refresh_token_rotated_at: opt_time,
    refresh_secret: opt_bytes,
    send_day: int,
    send_count: int,
    created_at: time,
    last_used_at: opt_time,
    revoked_at: opt_time,
});

stored!(OAuthClient in "oauth_client" by ["client_id"] {
    client_id: text,
    name: text,
    redirect_uris as "redirect_uris_json": json,
    created_at: time,
});

stored!(OAuthCode in "oauth_code" by ["code_hash"] {
    code_hash: bytes,
    agent_connection_id: id,
    client_id: text,
    redirect_uri: text,
    code_challenge: text,
    resource: text,
    expires_at: time,
});

stored!(MailImport in "mail_import" by ["id"] {
    id: id,
    mailbox_id: id,
    user_id: id,
    source: kind,
    state: kind,
    source_name: text,
    connection_protected: opt_bytes,
    progress_json: text,
    total_messages: int,
    copied_messages: int,
    skipped_messages: int,
    last_error: opt_text,
    created_at: time,
    finished_at: opt_time,
});

stored!(GatewayLink in "gateway_link" by ["id"] {
    id: id,
    tenant_id: id,
    user_id: id,
    domain_id: id,
    name: text,
    secret_hash: bytes,
    send_day: int,
    send_count: int,
    created_at: time,
    last_connected_at: time,
});

stored!(GatewayAddress in "gateway_address" by ["address"] {
    address: text,
    link_id: id,
    domain_id: id,
    created_at: time,
});

stored!(GatewayLinkRequest in "gateway_link_request" by ["secret_hash"] {
    secret_hash: bytes,
    code: text,
    name: text,
    asked_from: text,
    created_at: time,
    expires_at: time,
});

stored!(GatewayConnection in "gateway_connection" by ["id"] {
    id: id,
    url: text,
    name: text,
    secret_protected: bytes,
    domain_id: id,
    address: text,
    created_at: time,
});

stored!(UsageSnapshot in "usage_snapshot" by ["day", "tenant_id", "domain_id", "mailbox_id"] {
    day: int,
    tenant_id: id,
    domain_id: id,
    mailbox_id: id,
    mailbox_bytes: int,
    inbound_bytes: int,
    history_bytes: int,
    message_count: int,
});

stored!(HistoryDay in "history_usage" by ["day", "tenant_id", "domain_id"] {
    day: int,
    tenant_id: id,
    domain_id: owner,
    bytes: int,
});

stored!(SecondFactor in "second_factor" by ["id"] {
    id: id,
    user_id: id,
    kind: kind,
    name: text,
    secret_protected: opt_bytes,
    credential: opt_bytes,
    public_key: opt_bytes,
    sign_count: int,
    last_step: int,
    created_at: time,
    last_used_at: opt_time,
});

stored!(RecoveryCode in "recovery_code" by ["code_hash"] {
    code_hash: bytes,
    user_id: id,
    created_at: time,
});

stored!(PendingSignIn in "pending_sign_in" by ["token_hash"] {
    token_hash: bytes,
    user_id: opt_id,
    challenge: bytes,
    is_remembered: flag,
    expires_at: time,
});

stored!(IdentityProvider in "identity_provider" by ["tenant_id"] {
    tenant_id: id,
    name: text,
    issuer: text,
    client_id: text,
    client_secret_protected: opt_bytes,
    links_by_address: flag,
    enabled: flag,
    created_at: time,
    changed_at: time,
});

stored!(AuditEntry in "audit_entry" by ["id"] {
    id: id,
    at: time,
    tenant_id: owner,
    actor_kind: kind,
    actor_id: opt_id,
    actor_name: text,
    address: opt_text,
    action: text,
    object_kind: text,
    object_key: opt_text,
    object_name: opt_text,
    detail_json: text,
});

stored!(SenderRule in "sender_rule" by ["id"] {
    id: id,
    tenant_id: id,
    mailbox_id: owner,
    pattern: text,
    is_trusted: flag,
    created_at: time,
});

stored!(CompanyRule in "company_rule" by ["id"] {
    id: id,
    tenant_id: id,
    order as "sort_order": int,
    name: text,
    enabled: flag,
    direction: kind,
    rule_json: text,
    changed_at: time,
});

stored!(MailGroup in "mail_group" by ["id"] {
    id: id,
    tenant_id: id,
    domain_id: id,
    address: text,
    name: text,
    who_may_write: kind,
    is_moderated: flag,
    external_id: opt_text,
    created_at: time,
});

stored!(MailGroupMember in "mail_group_member" by ["group_id", "address"] {
    group_id: id,
    address: text,
    is_moderator: flag,
    created_at: time,
});

stored!(LegalHold in "legal_hold" by ["id"] {
    id: id,
    tenant_id: id,
    name: text,
    mailbox_ids as "mailbox_ids_json": json,
    created_by: text,
    created_at: time,
    released_at: opt_time,
});

stored!(DmarcReport in "dmarc_report" by ["id"] {
    id: id,
    tenant_id: id,
    domain_id: id,
    reporter: text,
    report_name: text,
    begins_at: time,
    ends_at: time,
    policy_json: text,
    received_at: time,
});

stored!(DmarcReportRow in "dmarc_report_row" by ["dmarc_report_id", "position"] {
    dmarc_report_id: id,
    position: int,
    source: text,
    message_count: int,
    disposition: text,
    dkim: text,
    spf: text,
    header_from: text,
});

stored!(DmarcObservation in "dmarc_observation" by [
    "day", "policy_domain", "source", "header_from", "envelope_from", "disposition", "dkim", "spf"
] {
    day: int,
    policy_domain: text,
    source: text,
    header_from: text,
    envelope_from: text,
    disposition: text,
    dkim: text,
    spf: text,
    policy_json: text,
    message_count: int,
});

stored!(PushSubscription in "push_subscription" by ["id"] {
    id: id,
    user_id: id,
    endpoint: text,
    client_key: bytes,
    auth_secret: bytes,
    program: text,
    created_at: time,
});

stored!(UserPreference in "user_preference" by ["user_id"] {
    user_id: id,
    value_json: text,
    changed_at: time,
});

stored!(SendingAddress in "sending_address" by ["id"] {
    id: id,
    name: text,
    address: text,
    host_name: text,
    enabled: flag,
    created_at: time,
});

stored!(Collection in "collection" by ["id"] {
    id: id,
    user_id: id,
    kind: kind,
    name: text,
    color: opt_text,
    change_sequence: int,
    created_at: time,
});

stored!(CollectionItem in "collection_item" by ["collection_id", "id"] {
    collection_id: id,
    id: id,
    name: text,
    uid: text,
    content: text,
    starts_at: opt_time,
    ends_at: opt_time,
    is_recurring: flag,
    search_text: text,
    change_sequence: int,
    deleted_at: opt_time,
});

stored!(CollectionShare in "collection_share" by ["collection_id", "user_id"] {
    collection_id: id,
    user_id: id,
    can_write: flag,
    created_at: time,
});

stored!(MailRule in "mail_rule" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    order as "sort_order": int,
    name: text,
    enabled: flag,
    rule_json: text,
    changed_at: time,
});

stored!(MailboxPreference in "mailbox_preference" by ["mailbox_id"] {
    mailbox_id: id,
    auto_reply_json: opt_text,
    forward_json: opt_text,
    changed_at: time,
});

stored!(MailLabel in "mail_label" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    name: text,
    color: text,
    keyword: text,
});

stored!(MailTemplate in "mail_template" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    name: text,
    subject: text,
    html: text,
    changed_at: time,
});

stored!(MailTimer in "mail_timer" by ["mailbox_id", "message_id"] {
    mailbox_id: id,
    message_id: id,
    kind: kind,
    due_at: time,
    user_id: id,
    return_folder_id: opt_id,
});

stored!(HeldMessage in "held_message" by ["mailbox_id", "id"] {
    mailbox_id: id,
    id: id,
    tenant_id: id,
    body_id: id,
    received_at: time,
    removed_at: time,
    subject: opt_text,
    from_name: opt_text,
    from_address: opt_text,
    addresses_json: text,
    snippet: text,
    size: int,
    attachment_count: int,
    structure_json: text,
    terms: text,
});
