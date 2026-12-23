use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    CancelledDelivery, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, Domain, DomainStatus, Mailbox, Tenant,
    WebhookEndpoint, WebhookEventDraft,
};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

pub const DELIVERED: &str = "message.delivered";
pub const DEFERRED: &str = "message.deferred";
pub const BOUNCED: &str = "message.bounced";
pub const EXPIRED: &str = "message.expired";
pub const SUPPRESSED: &str = "message.suppressed";
pub const COMPLAINED: &str = "message.complained";
pub const CANCELLED: &str = "message.cancelled";
pub const ENDPOINT_DISABLED: &str = "webhook.endpoint.disabled";
pub const INBOUND_MESSAGE_RECEIVED: &str = "inbound.message.received";
pub const INBOUND_ACTION_FAILED: &str = "inbound.action.failed";
pub const DOMAIN_STATUS_CHANGED: &str = "domain.status.changed";
pub const TENANT_QUOTA_WARNING: &str = "tenant.quota.warning";
pub const MAILBOX_MESSAGE_RECEIVED: &str = "mailbox.message.received";
pub const MAILBOX_QUOTA_WARNING: &str = "mailbox.quota.warning";
pub const MAILBOX_APPROVAL_REQUESTED: &str = "mailbox.approval.requested";

pub const MESSAGE_EVENT_TYPES: [&str; 7] =
    [DELIVERED, DEFERRED, BOUNCED, EXPIRED, SUPPRESSED, COMPLAINED, CANCELLED];
pub const INBOUND_EVENT_TYPES: [&str; 1] = [INBOUND_ACTION_FAILED];

#[derive(Serialize)]
struct Event<'a, T> {
    id: String,
    #[serde(rename = "type")]
    event_type: &'a str,
    timestamp: String,
    data: T,
}

#[derive(Serialize)]
struct DeliveryData<'a> {
    message_id: String,
    delivery_id: String,
    from: &'a str,
    recipient: &'a str,
    attempt: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    smtp_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enhanced_code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mx_host: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_attempt_at: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    possible_duplicate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls: Option<TlsData<'a>>,
}

#[derive(Serialize)]
struct TlsData<'a> {
    used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cipher: Option<&'a str>,
    verified: bool,
}

#[derive(Serialize)]
struct EndpointDisabledData<'a> {
    endpoint_id: String,
    url: &'a str,
    reason: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct InboundActionFailure<'a> {
    pub inbound_id: Uuid,
    pub route_id: Option<Uuid>,
    pub action: &'a str,
    pub error: &'a str,
    pub attempts: i64,
    pub suppressed_events: u64,
}

#[derive(Serialize)]
struct InboundActionFailedData<'a> {
    inbound_id: String,
    route_id: Option<String>,
    action: &'a str,
    error: &'a str,
    attempts: i64,
    #[serde(skip_serializing_if = "is_zero")]
    suppressed: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ReportedOutcome<'a> {
    pub message_id: Option<Uuid>,
    pub recipient: Option<&'a str>,
    pub original_message_id: Option<&'a str>,
    pub enhanced_code: Option<&'a str>,
    pub response: Option<&'a str>,
    pub feedback_type: Option<&'a str>,
}

#[derive(Serialize)]
struct ReportedOutcomeData<'a> {
    message_id: Option<String>,
    recipient: Option<&'a str>,
    original_message_id: Option<&'a str>,
    enhanced_code: Option<&'a str>,
    response: Option<&'a str>,
    feedback_type: Option<&'a str>,
    asynchronous: bool,
}

#[derive(Serialize)]
struct DomainStatusData<'a> {
    tenant_id: String,
    tenant_external_id: Option<&'a str>,
    domain_id: String,
    domain: &'a str,
    status: &'static str,
    previous_status: &'static str,
    sending_paused: bool,
}

#[derive(Serialize)]
struct MailboxData<'a> {
    tenant_id: String,
    tenant_external_id: Option<&'a str>,
    mailbox_id: String,
    mailbox_external_id: Option<&'a str>,
    address: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct ReceivedMail<'a> {
    pub message_id: Uuid,
    pub users: &'a [NotifiedUser],
    pub from_name: Option<&'a str>,
    pub from_address: &'a str,
    pub subject: &'a str,
    pub snippet: &'a str,
    pub unseen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifiedUser {
    pub id: Uuid,
    pub external_id: Option<String>,
}

#[derive(Serialize)]
struct UserData<'a> {
    user_id: String,
    user_external_id: Option<&'a str>,
}

#[derive(Serialize)]
struct ReceivedMailData<'a> {
    #[serde(flatten)]
    mailbox: MailboxData<'a>,
    message_id: String,
    users: Vec<UserData<'a>>,
    from_name: Option<&'a str>,
    from_address: &'a str,
    subject: &'a str,
    snippet: &'a str,
    unseen: i64,
}

#[derive(Serialize)]
struct TenantData<'a> {
    tenant_id: String,
    tenant_external_id: Option<&'a str>,
}

#[derive(Serialize)]
struct QuotaWarningData<T> {
    #[serde(flatten)]
    owner: T,
    used_bytes: i64,
    quota_bytes: i64,
    used_percent: i64,
}

impl<T> QuotaWarningData<T> {
    fn new(owner: T, used_bytes: i64, quota_bytes: i64) -> Self {
        let used_percent = used_bytes.saturating_mul(100) / quota_bytes.max(1);
        Self { owner, used_bytes, quota_bytes, used_percent }
    }
}

#[derive(Debug, Clone)]
pub struct RequestedApproval<'a> {
    pub approval_id: Uuid,
    pub draft_id: Uuid,
    pub user: NotifiedUser,
    pub connection_name: &'a str,
    pub subject: &'a str,
}

#[derive(Serialize)]
struct ApprovalRequestedData<'a> {
    #[serde(flatten)]
    mailbox: MailboxData<'a>,
    approval_id: String,
    draft_id: String,
    user_id: String,
    user_external_id: Option<&'a str>,
    connection_name: &'a str,
    subject: &'a str,
}

pub fn webhook_id_of(event_id: Uuid) -> String {
    format!("evt_{}", ids::compact(event_id))
}

pub fn type_for(outcome: DeliveryOutcome) -> Option<&'static str> {
    match outcome {
        DeliveryOutcome::Delivered => Some(DELIVERED),
        DeliveryOutcome::Deferred { .. } => Some(DEFERRED),
        DeliveryOutcome::Failed => Some(BOUNCED),
        DeliveryOutcome::Expired => Some(EXPIRED),
        DeliveryOutcome::Suppressed => Some(SUPPRESSED),
        DeliveryOutcome::Held { .. } | DeliveryOutcome::Cancelled | DeliveryOutcome::AbortedBySwitch => None,
    }
}

pub fn for_attempt(delivery: &ClaimedDelivery, attempt: &DeliveryAttempt) -> Option<WebhookEventDraft> {
    let event_type = type_for(attempt.outcome)?;
    let next_attempt_at = match attempt.outcome {
        DeliveryOutcome::Deferred { next_attempt_at } => Some(timestamps::iso_milliseconds(next_attempt_at)),
        _ => None,
    };
    let data = DeliveryData {
        message_id: ids::compact(delivery.message_id),
        delivery_id: ids::compact(delivery.delivery_id),
        from: delivery.envelope_from.as_str(),
        recipient: delivery.recipient.as_str(),
        attempt: delivery.attempt + 1,
        smtp_code: attempt.smtp_code,
        enhanced_code: attempt.enhanced_code.as_deref(),
        response: attempt.message.as_deref(),
        mx_host: attempt.mx_host.as_deref(),
        next_attempt_at,
        possible_duplicate: attempt.possible_duplicate || delivery.possible_duplicate,
        tls: attempt.tls.as_ref().map(|tls| TlsData {
            used: tls.used,
            version: tls.version.as_deref(),
            cipher: tls.cipher_suite.as_deref(),
            verified: tls.verified,
        }),
    };
    Some(draft(event_type, attempt.at, data))
}

pub fn for_cancelled(cancelled: &CancelledDelivery) -> WebhookEventDraft {
    let data = DeliveryData {
        message_id: ids::compact(cancelled.message_id),
        delivery_id: ids::compact(cancelled.delivery_id),
        from: &cancelled.envelope_from,
        recipient: &cancelled.recipient,
        attempt: cancelled.attempt,
        smtp_code: None,
        enhanced_code: None,
        response: None,
        mx_host: None,
        next_attempt_at: None,
        possible_duplicate: cancelled.possible_duplicate,
        tls: None,
    };
    draft(CANCELLED, cancelled.at, data)
}

pub fn endpoint_disabled(endpoint: &WebhookEndpoint, reason: &str, at: OffsetDateTime) -> WebhookEventDraft {
    let data = EndpointDisabledData { endpoint_id: ids::compact(endpoint.id), url: &endpoint.url, reason };
    draft(ENDPOINT_DISABLED, at, data)
}

pub fn inbound_action_failed(failure: &InboundActionFailure<'_>, at: OffsetDateTime) -> WebhookEventDraft {
    let data = InboundActionFailedData {
        inbound_id: ids::compact(failure.inbound_id),
        route_id: failure.route_id.map(ids::compact),
        action: failure.action,
        error: failure.error,
        attempts: failure.attempts,
        suppressed: failure.suppressed_events,
    };
    draft(INBOUND_ACTION_FAILED, at, data)
}

pub fn for_reported_outcome(
    event_type: &str,
    reported: &ReportedOutcome<'_>,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let data = ReportedOutcomeData {
        message_id: reported.message_id.map(ids::compact),
        recipient: reported.recipient,
        original_message_id: reported.original_message_id,
        enhanced_code: reported.enhanced_code,
        response: reported.response,
        feedback_type: reported.feedback_type,
        asynchronous: true,
    };
    draft(event_type, at, data)
}

pub fn domain_status_changed(
    tenant: &Tenant,
    domain: &Domain,
    previous: DomainStatus,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let data = DomainStatusData {
        tenant_id: ids::compact(tenant.id),
        tenant_external_id: tenant.external_id.as_deref(),
        domain_id: ids::compact(domain.id),
        domain: &domain.name,
        status: domain.status.name(),
        previous_status: previous.name(),
        sending_paused: domain.sending_paused,
    };
    draft(DOMAIN_STATUS_CHANGED, at, data)
}

pub fn mailbox_message_received(
    tenant: &Tenant,
    mailbox: &Mailbox,
    mail: &ReceivedMail<'_>,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let user = |user: &NotifiedUser| UserData {
        user_id: ids::compact(user.id),
        user_external_id: user.external_id.as_deref(),
    };
    let data = ReceivedMailData {
        mailbox: mailbox_data(tenant, mailbox),
        message_id: ids::compact(mail.message_id),
        users: mail.users.iter().map(user).collect(),
        from_name: mail.from_name,
        from_address: mail.from_address,
        subject: mail.subject,
        snippet: mail.snippet,
        unseen: mail.unseen,
    };
    draft(MAILBOX_MESSAGE_RECEIVED, at, data)
}

pub fn mailbox_quota_warning(
    tenant: &Tenant,
    mailbox: &Mailbox,
    used_bytes: i64,
    quota_bytes: i64,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let data = QuotaWarningData::new(mailbox_data(tenant, mailbox), used_bytes, quota_bytes);
    draft(MAILBOX_QUOTA_WARNING, at, data)
}

pub fn tenant_quota_warning(
    tenant: &Tenant,
    used_bytes: i64,
    quota_bytes: i64,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let owner = TenantData {
        tenant_id: ids::compact(tenant.id),
        tenant_external_id: tenant.external_id.as_deref(),
    };
    draft(TENANT_QUOTA_WARNING, at, QuotaWarningData::new(owner, used_bytes, quota_bytes))
}

pub fn mailbox_approval_requested(
    tenant: &Tenant,
    mailbox: &Mailbox,
    approval: &RequestedApproval<'_>,
    at: OffsetDateTime,
) -> WebhookEventDraft {
    let data = ApprovalRequestedData {
        mailbox: mailbox_data(tenant, mailbox),
        approval_id: ids::compact(approval.approval_id),
        draft_id: ids::compact(approval.draft_id),
        user_id: ids::compact(approval.user.id),
        user_external_id: approval.user.external_id.as_deref(),
        connection_name: approval.connection_name,
        subject: approval.subject,
    };
    draft(MAILBOX_APPROVAL_REQUESTED, at, data)
}

fn mailbox_data<'a>(tenant: &'a Tenant, mailbox: &'a Mailbox) -> MailboxData<'a> {
    MailboxData {
        tenant_id: ids::compact(tenant.id),
        tenant_external_id: tenant.external_id.as_deref(),
        mailbox_id: ids::compact(mailbox.id),
        mailbox_external_id: mailbox.external_id.as_deref(),
        address: &mailbox.address,
    }
}

fn draft(event_type: &str, at: OffsetDateTime, data: impl Serialize) -> WebhookEventDraft {
    let event_id = ids::new_id_at(at);
    let event =
        Event { id: webhook_id_of(event_id), event_type, timestamp: timestamps::iso_milliseconds(at), data };
    let payload_json = serde_json::to_string(&event).expect("an event holds only text, numbers and flags");
    WebhookEventDraft { event_id, event_type: event_type.to_owned(), payload_json }
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
