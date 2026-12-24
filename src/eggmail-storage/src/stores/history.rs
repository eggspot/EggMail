use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

use super::shared::Shared;
use super::stored::{of_json, to_json};
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Statement, values};
use crate::error::{Result, StorageError};
use crate::records::{
    AcceptedMessage, DomainBytes, LateReport, MessageContent, MessageDetail, MessageEvent, MessageEventType,
    MessageQuery, MessageSummary, Page, RecordedContent, StoredBody,
};
use crate::rules::attempt_plan::{AttemptPlan, QueueChange};
use crate::rules::message_status::{self, DeliveryCounts};
use crate::rules::{content, event_ids, message_id_key, statistics};
use crate::{cursors, instants, text};

const MAX_PAGE_SIZE: usize = 500;
const ATTEMPT_EVENTS: [MessageEventType; 4] = [
    MessageEventType::Delivered,
    MessageEventType::Deferred,
    MessageEventType::Bounced,
    MessageEventType::AbortedBySwitch,
];

const INSERT_INDEX: &str = "INSERT INTO message_index (day, message_id, tenant_id, received_at, subject, \
    envelope_from, recipient_count, final_count, delivered_count, failed_count, status, size, content_recorded, \
    raw_retained, message_id_header, tags, sending_domain_id) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, 0, 0, 0, 'queued', $8, $9, false, $10, $11, $12)";
const INSERT_RECIPIENT: &str =
    "INSERT INTO message_recipient (day, message_id, recipient) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING";
const INSERT_CONTENT: &str = "INSERT INTO message_content (day, message_id, tenant_id, subject, text, html, \
    attachments_json, truncated, stored_bytes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
const INSERT_EVENT: &str = "INSERT INTO message_event (day, message_id, event_id, delivery_id, tenant_id, type, at, \
    recipient, smtp_code, enhanced_code, message, mx_host, route, tls_json) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)";
const COUNT_ATTEMPT: &str = "UPDATE message_index SET final_count = final_count + $3, \
    delivered_count = delivered_count + $4, failed_count = failed_count + $5 WHERE day = $1 AND message_id = $2 \
    RETURNING recipient_count, final_count, delivered_count, failed_count, status";
const SET_STATUS: &str = "UPDATE message_index SET status = $3 WHERE day = $1 AND message_id = $2";
const SET_RAW_RETAINED: &str = "UPDATE message_index SET raw_retained = true WHERE day = $1 AND message_id = $2";
const SET_CONTENT_GONE: &str = "UPDATE message_index SET content_recorded = false WHERE day = $1 AND message_id = $2";
const DELETE_CONTENT: &str = "DELETE FROM message_content WHERE day = $1 AND message_id = $2";
const RETAIN_RAW: &str = "INSERT INTO message_raw_retained (day, message_id, tenant_id, raw, retained_at, object_key, \
    stored_bytes) VALUES ($1, $2, $3, $4, $5, NULL, $6) ON CONFLICT (day, message_id) DO UPDATE SET \
    raw = excluded.raw, retained_at = excluded.retained_at, object_key = NULL, stored_bytes = excluded.stored_bytes";
const RETAIN_RAW_FROM_SPOOL: &str = "INSERT INTO message_raw_retained (day, message_id, tenant_id, raw, retained_at, \
    object_key, stored_bytes) SELECT CAST($1 AS integer), message_id, tenant_id, raw, CAST($3 AS timestamptz), NULL, \
    size FROM message_spool WHERE message_id = $2 ON CONFLICT (day, message_id) DO UPDATE SET raw = excluded.raw, \
    retained_at = excluded.retained_at, object_key = NULL, stored_bytes = excluded.stored_bytes";
const SUMMARY_COLUMNS: &str = "m.message_id, m.tenant_id, m.received_at, m.subject, m.envelope_from, \
    m.recipient_count, m.status, m.size, m.tags";
const EVENT_COLUMNS: &str = "e.event_id, e.message_id, e.delivery_id, e.tenant_id, e.type, e.at, e.recipient, \
    e.smtp_code, e.enhanced_code, e.message, e.mx_host, e.route, e.tls_json";

#[derive(Clone)]
pub struct HistoryStore {
    shared: Arc<Shared>,
}

impl HistoryStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub async fn search(&self, query: &MessageQuery) -> Result<Page<MessageSummary>> {
        if !self.is_recorded() || !query.is_storable() {
            return Ok(Page::empty());
        }

        let position = match &query.cursor {
            Some(cursor) => {
                Some(cursors::decode_position(cursor).ok_or_else(|| StorageError::invalid_input("Invalid cursor."))?)
            }
            None => None,
        };
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let search = Search { query: query.clone(), position, metadata_floor: self.metadata_floor(), limit };
        let found = self
            .shared
            .database
            .read(Part::History, search, |session, search| {
                Box::pin(async move {
                    let statement = search.statement(session.dialect());
                    session.records(&statement.sql, &statement.parameters, read_summary).await
                })
            })
            .await?;
        Ok(Page::of_rows(found, limit, |message: &MessageSummary| {
            cursors::encode_position(instants::day_of(message.message_id), message.message_id)
        }))
    }

    pub async fn message(&self, tenant_id: Uuid, message_id: Uuid) -> Result<Option<MessageDetail>> {
        if !self.is_recorded() {
            return Ok(None);
        }

        let lookup = self.lookup(tenant_id, message_id);
        self.shared.database.read(Part::History, lookup, |session, lookup| Box::pin(read_detail(session, lookup))).await
    }

    pub async fn events(&self, tenant_id: Uuid, message_id: Uuid) -> Result<Vec<MessageEvent>> {
        if !self.is_recorded() {
            return Ok(Vec::new());
        }

        self.shared
            .database
            .read(Part::History, self.lookup(tenant_id, message_id), |session, lookup| {
                Box::pin(async move {
                    let mut query = SqlBuilder::new(format!("SELECT {EVENT_COLUMNS} FROM message_event e WHERE e.day = "));
                    query.bind(lookup.day).and("e.message_id = ", lookup.message_id);
                    query.push(
                        " AND EXISTS (SELECT 1 FROM message_index m WHERE m.day = e.day AND m.message_id = e.message_id",
                    );
                    query.and("m.tenant_id = ", lookup.tenant_id).and_if("m.received_at > ", lookup.metadata_floor);
                    query.push(") ORDER BY e.event_id");
                    session.records(query.sql(), query.parameters(), read_event).await
                })
            })
            .await
    }

    pub async fn retained_raw(&self, tenant_id: Uuid, message_id: Uuid) -> Result<Option<StoredBody>> {
        if !self.is_recorded() {
            return Ok(None);
        }

        self.shared
            .database
            .read(Part::History, self.lookup(tenant_id, message_id), |session, lookup| {
                Box::pin(async move {
                    let sql = "SELECT r.raw, r.object_key FROM message_raw_retained r JOIN message_index m \
                        ON m.day = r.day AND m.message_id = r.message_id WHERE r.day = $1 AND r.message_id = $2 \
                        AND r.tenant_id = $3 AND m.received_at > $4";
                    let parameters = values![lookup.day, lookup.message_id, lookup.tenant_id, lookup.content_floor];
                    session.record(sql, &parameters, |row| Ok(StoredBody::new(row.bytes()?, row.opt_text()?))).await
                })
            })
            .await
    }

    pub async fn recipients(
        &self,
        tenant_id: Uuid,
        message_ids: &[Uuid],
        max_per_message: usize,
    ) -> Result<HashMap<Uuid, Vec<String>>> {
        if !self.is_recorded() || message_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let input = (tenant_id, message_ids.to_vec(), max_per_message);
        self.shared
            .database
            .read(Part::History, input, |session, (tenant_id, message_ids, max_per_message)| {
                Box::pin(async move {
                    let sql = "SELECT r.recipient FROM message_recipient r JOIN message_index m ON m.day = r.day \
                        AND m.message_id = r.message_id WHERE r.day = $1 AND r.message_id = $2 AND m.tenant_id = $3 \
                        ORDER BY r.recipient LIMIT $4";
                    let mut found = HashMap::new();
                    for message_id in message_ids {
                        let day = instants::day_of(*message_id);
                        let parameters = values![day, *message_id, *tenant_id, *max_per_message];
                        let recipients = session.records(sql, &parameters, Row::text).await?;
                        if !recipients.is_empty() {
                            found.insert(*message_id, recipients);
                        }
                    }

                    Ok(found)
                })
            })
            .await
    }

    pub async fn attach_report(
        &self,
        tenant_id: Uuid,
        message_id_header: &str,
        report: &LateReport,
    ) -> Result<Option<Uuid>> {
        let Some(key) = message_id_key::normalize(message_id_header).filter(|_| self.is_recorded()) else {
            return Ok(None);
        };
        let recipient = report.recipient.as_deref().map(text::normalize_name).filter(|recipient| !recipient.is_empty());
        let attachment = Attachment {
            tenant_id,
            key,
            recipient,
            event_id: event_ids::next(report.at),
            report: report.clone(),
            metadata_floor: self.metadata_floor(),
        };
        self.shared
            .database
            .write(Part::History, attachment, |session, attachment| Box::pin(attach(session, attachment)))
            .await
    }

    pub async fn stored_bytes(&self, day: i64) -> Result<Vec<DomainBytes>> {
        if !self.is_recorded() {
            return Ok(Vec::new());
        }

        self.shared
            .database
            .read(Part::History, day, |session, day| {
                Box::pin(async move {
                    let sql = "SELECT m.tenant_id, m.sending_domain_id, CAST(SUM(b.stored_bytes) AS bigint) FROM (\
                        SELECT message_id, stored_bytes FROM message_content WHERE day = $1 UNION ALL \
                        SELECT message_id, stored_bytes FROM message_raw_retained WHERE day = $1) b \
                        JOIN message_index m ON m.day = $1 AND m.message_id = b.message_id \
                        GROUP BY m.tenant_id, m.sending_domain_id ORDER BY m.tenant_id, m.sending_domain_id";
                    session.records(sql, &values![*day], read_domain_bytes).await
                })
            })
            .await
    }

    fn is_recorded(&self) -> bool {
        self.shared.options.records_history()
    }

    fn metadata_floor(&self) -> Option<OffsetDateTime> {
        statistics::instant_cutoff(self.shared.clock.now(), self.shared.options.retention.metadata_days)
    }

    fn lookup(&self, tenant_id: Uuid, message_id: Uuid) -> Lookup {
        let now = self.shared.clock.now();
        let content_days = self.shared.options.content.retention_days;
        Lookup {
            tenant_id,
            message_id,
            day: instants::day_of(message_id),
            metadata_floor: self.metadata_floor(),
            content_floor: instants::normalize(instants::days_before(now, content_days)),
        }
    }
}

struct Lookup {
    tenant_id: Uuid,
    message_id: Uuid,
    day: i64,
    metadata_floor: Option<OffsetDateTime>,
    content_floor: OffsetDateTime,
}

struct Search {
    query: MessageQuery,
    position: Option<(i64, Uuid)>,
    metadata_floor: Option<OffsetDateTime>,
    limit: usize,
}

impl Search {
    fn statement(&self, dialect: Dialect) -> Statement<'_> {
        let given =
            |text: &Option<String>| text.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
        let query = &self.query;
        let recipient = given(&query.recipient).map(|recipient| recipient.to_lowercase());
        let source = if recipient.is_some() {
            "message_recipient r JOIN message_index m ON m.day = r.day AND m.message_id = r.message_id"
        } else {
            "message_index m"
        };
        let mut sql = SqlBuilder::new(format!("SELECT {SUMMARY_COLUMNS} FROM {source} WHERE true"));
        sql.and_if("r.recipient = ", recipient)
            .and_if("m.received_at > ", self.metadata_floor)
            .and_if("m.tenant_id = ", query.tenant_id)
            .and_if("lower(m.envelope_from) = ", given(&query.sender).map(|sender| sender.to_ascii_lowercase()))
            .and_if("m.status = ", given(&query.status).map(|status| status.to_lowercase()))
            .and_if("m.received_at >= ", query.from)
            .and_if("m.day >= ", query.from.map(instants::day_number))
            .and_if("m.received_at < ", query.to)
            .and_if("m.day <= ", query.to.map(instants::day_number));
        if let Some(subject) = query.subject_contains.as_ref().filter(|subject| !subject.is_empty()) {
            let pattern = format!("%{}%", text::escape_like(subject));
            sql.and(&dialect.contains_ignoring_case("m.subject"), pattern).push(" ESCAPE '\\'");
        }

        if let Some(tag) = query.tag.as_ref().filter(|tag| !tag.is_empty()) {
            let (before, after) = match dialect {
                Dialect::Sqlite => ("EXISTS (SELECT 1 FROM json_each(m.tags) WHERE json_each.value = ", ")"),
                Dialect::Postgres => ("jsonb_exists(m.tags::jsonb, ", ")"),
            };
            sql.push(" AND m.tags IS NOT NULL").and(before, tag).push(after);
        }

        if let Some((day, message_id)) = self.position {
            sql.and("(m.day, m.message_id) < (", day).push(", ").bind(message_id).push(")");
        }

        sql.push(" ORDER BY m.day DESC, m.message_id DESC LIMIT ").bind(self.limit + 1);
        sql.build()
    }
}

struct Attachment {
    tenant_id: Uuid,
    key: String,
    recipient: Option<String>,
    event_id: Uuid,
    report: LateReport,
    metadata_floor: Option<OffsetDateTime>,
}

struct Candidate {
    day: i64,
    message_id: Uuid,
    recipient: Option<String>,
    sending_domain_id: Option<Uuid>,
}

impl Attachment {
    fn candidates(&self) -> Statement<'_> {
        let mut query = match self.report.attempted_within {
            Some(_) => SqlBuilder::new(
                "SELECT m.day, m.message_id, e.recipient, m.sending_domain_id FROM message_index m \
                 JOIN message_event e ON e.day = m.day AND e.message_id = m.message_id WHERE m.tenant_id = ",
            ),
            None => SqlBuilder::new(
                "SELECT m.day, m.message_id, NULL, m.sending_domain_id FROM message_index m WHERE m.tenant_id = ",
            ),
        };
        query
            .bind(self.tenant_id)
            .and("m.message_id_header = ", &self.key)
            .and_if("m.received_at > ", self.metadata_floor);
        if let Some(window) = self.report.attempted_within {
            query.push(" AND e.delivery_id IS NOT NULL AND e.type IN ").in_list(&ATTEMPT_EVENTS);
            query.and("e.at >= ", window.from).and("e.at < ", window.until);
        } else if let Some(recipient) = &self.recipient {
            query
                .push(" AND EXISTS (SELECT 1 FROM message_recipient r WHERE r.day = m.day")
                .and("r.message_id = m.message_id AND r.recipient = ", recipient)
                .push(")");
        }

        query.push(" ORDER BY m.day DESC, m.message_id DESC");
        if self.report.attempted_within.is_none() {
            query.push(" LIMIT 1");
        }

        query.build()
    }

    fn confirms(&self, candidate: &Candidate) -> bool {
        if self.report.attempted_within.is_none() {
            return true;
        }

        let is_recipient = self.recipient.as_ref().is_none_or(|recipient| {
            candidate.recipient.as_deref().is_some_and(|attempted| text::normalize_name(attempted) == *recipient)
        });
        let is_domain = match (self.report.sending_domain_id_prefix, candidate.sending_domain_id) {
            (Some(prefix), Some(domain_id)) => eggmail_core::ids::prefix64(domain_id) == prefix,
            _ => true,
        };
        is_recipient && is_domain
    }

    fn event(&self, message_id: Uuid) -> MessageEvent {
        MessageEvent {
            event_id: self.event_id,
            message_id,
            delivery_id: None,
            tenant_id: self.tenant_id,
            event_type: self.report.event_type,
            at: self.report.at,
            recipient: self.report.recipient.clone(),
            smtp_code: self.report.smtp_code,
            enhanced_code: self.report.enhanced_code.clone(),
            message: self.report.message.clone(),
            mx_host: None,
            route: None,
            tls: None,
        }
    }
}

async fn attach(session: &mut Session, attachment: &Attachment) -> Result<Option<Uuid>> {
    let query = attachment.candidates();
    let read = |row: &mut Row| {
        Ok(Candidate {
            day: row.int()?,
            message_id: row.id()?,
            recipient: row.opt_text()?,
            sending_domain_id: row.opt_id()?,
        })
    };
    let candidates = session.records(&query.sql, &query.parameters, read).await?;
    let Some(chosen) = candidates.into_iter().find(|candidate| attachment.confirms(candidate)) else {
        return Ok(None);
    };
    let lock = session.dialect().lock_rows();
    let sql = format!("SELECT recipient_count, status FROM message_index WHERE day = $1 AND message_id = $2{lock}");
    let key = values![chosen.day, chosen.message_id];
    let Some((recipients, status)) = session.record(&sql, &key, |row| Ok((row.int()?, row.text()?))).await? else {
        return Ok(None);
    };
    let event = attachment.event(chosen.message_id);
    let mut statements = vec![insert_event(chosen.day, &event)];
    let next = message_status::after_report(&status, recipients, event.event_type);
    if next != status {
        statements.push(Statement::new(SET_STATUS, values![chosen.day, chosen.message_id, next]));
    }

    session.finish(&statements).await?;
    Ok(Some(chosen.message_id))
}

async fn read_detail(session: &mut Session, lookup: &Lookup) -> Result<Option<MessageDetail>> {
    let mut query = SqlBuilder::new(format!(
        "SELECT {SUMMARY_COLUMNS}, m.content_recorded, m.raw_retained FROM message_index m WHERE m.day = "
    ));
    query
        .bind(lookup.day)
        .and("m.message_id = ", lookup.message_id)
        .and("m.tenant_id = ", lookup.tenant_id)
        .and_if("m.received_at > ", lookup.metadata_floor);
    let read = |row: &mut Row| Ok((read_summary(row)?, row.flag()?, row.flag()?));
    let found = session.record(query.sql(), query.parameters(), read).await?;
    let Some((summary, is_content_recorded, is_raw_retained)) = found else {
        return Ok(None);
    };
    let is_in_retention = summary.received_at > lookup.content_floor;
    let key = values![lookup.day, lookup.message_id];
    let content = if !is_content_recorded {
        RecordedContent::NotRecorded
    } else if is_in_retention {
        let sql = "SELECT subject, text, html, attachments_json, truncated FROM message_content \
            WHERE day = $1 AND message_id = $2";
        let content = session.record(sql, &key, read_content).await?;
        content.map_or(RecordedContent::Expired, RecordedContent::Available)
    } else {
        RecordedContent::Expired
    };
    let sql = "SELECT recipient FROM message_recipient WHERE day = $1 AND message_id = $2 ORDER BY recipient";
    let recipients = session.records(sql, &key, Row::text).await?;
    Ok(Some(MessageDetail { summary, content, recipients, raw_retained: is_raw_retained && is_in_retention }))
}

fn read_domain_bytes(row: &mut Row) -> Result<DomainBytes> {
    Ok(DomainBytes { tenant_id: row.id()?, domain_id: row.opt_id()?, bytes: row.int()? })
}

fn read_summary(row: &mut Row) -> Result<MessageSummary> {
    Ok(MessageSummary {
        message_id: row.id()?,
        tenant_id: row.id()?,
        received_at: row.time()?,
        subject: row.opt_text()?,
        envelope_from: row.text()?,
        recipient_count: row.int()?,
        status: row.text()?,
        size: row.int()?,
        tags: row.opt_text()?.as_deref().map(of_json).transpose()?.unwrap_or_default(),
    })
}

fn read_content(row: &mut Row) -> Result<MessageContent> {
    Ok(MessageContent {
        subject: row.opt_text()?,
        text: row.opt_text()?,
        html: row.opt_text()?,
        attachments: of_json(&row.text()?)?,
        truncated: row.flag()?,
    })
}

fn read_event(row: &mut Row) -> Result<MessageEvent> {
    Ok(MessageEvent {
        event_id: row.id()?,
        message_id: row.id()?,
        delivery_id: row.opt_id()?,
        tenant_id: row.id()?,
        event_type: row.kind()?,
        at: row.time()?,
        recipient: row.opt_text()?,
        smtp_code: row.opt_small()?,
        enhanced_code: row.opt_text()?,
        message: row.opt_text()?,
        mx_host: row.opt_text()?,
        route: row.opt_text()?,
        tls: row.opt_text()?.as_deref().map(of_json).transpose()?,
    })
}

fn insert_event(day: i64, event: &MessageEvent) -> Statement<'_> {
    let parameters = values![
        day,
        event.message_id,
        event.event_id,
        event.delivery_id,
        event.tenant_id,
        event.event_type,
        event.at,
        &event.recipient,
        event.smtp_code,
        &event.enhanced_code,
        &event.message,
        &event.mx_host,
        &event.route,
        event.tls.as_ref().map(to_json),
    ];
    Statement::new(INSERT_EVENT, parameters)
}

fn stored_tags(tags: &[String]) -> Vec<Cow<'_, str>> {
    tags.iter().map(|tag| text::clean(tag)).collect()
}

pub(super) struct AcceptedHistory {
    day: i64,
    queued: MessageEvent,
    recipients: Vec<String>,
    tags: Option<String>,
    message_id_key: Option<String>,
    content: Option<MessageContent>,
    subject: Option<String>,
    keeps_content: bool,
}

impl AcceptedHistory {
    pub(super) fn take_from(message: &mut AcceptedMessage, shared: &Shared, now: OffsetDateTime) -> Option<Self> {
        let day = instants::day_of(message.message_id);
        let given = message.content.take();
        if !shared.keeps_metadata_of(day, now) {
            return None;
        }

        let content = given.map(|given| content::prepare(&shared.options.content, given));
        let mut recipients: Vec<String> =
            message.recipients.iter().map(|recipient| recipient.address.as_str().to_lowercase()).collect();
        recipients.sort_unstable();
        recipients.dedup();
        Some(Self {
            day,
            queued: MessageEvent {
                event_id: event_ids::next(message.received_at),
                message_id: message.message_id,
                delivery_id: None,
                tenant_id: message.tenant_id,
                event_type: MessageEventType::Queued,
                at: message.received_at,
                recipient: None,
                smtp_code: None,
                enhanced_code: None,
                message: None,
                mx_host: None,
                route: None,
                tls: None,
            },
            recipients,
            tags: (!message.tags.is_empty()).then(|| to_json(&stored_tags(&message.tags))),
            message_id_key: message.message_id_header.as_deref().and_then(message_id_key::normalize),
            subject: content.as_ref().and_then(|content| content.subject.clone()),
            content,
            keeps_content: shared.keeps_content_of(day, now),
        })
    }

    pub(super) fn day(&self) -> i64 {
        self.day
    }

    pub(super) fn statements<'a>(&'a self, message: &'a AcceptedMessage) -> Vec<Statement<'a>> {
        let id = message.message_id;
        let index = values![
            self.day,
            id,
            message.tenant_id,
            message.received_at,
            &self.subject,
            message.envelope_from.as_str(),
            message.recipients.len(),
            message.raw.len(),
            self.content.is_some(),
            &self.message_id_key,
            &self.tags,
            message.sending_domain_id,
        ];
        let mut statements = vec![Statement::new(INSERT_INDEX, index)];
        let recipients = self.recipients.iter();
        statements
            .extend(recipients.map(|recipient| Statement::new(INSERT_RECIPIENT, values![self.day, id, recipient])));
        if let Some(content) = self.content.as_ref().filter(|_| self.keeps_content) {
            let parts = [&content.subject, &content.text, &content.html];
            let stored_bytes: usize = parts.into_iter().flatten().map(String::len).sum();
            let parameters = values![
                self.day,
                id,
                message.tenant_id,
                &content.subject,
                &content.text,
                &content.html,
                to_json(&content.attachments),
                content.truncated,
                stored_bytes,
            ];
            statements.push(Statement::new(INSERT_CONTENT, parameters));
        }

        statements.push(insert_event(self.day, &self.queued));
        statements
    }
}

pub(super) struct AttemptHistory<'a> {
    pub(super) plan: &'a AttemptPlan,
    pub(super) message_id: Uuid,
    pub(super) is_raw_retained: bool,
    pub(super) keeps_content: bool,
}

impl<'a> AttemptHistory<'a> {
    pub(super) async fn statements(&self, session: &mut Session) -> Result<Vec<Statement<'a>>> {
        let plan = self.plan;
        let day = instants::day_of(self.message_id);
        let mut statements: Vec<Statement<'a>> = plan.events.iter().map(|event| insert_event(day, event)).collect();
        let key = values![day, self.message_id];
        if plan.is_final() || matches!(plan.queue_change, QueueChange::Reschedule { .. }) {
            let added = [plan.is_final(), plan.delivered, plan.failed].map(i64::from);
            let change = values![day, self.message_id, added[0], added[1], added[2]];
            let Some((counts, status)) = session.record(COUNT_ATTEMPT, &change, read_counts).await? else {
                return Ok(statements);
            };
            let final_event = plan.events.first().filter(|_| plan.is_final()).map(|event| event.event_type);
            let next = message_status::after_attempt(&status, counts, final_event);
            if next != status {
                statements.push(Statement::new(SET_STATUS, values![day, self.message_id, next]));
            }

            if plan.is_final() && counts.finished >= counts.recipients && !self.keeps_content {
                statements.push(Statement::new(DELETE_CONTENT, key.clone()));
                statements.push(Statement::new(SET_CONTENT_GONE, key.clone()));
            }
        }

        if self.is_raw_retained {
            statements.push(Statement::new(SET_RAW_RETAINED, key));
        }

        Ok(statements)
    }
}

fn read_counts(row: &mut Row) -> Result<(DeliveryCounts, String)> {
    let counts =
        DeliveryCounts { recipients: row.int()?, finished: row.int()?, delivered: row.int()?, failed: row.int()? };
    Ok((counts, row.text()?))
}

pub(super) fn retain_from_spool(message_id: Uuid, at: OffsetDateTime) -> Statement<'static> {
    Statement::new(RETAIN_RAW_FROM_SPOOL, values![instants::day_of(message_id), message_id, at])
}

pub(super) struct RetainedRaw {
    pub(super) message_id: Uuid,
    pub(super) tenant_id: Uuid,
    pub(super) raw: bytes::Bytes,
    pub(super) at: OffsetDateTime,
}

pub(super) async fn retain(session: &mut Session, retained: &RetainedRaw) -> Result<()> {
    let day = instants::day_of(retained.message_id);
    let raw = &retained.raw;
    let parameters = values![day, retained.message_id, retained.tenant_id, raw, retained.at, raw.len()];
    let statements =
        [Statement::new(RETAIN_RAW, parameters), Statement::new(SET_RAW_RETAINED, values![day, retained.message_id])];
    session.execute_all(&statements).await.map(drop)
}
