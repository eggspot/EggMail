use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{RecentEvent, StatCounter, StatPeriod, StatRow};
use serde::Serialize;
use time::Duration;

use super::Api;
use super::answers::{self, Answer};
use super::authentication::Scope;
use super::call::Call;
use super::errors::ApiError;

const MAX_DOMAIN_CHARS: usize = 253;

#[derive(Serialize)]
struct StatisticsAnswer {
    granularity: &'static str,
    rows: Vec<RowAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowAnswer {
    period: String,
    sending_domain: String,
    recipient_domain: String,
    accepted: i64,
    delivered: i64,
    deferred: i64,
    hard_bounce: i64,
    soft_bounce: i64,
    expired: i64,
    complained: i64,
    rejected: i64,
    suppressed: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecentEventAnswer {
    at: String,
    #[serde(rename = "type")]
    event_type: String,
    recipient_domain: String,
    tenant_id: String,
    code: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/stats", get(statistics)).route("/stats/recent-events", get(recent_events))
}

async fn statistics(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    let mut query = call.query();
    let period = query.one_of("granularity", StatPeriod::of_name, "Must be one of: hour, day.");
    let period = period.unwrap_or(StatPeriod::Hour);
    let (default_range, longest_range) = match period {
        StatPeriod::Hour => (Duration::hours(24), Duration::days(35)),
        StatPeriod::Day => (Duration::days(30), Duration::days(800)),
    };
    let to = query.time("to").unwrap_or_else(|| call.api.clock.now());
    let from = query.time("from").unwrap_or(to - default_range);
    let domain = query.text("domain", MAX_DOMAIN_CHARS);
    query.check()?;
    if from > to {
        return Err(ApiError::invalid("from", "Must not be after 'to'."));
    }

    if to - from > longest_range {
        let (days, granularity) = (longest_range.whole_days(), period.name());
        let problem = format!("At most {days} days per query at {granularity} granularity.");
        return Err(ApiError::invalid("from", problem));
    }

    let mut rows = call.api.storage.statistics.query(Some(caller.tenant.id), from, to, period).await?;
    if let Some(domain) = domain {
        rows.retain(|row| row.sending_domain.eq_ignore_ascii_case(&domain));
    }

    let max_rows = call.api.limits().max_statistics_rows;
    if rows.len() > max_rows {
        let problem = format!("The range holds more than {max_rows} rows; narrow the range or filter by domain.");
        return Err(ApiError::invalid("from", problem));
    }

    let rows = rows.into_iter().map(row_answer).collect();
    answers::ok(&StatisticsAnswer { granularity: period.name(), rows })
}

async fn recent_events(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    let mut query = call.query();
    let limit = query.number("limit", 50, 1, 1000);
    query.check()?;
    let events = call.api.storage.statistics.recent_events(Some(caller.tenant.id), limit).await?;
    answers::ok(&events.into_iter().map(recent_event_answer).collect::<Vec<_>>())
}

fn row_answer(row: StatRow) -> RowAnswer {
    let count = |counter| row.counts.get(counter);
    RowAnswer {
        period: timestamps::iso_milliseconds(row.period_start),
        accepted: count(StatCounter::Accepted),
        delivered: count(StatCounter::Delivered),
        deferred: count(StatCounter::Deferred),
        hard_bounce: count(StatCounter::HardBounce),
        soft_bounce: count(StatCounter::SoftBounce),
        expired: count(StatCounter::Expired),
        complained: count(StatCounter::Complained),
        rejected: count(StatCounter::Rejected),
        suppressed: count(StatCounter::Suppressed),
        sending_domain: row.sending_domain,
        recipient_domain: row.recipient_domain,
    }
}

fn recent_event_answer(event: RecentEvent) -> RecentEventAnswer {
    RecentEventAnswer {
        at: timestamps::iso_milliseconds(event.at),
        event_type: event.event_type,
        recipient_domain: event.recipient_domain,
        tenant_id: ids::compact(event.tenant_id),
        code: event.detail,
    }
}
