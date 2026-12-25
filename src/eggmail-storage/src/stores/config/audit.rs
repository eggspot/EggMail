use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{SqlBuilder, values};
use crate::error::{Result, StorageError};
use crate::records::{AuditEntry, AuditQuery, Page};
use crate::stores::stored::{self, Stored as _};
use crate::{cursors, text};

const MAX_PAGE_SIZE: usize = 500;
const DELETED_AT_ONCE: usize = 1000;

impl ConfigStore {
    pub async fn add_audit_entry(&self, entry: &AuditEntry) -> Result<()> {
        self.insert(entry.clone()).await
    }

    pub async fn audit_entries(&self, query: &AuditQuery) -> Result<Page<AuditEntry>> {
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let before = match query.cursor.as_deref() {
            None => None,
            Some(cursor) => {
                let id = cursors::decode(cursor).and_then(|id| id.parse::<Uuid>().ok());
                Some(id.ok_or_else(|| StorageError::invalid_input("Invalid cursor."))?)
            }
        };
        let rows = self
            .read((query.clone(), before, limit), |session, (query, before, limit)| {
                Box::pin(async move {
                    let mut sql = SqlBuilder::new(stored::select_sql::<AuditEntry>("WHERE true"));
                    sql.and_if("tenant_id = ", query.tenant_id)
                        .and_if("id < ", *before)
                        .and_if("at >= ", query.from)
                        .and_if("at < ", query.to);
                    if let Some(action) = &query.action {
                        sql.push(" AND action LIKE ")
                            .bind(format!("{}%", text::escape_like(action)))
                            .push(" ESCAPE '\\'");
                    }

                    if let Some(actor) = &query.actor {
                        let pattern = format!("%{}%", text::escape_like(actor));
                        sql.and(&session.dialect().contains_ignoring_case("actor_name"), pattern).push(" ESCAPE '\\'");
                    }

                    if let Some(object) = &query.object {
                        let pattern = format!("%{}%", text::escape_like(object));
                        sql.push(" AND (object_key = ").bind(object.clone()).push(" OR ");
                        sql.push(&session.dialect().contains_ignoring_case("object_name"));
                        sql.bind(pattern).push(" ESCAPE '\\')");
                    }

                    sql.push(" ORDER BY id DESC LIMIT ").bind(*limit + 1);
                    session.records(sql.sql(), sql.parameters(), AuditEntry::read).await
                })
            })
            .await?;
        Ok(Page::of_rows(rows, limit, |entry| cursors::encode(&entry.id.to_string())))
    }

    pub async fn delete_audit_entries_before(&self, tenant_id: Option<Uuid>, before: OffsetDateTime) -> Result<u64> {
        let sql = "DELETE FROM audit_entry WHERE id IN \
            (SELECT id FROM audit_entry WHERE tenant_id = $1 AND at < $2 LIMIT $3)";
        let mut total = 0;
        loop {
            let parameters = values![tenant_id.unwrap_or_default(), before, DELETED_AT_ONCE];
            let deleted = self.change(sql, parameters.into()).await?;
            total += deleted;
            if deleted < DELETED_AT_ONCE as u64 {
                return Ok(total);
            }
        }
    }
}
