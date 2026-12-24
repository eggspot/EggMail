use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use axum::routing::{get, post};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    DkimKey, Domain, DomainRemoval, DomainStatus, InboundDomainSettings, InboundMessageQuery, MailboxQuery,
};
use http::{HeaderValue, header};
use serde::{Deserialize, Serialize};

use super::answers::{self, Answer, optional_time};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::ApiError;
use super::text::is_blank;
use super::{Api, BASE_PATH};
use crate::domains::checker::{Finding, RecordStatus};
use crate::domains::records::ExpectedRecord;
use crate::domains::verification::LastCheck;
use crate::domains::{dkim_keys, mta_sts_policy, names, zone_file};

const ALREADY_REGISTERED: &str = "This domain is already registered.";
const BUSY: &str = "A check or rotation of this domain is running; retry in a moment.";
const RETRY_AFTER_RUNNING_CHECK: Duration = Duration::from_secs(5);
const MAY_LIST: [Scope; 5] = [Scope::Domains, Scope::Mailboxes, Scope::People, Scope::Read, Scope::InboundRead];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDomainRequest {
    name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DomainAnswer {
    id: String,
    name: String,
    status: &'static str,
    sending_paused: bool,
    created_at: String,
    last_checked_at: Option<String>,
    next_check_at: Option<String>,
    last_error: Option<String>,
    return_path_verified: bool,
    ready_to_send: bool,
    records: Vec<RecordAnswer>,
    dkim: DkimKeyAnswer,
    dkim_keys: Vec<DkimKeyAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordsAnswer {
    id: String,
    name: String,
    ready_to_send: bool,
    checked_at: Option<String>,
    records: Vec<RecordAnswer>,
    zone_file: String,
    mta_sts_policy: Option<PolicyAnswer>,
}

#[derive(Serialize)]
struct RecordAnswer {
    #[serde(rename = "type")]
    record_type: &'static str,
    host: String,
    value: String,
    ttl: u32,
    purpose: &'static str,
    status: &'static str,
    found: Option<String>,
    expected: String,
    required: bool,
    note: String,
    publishable: bool,
}

#[derive(Serialize)]
struct PolicyAnswer {
    url: String,
    host: String,
    content: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DkimKeyAnswer {
    selector: String,
    public_key: String,
    active: bool,
    created_at: String,
    retired_at: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/domains", get(list).post(create))
        .route("/domains/{id}", get(show).delete(remove))
        .route("/domains/{id}/records", get(records))
        .route("/domains/{id}/verify", post(verify))
        .route("/domains/{id}/dkim/rotate", post(rotate_key).delete(cancel_rotation))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant_with_one_of(&MAY_LIST).await?;
    let domains = call.api.storage.config.domains(Some(caller.tenant.id)).await?;
    let mut answers = Vec::with_capacity(domains.len());
    for domain in domains {
        answers.push(domain_answer(&call.api, domain).await?);
    }

    answers::ok(&answers)
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    answers::ok(&domain_answer(&call.api, domain).await?)
}

async fn records(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    let verification = &call.api.verification;
    let keys = call.api.storage.config.dkim_keys(domain.id).await?;
    let plan = verification.plan(&domain, &keys).await?;
    let zone_file = zone_file::render(&domain.name, &plan);
    if call.query().value("format").is_some_and(|format| format.eq_ignore_ascii_case("zone")) {
        let mut response = Response::new(Body::from(zone_file));
        let content_type = HeaderValue::from_static("text/plain; charset=utf-8");
        response.headers_mut().insert(header::CONTENT_TYPE, content_type);
        return Ok(response);
    }

    let last_check = verification.last_check(domain.id).await?;
    let policy = verification.registrar().options.served_policy.as_ref().map(|policy| PolicyAnswer {
        url: mta_sts_policy::url_of(&domain.name),
        host: mta_sts_policy::host_of(&domain.name),
        content: policy.text(),
    });
    answers::ok(&RecordsAnswer {
        id: ids::compact(domain.id),
        ready_to_send: is_ready_to_send(&domain),
        checked_at: optional_time(last_check.as_ref().map(|check| check.checked_at)),
        records: plan.iter().map(|record| record_answer(&domain, record, last_check.as_ref())).collect(),
        zone_file,
        mta_sts_policy: policy,
        name: domain.name,
    })
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let name = usable_name(call.read::<NewDomainRequest>().await?.name.as_deref())?;
    let (config, max_domains) = (&call.api.storage.config, call.api.limits().max_domains_per_tenant);
    if config.domains(Some(caller.tenant.id)).await?.len() >= max_domains {
        return Err(ApiError::invalid("name", format!("At most {max_domains} domains per tenant.")));
    }

    let already_registered = || ApiError::invalid("name", ALREADY_REGISTERED);
    if config.find_domain(&name).await?.is_some() {
        return Err(already_registered());
    }

    let registered = call.api.verification.registrar().register(caller.tenant.id, &name).await;
    let registered =
        registered.map_err(|error| if error.is_conflict() { already_registered() } else { error.into() })?;
    let location = format!("{BASE_PATH}/domains/{}", ids::compact(registered.domain.id));
    answers::created(&location, &domain_answer(&call.api, registered.domain).await?)
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    let lock = call.api.verification.try_lock(domain.id).await?.ok_or_else(|| ApiError::conflict(BUSY))?;
    let removed = remove_locked(&call, &caller, &domain).await;
    lock.release().await;
    removed?;
    answers::no_content()
}

async fn remove_locked(call: &Call, caller: &TenantCaller, domain: &Domain) -> Result<(), ApiError> {
    let query = call.query();
    let is_asked = |name: &str| query.value(name) == Some("true");
    let (purges_mailboxes, purges_messages) = (is_asked("purgeMailboxes"), is_asked("purgeInbound"));
    let config = &call.api.storage.config;
    let of_domain = MailboxQuery { domain_id: Some(domain.id), limit: 1, ..MailboxQuery::default() };
    let has_mailboxes = !config.mailboxes(&of_domain).await?.items.is_empty();
    if has_mailboxes {
        check_mailbox_purge(caller, purges_mailboxes)?;
    }

    remove_received_mail(call, caller, domain, purges_messages).await?;
    match config.delete_domain(domain.id, purges_mailboxes).await? {
        DomainRemoval::Removed => {}
        DomainRemoval::HasMailboxes => return Err(mailboxes_exist()),
    }

    call.api.inbound_changes.note();
    call.api.verification.registrar().changes.note();
    Ok(())
}

fn check_mailbox_purge(caller: &TenantCaller, is_asked: bool) -> Result<(), ApiError> {
    if !is_asked {
        return Err(mailboxes_exist());
    }

    require_purge_scope(caller, "purgeMailboxes=true deletes mailboxes with their mail and needs")
}

fn require_purge_scope(caller: &TenantCaller, what: &str) -> Result<(), ApiError> {
    let scope = Scope::InboundWrite;
    if caller.caller.has_scope(scope) {
        return Ok(());
    }

    Err(ApiError::forbidden(format!("{what} the '{}' scope.", scope.name())))
}

fn mailboxes_exist() -> ApiError {
    let scope = Scope::InboundWrite.name();
    ApiError::conflict(format!(
        "The domain still has mailboxes. Delete them first, or pass purgeMailboxes=true to delete them and their mail \
         with the domain (needs the '{scope}' scope)."
    ))
    .reason("mailboxes_exist")
}

async fn remove_received_mail(
    call: &Call,
    caller: &TenantCaller,
    domain: &Domain,
    is_asked: bool,
) -> Result<(), ApiError> {
    let (storage, tenant_id) = (&call.api.storage, caller.tenant.id);
    let of_domain = InboundMessageQuery { domain_id: Some(domain.id), ..InboundMessageQuery::of_tenant(tenant_id) };
    let first = InboundMessageQuery { limit: 1, ..of_domain.clone() };
    if storage.inbound.search(&first).await?.items.is_empty() {
        return Ok(());
    }

    if !is_asked {
        let scope = Scope::InboundWrite.name();
        let detail = format!(
            "The domain still has received messages. Delete them first, or pass purgeInbound=true to delete them with \
             the domain (needs the '{scope}' scope)."
        );
        let refusal = ApiError::conflict(detail).reason("inbound_messages_exist");
        if !caller.caller.has_scope(Scope::InboundRead) {
            return Err(refusal);
        }

        let usage = storage.inbound.usage(Some(tenant_id), Some(domain.id)).await?;
        return Err(refusal.with("messages", usage.messages));
    }

    require_purge_scope(caller, "purgeInbound=true deletes received mail and needs")?;
    let settings = storage.config.inbound_settings(domain.id).await?;
    if let Some(settings) = settings.filter(|settings| settings.enabled) {
        let stopped = InboundDomainSettings { enabled: false, updated_at: call.api.clock.now(), ..settings };
        storage.config.upsert_inbound_settings(&stopped).await?;
        call.api.inbound_changes.note();
    }

    storage.inbound.delete_matching(&of_domain).await?;
    Ok(())
}

async fn verify(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    let verification = &call.api.verification;
    let schedule = &verification.registrar().schedule;
    let wait = schedule.wait_before_verify_now(domain.last_checked_at, call.api.clock.now());
    if !wait.is_zero() {
        return Err(ApiError::rate_limited("Verify now is limited to once per 30 seconds per domain.", wait));
    }

    let lock = verification.try_lock(domain.id).await?.ok_or_else(|| {
        ApiError::rate_limited("A check of this domain is already running.", RETRY_AFTER_RUNNING_CHECK)
    })?;
    let checked = verification.check(domain.id).await;
    lock.release().await;
    let checked = checked?.ok_or_else(unknown_domain)?;
    answers::ok(&domain_answer(&call.api, checked).await?)
}

async fn rotate_key(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    let lock = call.api.verification.try_lock(domain.id).await?.ok_or_else(|| ApiError::conflict(BUSY))?;
    let rotated = rotate_locked(&call.api, &domain).await;
    lock.release().await;
    answers::ok(&domain_answer(&call.api, rotated?).await?)
}

async fn rotate_locked(api: &Api, domain: &Domain) -> Result<Domain, ApiError> {
    let (config, registrar) = (&api.storage.config, api.verification.registrar());
    let keys = config.dkim_keys(domain.id).await?;
    if keys.iter().any(is_pending) {
        let detail = "A key rotation is already in progress: publish the new DNS record (signing switches to the new \
                      key once it is found) or cancel it with DELETE.";
        return Err(ApiError::conflict(detail));
    }

    let now = api.clock.now();
    let selector = dkim_keys::next_selector(&keys, now);
    let key = dkim_keys::create(domain.id, selector, Arc::clone(&api.secrets), now, false).await?;
    config.add_dkim_key(&key).await?;
    let mut current = config.domain(domain.id).await?.ok_or_else(unknown_domain)?;
    let soon = registrar.schedule.first_check_at(now);
    if current.next_check_at.is_none_or(|next| next > soon) {
        current.next_check_at = Some(soon);
        config.upsert_domain(&current).await?;
        registrar.changes.note();
    }

    Ok(current)
}

async fn cancel_rotation(call: Call) -> Answer {
    let caller = call.tenant(Scope::Domains).await?;
    let domain = find(&call, &caller).await?;
    let config = &call.api.storage.config;
    let mut pending = config.dkim_keys(domain.id).await?;
    pending.retain(is_pending);
    if pending.is_empty() {
        return Err(ApiError::not_found("No key rotation is pending."));
    }

    for key in pending {
        config.delete_pending_dkim_key(domain.id, key.id).await?;
    }

    answers::ok(&domain_answer(&call.api, domain).await?)
}

pub async fn find(call: &Call, caller: &TenantCaller) -> Result<Domain, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_domain)?;
    let domain = call.api.storage.config.domain(id).await?;
    domain.filter(|domain| domain.tenant_id == caller.tenant.id).ok_or_else(unknown_domain)
}

fn unknown_domain() -> ApiError {
    ApiError::not_found("Domain not found.")
}

fn usable_name(name: Option<&str>) -> Result<String, ApiError> {
    if is_blank(name) {
        return Err(ApiError::invalid("name", "A domain name is required."));
    }

    let problem = "Enter a valid domain name such as mail.example.com.";
    name.and_then(names::normalize).ok_or_else(|| ApiError::invalid("name", problem))
}

fn is_pending(key: &DkimKey) -> bool {
    !key.active && key.retired_at.is_none()
}

fn is_ready_to_send(domain: &Domain) -> bool {
    matches!(domain.status, DomainStatus::Verified | DomainStatus::TemporaryFailure) && !domain.sending_paused
}

async fn domain_answer(api: &Api, domain: Domain) -> Result<DomainAnswer, ApiError> {
    let mut keys = api.storage.config.dkim_keys(domain.id).await?;
    keys.sort_by_key(|key| (key.created_at, key.id));
    let plan = api.verification.plan(&domain, &keys).await?;
    let last_check = api.verification.last_check(domain.id).await?;
    let dkim_keys: Vec<_> = keys.into_iter().map(key_answer).collect();
    let created_at = timestamps::iso_milliseconds(domain.created_at);
    let no_key = || DkimKeyAnswer {
        selector: String::new(),
        public_key: String::new(),
        active: false,
        created_at: created_at.clone(),
        retired_at: None,
    };
    Ok(DomainAnswer {
        id: ids::compact(domain.id),
        status: domain.status.name(),
        sending_paused: domain.sending_paused,
        last_checked_at: optional_time(domain.last_checked_at),
        next_check_at: optional_time(domain.next_check_at),
        return_path_verified: domain.return_path_verified,
        ready_to_send: is_ready_to_send(&domain),
        records: plan.iter().map(|record| record_answer(&domain, record, last_check.as_ref())).collect(),
        dkim: dkim_keys.last().cloned().unwrap_or_else(no_key),
        dkim_keys,
        created_at,
        name: domain.name,
        last_error: domain.last_error,
    })
}

fn key_answer(key: DkimKey) -> DkimKeyAnswer {
    DkimKeyAnswer {
        selector: key.selector,
        public_key: key.public_key_base64,
        active: key.active,
        created_at: timestamps::iso_milliseconds(key.created_at),
        retired_at: optional_time(key.retired_at),
    }
}

fn record_answer(domain: &Domain, record: &ExpectedRecord, last_check: Option<&LastCheck>) -> RecordAnswer {
    let finding = last_check.and_then(|check| check.findings.get(&record.key())).cloned();
    let finding = finding.unwrap_or_else(|| Finding { status: unchecked_status(domain, record), found: None });
    let value = record.value.to_string();
    RecordAnswer {
        record_type: record.value.type_name(),
        host: record.host.clone(),
        value: value.clone(),
        ttl: record.ttl,
        purpose: record.purpose.api_name(),
        status: finding.status.name(),
        found: finding.found,
        expected: value,
        required: record.is_required,
        note: record.note.clone(),
        publishable: zone_file::belongs_in_zone(record, &domain.name),
    }
}

fn unchecked_status(domain: &Domain, record: &ExpectedRecord) -> RecordStatus {
    let is_implied = record.is_required && domain.status == DomainStatus::Verified;
    if is_implied { RecordStatus::Correct } else { RecordStatus::Pending }
}
