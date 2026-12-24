use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, values};
use crate::error::{Result, StorageError};
use crate::records::{
    DirectoryEntry, Mailbox, MailboxAddress, MailboxMember, MailboxMembership, MailboxPermission, MailboxQuery,
    MailboxSignature, MailboxStatus, Page,
};
use crate::stores::stored::{self, Stored as _};
use crate::{cursors, text};

const MAX_PAGE_SIZE: usize = 500;

impl ConfigStore {
    pub async fn mailbox(&self, id: Uuid) -> Result<Option<Mailbox>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn mailbox_by_external_id(&self, tenant_id: Uuid, external_id: &str) -> Result<Option<Mailbox>> {
        if !text::is_storable(external_id) {
            return Ok(None);
        }

        self.one("WHERE tenant_id = $1 AND external_id = $2", values![tenant_id, external_id.to_owned()].into()).await
    }

    pub async fn mailbox_by_address(&self, address: &str) -> Result<Option<Mailbox>> {
        if !text::is_storable(address) {
            return Ok(None);
        }

        let address = text::normalize_name(address);
        self.shared
            .database
            .lookup(Part::Config, address, |session, address| {
                Box::pin(async move {
                    let owner = "WHERE id = (SELECT mailbox_id FROM mailbox_address WHERE address = $1)";
                    stored::select_one(session, owner, &values![address]).await
                })
            })
            .await
    }

    pub async fn mailboxes(&self, query: &MailboxQuery) -> Result<Page<Mailbox>> {
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let rows = self
            .read((query.clone(), limit), |session, (query, limit)| Box::pin(find_mailboxes(session, query, *limit)))
            .await?;
        Ok(Page::of_rows(rows, limit, |mailbox| cursors::encode(&format!("{}\n{}", mailbox.address, mailbox.id))))
    }

    pub async fn directory(&self, tenant_id: Uuid, part: &str, limit: usize) -> Result<Vec<DirectoryEntry>> {
        if !text::is_storable(part) {
            return Ok(Vec::new());
        }

        let input = (tenant_id, text::normalize_name(part), limit.clamp(1, MAX_PAGE_SIZE));
        self.read(input, |session, (tenant_id, part, limit)| {
            Box::pin(async move {
                let mut sql =
                    SqlBuilder::new("SELECT address, display_name, CAST(0 AS bigint) FROM mailbox WHERE tenant_id = ");
                sql.bind(*tenant_id).and("status = ", MailboxStatus::Active);
                add_part(&mut sql, session.dialect(), "display_name", part);
                sql.push(" UNION ALL SELECT address, name, CAST(1 AS bigint) FROM mail_group WHERE tenant_id = ")
                    .bind(*tenant_id);
                add_part(&mut sql, session.dialect(), "name", part);
                sql.push(" ORDER BY 1 LIMIT ").bind(*limit);
                let read = |row: &mut Row| {
                    Ok(DirectoryEntry { address: row.text()?, name: row.text()?, is_group: row.int()? == 1 })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn count_mailboxes(&self, tenant_id: Uuid) -> Result<usize> {
        let count = self
            .read(tenant_id, |session, tenant_id| {
                Box::pin(async move {
                    let sql = "SELECT COUNT(*) FROM mailbox WHERE tenant_id = $1 AND status <> $2";
                    session.record(sql, &values![*tenant_id, MailboxStatus::Deleted], Row::int).await
                })
            })
            .await?;
        Ok(usize::try_from(count.unwrap_or_default()).unwrap_or(usize::MAX))
    }

    pub async fn mailbox_counts(&self, tenant_ids: &[Uuid]) -> Result<Vec<(Uuid, i64)>> {
        self.read(tenant_ids.to_vec(), |session, tenant_ids| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new("SELECT tenant_id, COUNT(*) FROM mailbox WHERE tenant_id IN ");
                sql.in_list(tenant_ids).push(" GROUP BY tenant_id");
                session.records(sql.sql(), sql.parameters(), |row: &mut Row| Ok((row.id()?, row.int()?))).await
            })
        })
        .await
    }

    pub async fn mailboxes_after(
        &self,
        tenant_id: Option<Uuid>,
        domain_id: Option<Uuid>,
        after: Uuid,
        limit: usize,
    ) -> Result<Vec<Mailbox>> {
        self.read((tenant_id, domain_id, after, limit), |session, (tenant_id, domain_id, after, limit)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(stored::select_sql::<Mailbox>("WHERE id > "));
                sql.bind(*after).and_if("tenant_id = ", *tenant_id).and_if("domain_id = ", *domain_id);
                sql.push(" ORDER BY id LIMIT ").bind(*limit);
                session.records(sql.sql(), sql.parameters(), Mailbox::read).await
            })
        })
        .await
    }

    pub async fn mailboxes_with_ids(&self, ids: &[Uuid]) -> Result<Vec<Mailbox>> {
        self.all_with_ids(ids).await
    }

    pub async fn add_mailbox(&self, mailbox: &Mailbox, aliases: &[String], members: &[MailboxMember]) -> Result<()> {
        let mailbox = Mailbox { address: text::normalize_name(&mailbox.address), ..mailbox.clone() };
        self.write((mailbox, aliases.to_vec(), members.to_vec()), |session, (mailbox, aliases, members)| {
            Box::pin(async move {
                let primary = address_of(session, mailbox, &mailbox.address, true, mailbox.created_at).await?;
                stored::insert(session, &Mailbox { domain_id: primary.domain_id, ..mailbox.clone() }).await?;
                stored::insert(session, &primary).await?;
                for alias in aliases {
                    let address = address_of(session, mailbox, alias, false, mailbox.created_at).await?;
                    stored::insert(session, &address).await?;
                }

                for member in members {
                    stored::insert(session, member).await?;
                }

                Ok(())
            })
        })
        .await
    }

    pub async fn update_mailbox(&self, mailbox: &Mailbox) -> Result<bool> {
        let sql = "UPDATE mailbox SET display_name = $2, status = $3, quota_bytes = $4, daily_send_limit = $5, \
            external_id = $6 WHERE id = $1 AND status <> $7";
        let Mailbox { id, display_name, status, quota_bytes, daily_send_limit, external_id, .. } = mailbox.clone();
        let deleted = MailboxStatus::Deleted;
        let parameters = values![id, display_name, status, quota_bytes, daily_send_limit, external_id, deleted];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn delete_mailbox(&self, id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE mailbox SET status = $2, deleted_at = $3 WHERE id = $1 AND status <> $2";
        Ok(self.change(sql, values![id, MailboxStatus::Deleted, at].into()).await? > 0)
    }

    pub async fn restore_mailbox(&self, id: Uuid, deleted_after: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE mailbox SET status = $2, deleted_at = NULL WHERE id = $1 AND status = $3 AND deleted_at > $4";
        let parameters = values![id, MailboxStatus::Active, MailboxStatus::Deleted, deleted_after];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn mailboxes_to_purge(&self, deleted_before: OffsetDateTime, max: usize) -> Result<Vec<Mailbox>> {
        let rest = "WHERE deleted_at <= $1 AND tenant_id NOT IN \
            (SELECT tenant_id FROM legal_hold WHERE released_at IS NULL) ORDER BY deleted_at, id LIMIT $2";
        self.all(rest, values![deleted_before, max].into()).await
    }

    pub async fn forget_mailbox(&self, id: Uuid) -> Result<()> {
        self.write(id, |session, id| {
            Box::pin(async move {
                for sql in [
                    "DELETE FROM mailbox_address WHERE mailbox_id = $1",
                    "DELETE FROM mailbox_member WHERE mailbox_id = $1",
                    "DELETE FROM mailbox_signature WHERE mailbox_id = $1",
                    "DELETE FROM mail_import WHERE mailbox_id = $1",
                    "DELETE FROM sender_rule WHERE mailbox_id = $1",
                    "DELETE FROM mailbox WHERE id = $1",
                ] {
                    session.execute(sql, &values![*id]).await?;
                }

                Ok(())
            })
        })
        .await
    }

    pub async fn mailbox_addresses(&self, mailbox_id: Uuid) -> Result<Vec<MailboxAddress>> {
        self.all("WHERE mailbox_id = $1 ORDER BY is_primary DESC, address", values![mailbox_id].into()).await
    }

    pub async fn mailbox_addresses_of_domain(&self, domain_id: Uuid) -> Result<Vec<String>> {
        let rest = "WHERE domain_id = $1 AND mailbox_id IN (SELECT id FROM mailbox WHERE status <> $2) \
                    ORDER BY address";
        let addresses: Vec<MailboxAddress> = self.all(rest, values![domain_id, MailboxStatus::Deleted].into()).await?;
        Ok(addresses.into_iter().map(|address| address.address).collect())
    }

    pub async fn add_mailbox_alias(&self, mailbox: &Mailbox, alias: &str, at: OffsetDateTime) -> Result<()> {
        self.write((mailbox.clone(), alias.to_owned(), at), |session, (mailbox, alias, at)| {
            Box::pin(async move {
                let address = address_of(session, mailbox, alias, false, *at).await?;
                stored::insert(session, &address).await
            })
        })
        .await
    }

    pub async fn remove_mailbox_alias(&self, mailbox_id: Uuid, alias: &str) -> Result<bool> {
        let sql = "DELETE FROM mailbox_address WHERE mailbox_id = $1 AND address = $2 AND is_primary = $3";
        Ok(self.change(sql, values![mailbox_id, text::normalize_name(alias), false].into()).await? > 0)
    }

    pub async fn mailbox_members(&self, mailbox_id: Uuid) -> Result<Vec<MailboxMember>> {
        self.all("WHERE mailbox_id = $1 ORDER BY created_at, user_id", values![mailbox_id].into()).await
    }

    pub async fn set_mailbox_member(&self, member: &MailboxMember) -> Result<()> {
        self.upsert(member.clone()).await
    }

    pub async fn remove_mailbox_member(&self, mailbox_id: Uuid, user_id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM mailbox_member WHERE mailbox_id = $1 AND user_id = $2";
        Ok(self.change(sql, values![mailbox_id, user_id].into()).await? > 0)
    }

    pub async fn mailbox_signature(&self, mailbox_id: Uuid) -> Result<Option<MailboxSignature>> {
        self.one("WHERE mailbox_id = $1", values![mailbox_id].into()).await
    }

    pub async fn set_mailbox_signature(&self, signature: &MailboxSignature) -> Result<()> {
        self.upsert(signature.clone()).await
    }

    pub async fn mailboxes_of_user(&self, user_id: Uuid) -> Result<Vec<MailboxMembership>> {
        self.read(user_id, |session, user_id| {
            Box::pin(async move {
                let sql = format!(
                    "SELECT p.permission, {} FROM mailbox_member p JOIN mailbox m ON m.id = p.mailbox_id \
                     WHERE p.user_id = $1 AND m.status <> $2 ORDER BY m.address",
                    stored::columns_of::<Mailbox>("m")
                );
                session.records(&sql, &values![*user_id, MailboxStatus::Deleted], membership).await
            })
        })
        .await
    }

    pub async fn mailboxes_of_people(&self, tenant_id: Uuid) -> Result<Vec<(Uuid, MailboxMembership)>> {
        self.read(tenant_id, |session, tenant_id| {
            Box::pin(async move {
                let sql = format!(
                    "SELECT p.user_id, p.permission, {} FROM mailbox_member p JOIN mailbox m ON m.id = p.mailbox_id \
                     WHERE m.tenant_id = $1 AND m.status <> $2 ORDER BY m.address",
                    stored::columns_of::<Mailbox>("m")
                );
                let read = |row: &mut Row| Ok((row.id()?, membership(row)?));
                session.records(&sql, &values![*tenant_id, MailboxStatus::Deleted], read).await
            })
        })
        .await
    }

    pub async fn mailbox_permission(&self, mailbox_id: Uuid, user_id: Uuid) -> Result<Option<MailboxPermission>> {
        let member: Option<MailboxMember> =
            self.one("WHERE mailbox_id = $1 AND user_id = $2", values![mailbox_id, user_id].into()).await?;
        Ok(member.map(|member| member.permission))
    }
}

async fn address_of(
    session: &mut Session,
    mailbox: &Mailbox,
    address: &str,
    is_primary: bool,
    created_at: OffsetDateTime,
) -> Result<MailboxAddress> {
    let address = text::normalize_name(address);
    let domain_name = address.rsplit_once('@').map(|(_, domain)| domain).unwrap_or_default();
    if stored::exists(session, "gateway_address WHERE address = $1", &values![&address]).await? {
        return Err(StorageError::conflict("The address belongs to a linked server."));
    }

    if stored::exists(session, "mail_group WHERE address = $1", &values![&address]).await? {
        return Err(StorageError::conflict("The address belongs to a group."));
    }

    let of_tenant = "SELECT id FROM domain WHERE name = $1 AND tenant_id = $2";
    let domain_id = session.record(of_tenant, &values![domain_name, mailbox.tenant_id], Row::id).await?;
    Ok(MailboxAddress {
        domain_id: domain_id.ok_or_else(|| StorageError::conflict("The domain does not exist for this tenant."))?,
        address,
        mailbox_id: mailbox.id,
        tenant_id: mailbox.tenant_id,
        is_primary,
        created_at,
    })
}

fn membership(row: &mut Row) -> Result<MailboxMembership> {
    Ok(MailboxMembership { permission: row.kind()?, mailbox: Mailbox::read(row)? })
}

fn add_part(sql: &mut SqlBuilder<'_>, dialect: Dialect, name_column: &str, part: &str) {
    if part.is_empty() {
        return;
    }

    let pattern = format!("%{}%", text::escape_like(part));
    sql.push(" AND (address LIKE ").bind(pattern.clone()).push(" ESCAPE '\\' OR ");
    sql.push(&dialect.contains_ignoring_case(name_column)).bind(pattern).push(" ESCAPE '\\')");
}

async fn find_mailboxes(session: &mut Session, query: &MailboxQuery, limit: usize) -> Result<Vec<Mailbox>> {
    let after = query.cursor.as_deref().map(|cursor| position_of(cursor).ok_or_else(invalid_cursor)).transpose()?;
    let (after_address, after_id) = after.unwrap_or_default();
    let mut sql = SqlBuilder::new(stored::select_sql::<Mailbox>("WHERE (address > "));
    sql.bind(after_address.clone()).push(" OR (address = ").bind(after_address).push(" AND id > ").bind(after_id);
    sql.push("))").and_if("tenant_id = ", query.tenant_id).and_if("domain_id = ", query.domain_id);
    match query.status {
        Some(status) => sql.and("status = ", status),
        None => sql.and("status <> ", MailboxStatus::Deleted),
    };
    sql.push(" ORDER BY address, id LIMIT ").bind(limit + 1);
    session.records(sql.sql(), sql.parameters(), Mailbox::read).await
}

fn position_of(cursor: &str) -> Option<(String, Uuid)> {
    let decoded = cursors::decode(cursor)?;
    let (address, id) = decoded.split_once('\n')?;
    Some((address.to_owned(), id.parse().ok()?))
}

fn invalid_cursor() -> StorageError {
    StorageError::invalid_input("Invalid cursor.")
}
