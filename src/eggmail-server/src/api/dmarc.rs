use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{DmarcReport, DmarcReportRow, DmarcSource, Domain};
use serde::Serialize;
use time::Duration;

use super::Api;
use super::answers::{self, Answer, Listing};
use super::authentication::Scope;
use super::call::Call;
use super::errors::ApiError;
use crate::dmarc_reports::address_for;

const DEFAULT_DAYS: usize = 30;
const MOST_DAYS: usize = 400;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryAnswer {
    report_address: String,
    message_count: i64,
    passed: i64,
    refused: i64,
    sources: Vec<SourceAnswer>,
    reports: Vec<ReportAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceAnswer {
    source: String,
    message_count: i64,
    passed: i64,
    refused: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportAnswer {
    id: String,
    reporter: String,
    name: String,
    begins_at: String,
    ends_at: String,
    received_at: String,
    policy: serde_json::Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowAnswer {
    source: String,
    message_count: i64,
    disposition: String,
    dkim: String,
    spf: String,
    header_from: String,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/domains/{id}/dmarc-reports", get(summary))
        .route("/domains/{id}/dmarc-reports/{reportId}", get(rows))
}

async fn summary(call: Call) -> Answer {
    let domain = domain_of(&call).await?;
    let mut query = call.query();
    let days = query.number("days", DEFAULT_DAYS, 1, MOST_DAYS);
    query.check()?;
    let since = call.api.clock.now() - Duration::days(days as i64);
    let config = &call.api.storage.config;
    let sources = config.dmarc_sources(domain.id, since).await?;
    let reports = config.dmarc_reports(domain.id, since).await?;
    let total = |count: fn(&DmarcSource) -> i64| sources.iter().map(count).sum();
    answers::ok(&SummaryAnswer {
        report_address: address_for(&domain.name),
        message_count: total(|source| source.message_count),
        passed: total(|source| source.passed),
        refused: total(|source| source.refused),
        sources: sources.into_iter().map(source_answer).collect(),
        reports: reports.into_iter().map(report_answer).collect(),
    })
}

async fn rows(call: Call) -> Answer {
    let domain = domain_of(&call).await?;
    let unknown = || ApiError::not_found("Report not found.");
    let id = call.path_id("reportId").ok_or_else(unknown)?;
    let config = &call.api.storage.config;
    let report = config.dmarc_report(domain.id, id).await?.ok_or_else(unknown)?;
    let rows = config.dmarc_report_rows(report.id).await?;
    answers::ok(&Listing { items: rows.into_iter().map(row_answer).collect(), next_cursor: None })
}

async fn domain_of(call: &Call) -> Result<Domain, ApiError> {
    let caller = call.tenant(Scope::Domains).await?;
    let unknown = || ApiError::not_found("Domain not found.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    let domains = call.api.storage.config.domains(Some(caller.tenant.id)).await?;
    domains.into_iter().find(|domain| domain.id == id).ok_or_else(unknown)
}

fn source_answer(source: DmarcSource) -> SourceAnswer {
    let DmarcSource { source, message_count, passed, refused } = source;
    SourceAnswer { source, message_count, passed, refused }
}

fn report_answer(report: DmarcReport) -> ReportAnswer {
    ReportAnswer {
        id: ids::compact(report.id),
        reporter: report.reporter,
        name: report.report_name,
        begins_at: timestamps::iso_milliseconds(report.begins_at),
        ends_at: timestamps::iso_milliseconds(report.ends_at),
        received_at: timestamps::iso_milliseconds(report.received_at),
        policy: serde_json::from_str(&report.policy_json).unwrap_or_default(),
    }
}

fn row_answer(row: DmarcReportRow) -> RowAnswer {
    RowAnswer {
        source: row.source,
        message_count: row.message_count,
        disposition: row.disposition,
        dkim: row.dkim,
        spf: row.spf,
        header_from: row.header_from,
    }
}
