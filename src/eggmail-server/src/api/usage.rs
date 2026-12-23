use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::ids;
use eggmail_storage::instants::{day_number, day_start};
use eggmail_storage::records::{DailyUsage, Domain, Mailbox, Tenant, UsageLevel, UsageQuery};
use serde::Serialize;
use time::Date;
use time::format_description::well_known::Iso8601;
use uuid::Uuid;

use super::Api;
use super::answers::{self, Answer, Listing, optional_id};
use super::authentication::{AdminScope, Scope};
use super::call::Call;
use super::errors::ApiError;
use super::query::{QueryReader, parse_id};
use crate::usage::{self, UsageAmounts};

const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;
const DEFAULT_DAILY_PAGE_SIZE: usize = 200;
const MAX_DAILY_PAGE_SIZE: usize = 1000;
const DEFAULT_DAYS: i64 = 30;
const LENGTH_OF_A_DAY: usize = "2026-10-12".len();

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AmountsAnswer {
    mailbox_count: i64,
    message_count: i64,
    mailbox_bytes: i64,
    inbound_bytes: i64,
    history_bytes: i64,
    total_bytes: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnUsageAnswer {
    quota_bytes: Option<i64>,
    #[serde(flatten)]
    amounts: AmountsAnswer,
    domains: Vec<DomainUsageAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DomainUsageAnswer {
    domain_id: Option<String>,
    domain: Option<String>,
    #[serde(flatten)]
    amounts: AmountsAnswer,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MailboxUsageAnswer {
    mailbox_id: String,
    external_id: Option<String>,
    domain_id: String,
    address: String,
    status: &'static str,
    quota_bytes: i64,
    used_bytes: i64,
    message_count: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TenantUsageAnswer {
    tenant_id: String,
    external_id: Option<String>,
    name: String,
    quota_bytes: Option<i64>,
    #[serde(flatten)]
    amounts: AmountsAnswer,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DailyUsageAnswer {
    day: String,
    tenant_id: String,
    tenant_external_id: Option<String>,
    domain_id: Option<String>,
    domain: Option<String>,
    mailbox_id: Option<String>,
    mailbox_external_id: Option<String>,
    #[serde(flatten)]
    amounts: AmountsAnswer,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/usage", get(show))
        .route("/usage/daily", get(daily))
        .route("/usage/mailboxes", get(mailboxes))
}

pub fn admin_routes() -> Router<Arc<Api>> {
    Router::new().route("/usage", get(tenants)).route("/usage/daily", get(daily_of_tenants))
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    let (storage, now) = (&call.api.storage, call.api.clock.now());
    let mut used = usage::of_domains(storage, caller.tenant.id, now).await?;
    let total: UsageAmounts = used.values().copied().sum();
    let domains = storage.config.domains(Some(caller.tenant.id)).await?;
    let mut answers: Vec<_> = domains
        .into_iter()
        .map(|domain| domain_answer(Some(domain.id), Some(domain.name), used.remove(&Some(domain.id))))
        .collect();
    answers.extend(used.into_iter().map(|(domain_id, amounts)| domain_answer(domain_id, None, Some(amounts))));
    answers::ok(&OwnUsageAnswer {
        quota_bytes: caller.tenant.quota_bytes,
        amounts: AmountsAnswer::of(&total),
        domains: answers,
    })
}

async fn mailboxes(call: Call) -> Answer {
    let caller = call.tenant(Scope::Mailboxes).await?;
    let mut query = call.query();
    let domain_id = query.id("domainId");
    let (after, limit) = page_after(&mut query);
    query.check()?;
    let (storage, quotas) = (&call.api.storage, &call.api.quotas);
    let found = storage.config.mailboxes_after(Some(caller.tenant.id), domain_id, after, limit + 1).await?;
    let (mailboxes, next_cursor) = one_page(found, limit, |mailbox| mailbox.id);
    let amounts = usage::of_mailboxes(storage, &mailboxes).await?;
    let to_answer = |(mailbox, amounts): (Mailbox, UsageAmounts)| MailboxUsageAnswer {
        mailbox_id: ids::compact(mailbox.id),
        domain_id: ids::compact(mailbox.domain_id),
        status: mailbox.status.name(),
        quota_bytes: quotas.of(&mailbox),
        used_bytes: amounts.mailbox_bytes,
        message_count: amounts.message_count,
        external_id: mailbox.external_id,
        address: mailbox.address,
    };
    answers::ok(&Listing { items: mailboxes.into_iter().zip(amounts).map(to_answer).collect(), next_cursor })
}

async fn daily(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    daily_usage(&call, Some(caller.tenant.id), UsageLevel::Domain).await
}

async fn tenants(call: Call) -> Answer {
    call.admin_with(AdminScope::Usage).await?;
    let mut query = call.query();
    let (after, limit) = page_after(&mut query);
    query.check()?;
    let (storage, now) = (&call.api.storage, call.api.clock.now());
    let found = storage.config.tenants_after(after, limit + 1).await?;
    let (tenants, next_cursor) = one_page(found, limit, |tenant| tenant.id);
    let ids: Vec<_> = tenants.iter().map(|tenant| tenant.id).collect();
    let used = usage::of_tenants(storage, &ids, now).await?;
    let to_answer = |tenant: Tenant| TenantUsageAnswer {
        tenant_id: ids::compact(tenant.id),
        quota_bytes: tenant.quota_bytes,
        amounts: AmountsAnswer::of(&used.get(&tenant.id).copied().unwrap_or_default()),
        external_id: tenant.external_id,
        name: tenant.name,
    };
    answers::ok(&Listing { items: tenants.into_iter().map(to_answer).collect(), next_cursor })
}

async fn daily_of_tenants(call: Call) -> Answer {
    call.admin_with(AdminScope::Usage).await?;
    daily_usage(&call, None, UsageLevel::Tenant).await
}

async fn daily_usage(call: &Call, own_tenant: Option<Uuid>, default_level: UsageLevel) -> Answer {
    let mut query = call.query();
    let level = query.one_of("by", UsageLevel::of_name, format!("Must be one of: {}.", UsageLevel::all_names()));
    let last_day = day(&mut query, "to").unwrap_or_else(|| day_number(call.api.clock.now()));
    let first_day = day(&mut query, "from").unwrap_or(last_day - DEFAULT_DAYS);
    let tenant_id = match own_tenant {
        Some(own_tenant) => Some(own_tenant),
        None => query.id("tenantId"),
    };
    let limit = query.number("limit", DEFAULT_DAILY_PAGE_SIZE, 1, MAX_DAILY_PAGE_SIZE);
    let cursor = query.cursor();
    query.check()?;
    if first_day > last_day {
        return Err(ApiError::invalid("from", "Must not be after 'to'."));
    }

    let level = level.unwrap_or(default_level);
    let query = UsageQuery { level, tenant_id, first_day, last_day, limit, cursor };
    let config = &call.api.storage.config;
    let page = config.daily_usage(&query).await.map_err(ApiError::of_page)?;
    let tenants = config.tenants_with_ids(&distinct(&page.items, |usage| Some(usage.tenant_id))).await?;
    let domains = config.domains_with_ids(&distinct(&page.items, |usage| usage.domain_id)).await?;
    let mailboxes = config.mailboxes_with_ids(&distinct(&page.items, |usage| usage.mailbox_id)).await?;
    let names = Names {
        tenants: tenants.into_iter().map(|tenant| (tenant.id, tenant)).collect(),
        domains: domains.into_iter().map(|domain| (domain.id, domain)).collect(),
        mailboxes: mailboxes.into_iter().map(|mailbox| (mailbox.id, mailbox)).collect(),
    };
    let items = page.items.iter().map(|usage| names.answer_of(usage)).collect();
    answers::ok(&Listing { items, next_cursor: page.next_cursor })
}

struct Names {
    tenants: BTreeMap<Uuid, Tenant>,
    domains: BTreeMap<Uuid, Domain>,
    mailboxes: BTreeMap<Uuid, Mailbox>,
}

impl Names {
    fn answer_of(&self, usage: &DailyUsage) -> DailyUsageAnswer {
        let domain = usage.domain_id.and_then(|id| self.domains.get(&id));
        let mailbox = usage.mailbox_id.and_then(|id| self.mailboxes.get(&id));
        let amounts = UsageAmounts {
            mailbox_count: usage.mailbox_count,
            message_count: usage.message_count,
            mailbox_bytes: usage.mailbox_bytes,
            inbound_bytes: usage.inbound_bytes,
            history_bytes: usage.history_bytes,
        };
        DailyUsageAnswer {
            day: day_start(usage.day).date().to_string(),
            tenant_id: ids::compact(usage.tenant_id),
            tenant_external_id: self.tenants.get(&usage.tenant_id).and_then(|tenant| tenant.external_id.clone()),
            domain_id: optional_id(usage.domain_id),
            domain: domain.map(|domain| domain.name.clone()),
            mailbox_id: optional_id(usage.mailbox_id),
            mailbox_external_id: mailbox.and_then(|mailbox| mailbox.external_id.clone()),
            amounts: AmountsAnswer::of(&amounts),
        }
    }
}

impl AmountsAnswer {
    fn of(amounts: &UsageAmounts) -> Self {
        Self {
            mailbox_count: amounts.mailbox_count,
            message_count: amounts.message_count,
            mailbox_bytes: amounts.mailbox_bytes,
            inbound_bytes: amounts.inbound_bytes,
            history_bytes: amounts.history_bytes,
            total_bytes: amounts.total_bytes(),
        }
    }
}

fn domain_answer(id: Option<Uuid>, name: Option<String>, amounts: Option<UsageAmounts>) -> DomainUsageAnswer {
    let amounts = AmountsAnswer::of(&amounts.unwrap_or_default());
    DomainUsageAnswer { domain_id: optional_id(id), domain: name, amounts }
}

fn page_after(query: &mut QueryReader<'_>) -> (Uuid, usize) {
    let after = query.one_of("cursor", parse_id, "Not a valid cursor.").unwrap_or_default();
    (after, query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE))
}

fn one_page<T>(mut found: Vec<T>, limit: usize, id_of: impl Fn(&T) -> Uuid) -> (Vec<T>, Option<String>) {
    let has_more = found.len() > limit;
    found.truncate(limit);
    let next_cursor = found.last().filter(|_| has_more).map(|last| ids::compact(id_of(last)));
    (found, next_cursor)
}

fn day(query: &mut QueryReader<'_>, name: &'static str) -> Option<i64> {
    let parse = |text: &str| {
        let date = Date::parse(text, &Iso8601::DATE).ok().filter(|_| text.len() == LENGTH_OF_A_DAY)?;
        (2000..=2100).contains(&date.year()).then(|| day_number(date.midnight().assume_utc()))
    };
    query.one_of(name, parse, "Must be a day such as 2026-10-12.")
}

fn distinct(usage: &[DailyUsage], id_of: impl Fn(&DailyUsage) -> Option<Uuid>) -> Vec<Uuid> {
    let mut ids: Vec<_> = usage.iter().filter_map(id_of).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}
