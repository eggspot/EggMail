use std::collections::HashMap;

use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Part, Session, values};
use crate::error::{ConflictReason, Result, StorageError};
use crate::records::{CompanyRule, LegalHold, MailGroup, MailGroupMember, SenderRule, SendingAddress};
use crate::stores::stored;
use crate::text;

impl ConfigStore {
    pub async fn sender_rules(&self, tenant_id: Uuid, mailbox_id: Option<Uuid>) -> Result<Vec<SenderRule>> {
        let owner = mailbox_id.unwrap_or_default();
        let rest = "WHERE tenant_id = $1 AND mailbox_id = $2 ORDER BY pattern";
        self.all(rest, values![tenant_id, owner].into()).await
    }

    pub async fn sender_rules_for(&self, tenant_id: Uuid, mailbox_id: Uuid) -> Result<Vec<SenderRule>> {
        let rest = "WHERE tenant_id = $1 AND mailbox_id IN ($2, $3)";
        self.all(rest, values![tenant_id, Uuid::nil(), mailbox_id].into()).await
    }

    pub async fn set_sender_rule(&self, rule: &SenderRule) -> Result<SenderRule> {
        let rule = SenderRule { pattern: text::normalize_name(&rule.pattern), ..rule.clone() };
        self.write(rule, |session, rule| {
            Box::pin(async move {
                let rest = "WHERE tenant_id = $1 AND mailbox_id = $2 AND pattern = $3";
                let parameters = values![rule.tenant_id, rule.mailbox_id.unwrap_or_default(), &rule.pattern];
                let known: Option<SenderRule> = stored::select_one(session, rest, &parameters).await?;
                let id = known.map_or(rule.id, |known| known.id);
                let rule = SenderRule { id, ..rule.clone() };
                stored::upsert(session, &rule).await?;
                Ok(rule)
            })
        })
        .await
    }

    pub async fn delete_sender_rule(&self, tenant_id: Uuid, mailbox_id: Option<Uuid>, id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM sender_rule WHERE id = $1 AND tenant_id = $2 AND mailbox_id = $3";
        Ok(self.change(sql, values![id, tenant_id, mailbox_id.unwrap_or_default()].into()).await? > 0)
    }

    pub async fn company_rules(&self, tenant_id: Uuid) -> Result<Vec<CompanyRule>> {
        self.all("WHERE tenant_id = $1 ORDER BY sort_order, id", values![tenant_id].into()).await
    }

    pub async fn company_rule(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<CompanyRule>> {
        self.one("WHERE id = $1 AND tenant_id = $2", values![id, tenant_id].into()).await
    }

    pub async fn set_company_rule(&self, rule: &CompanyRule) -> Result<()> {
        self.upsert(rule.clone()).await
    }

    pub async fn delete_company_rule(&self, tenant_id: Uuid, id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM company_rule WHERE id = $1 AND tenant_id = $2";
        Ok(self.change(sql, values![id, tenant_id].into()).await? > 0)
    }

    pub async fn mail_groups(&self, tenant_id: Uuid) -> Result<Vec<MailGroup>> {
        self.all("WHERE tenant_id = $1 ORDER BY address", values![tenant_id].into()).await
    }

    pub async fn mail_group(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<MailGroup>> {
        self.one("WHERE id = $1 AND tenant_id = $2", values![id, tenant_id].into()).await
    }

    pub async fn mail_group_by_external_id(&self, tenant_id: Uuid, external_id: &str) -> Result<Option<MailGroup>> {
        if !text::is_storable(external_id) {
            return Ok(None);
        }

        self.one("WHERE tenant_id = $1 AND external_id = $2", values![tenant_id, external_id.to_owned()].into()).await
    }

    pub async fn mail_group_by_address(&self, address: &str) -> Result<Option<MailGroup>> {
        if !text::is_storable(address) {
            return Ok(None);
        }

        let address = text::normalize_name(address);
        self.shared
            .database
            .lookup(Part::Config, address, |session, address| {
                Box::pin(async move { stored::select_one(session, "WHERE address = $1", &values![address]).await })
            })
            .await
    }

    pub async fn mail_group_members(&self, group_id: Uuid) -> Result<Vec<MailGroupMember>> {
        self.all("WHERE group_id = $1 ORDER BY address", values![group_id].into()).await
    }

    pub async fn members_of_mail_groups(&self, tenant_id: Uuid) -> Result<HashMap<Uuid, Vec<MailGroupMember>>> {
        let rest = "WHERE group_id IN (SELECT id FROM mail_group WHERE tenant_id = $1) ORDER BY address";
        let members: Vec<MailGroupMember> = self.all(rest, values![tenant_id].into()).await?;
        let mut by_group: HashMap<Uuid, Vec<MailGroupMember>> = HashMap::new();
        for member in members {
            by_group.entry(member.group_id).or_default().push(member);
        }

        Ok(by_group)
    }

    pub async fn set_mail_group(&self, group: &MailGroup, members: Option<&[MailGroupMember]>) -> Result<()> {
        let group = MailGroup { address: text::normalize_name(&group.address), ..group.clone() };
        let members = members.map(|members| {
            let normalized = |member: &MailGroupMember| MailGroupMember {
                address: text::normalize_name(&member.address),
                group_id: group.id,
                ..member.clone()
            };
            members.iter().map(normalized).collect::<Vec<_>>()
        });
        self.write((group, members), |session, (group, members)| {
            Box::pin(set_group(session, group, members.as_deref()))
        })
        .await
    }

    pub async fn delete_mail_group(&self, tenant_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((tenant_id, id), |session, (tenant_id, id)| {
            Box::pin(async move {
                let sql = "DELETE FROM mail_group WHERE id = $1 AND tenant_id = $2";
                let is_deleted = session.execute(sql, &values![*id, *tenant_id]).await? > 0;
                if is_deleted {
                    session.execute("DELETE FROM mail_group_member WHERE group_id = $1", &values![*id]).await?;
                }

                Ok(is_deleted)
            })
        })
        .await
    }

    pub async fn legal_holds(&self, tenant_id: Uuid) -> Result<Vec<LegalHold>> {
        self.all("WHERE tenant_id = $1 ORDER BY created_at DESC, id", values![tenant_id].into()).await
    }

    pub async fn active_legal_holds(&self) -> Result<Vec<LegalHold>> {
        self.all("WHERE released_at IS NULL ORDER BY id", Vec::new()).await
    }

    pub async fn add_legal_hold(&self, hold: &LegalHold) -> Result<()> {
        self.insert(hold.clone()).await
    }

    pub async fn release_legal_hold(&self, tenant_id: Uuid, id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE legal_hold SET released_at = $3 WHERE id = $1 AND tenant_id = $2 AND released_at IS NULL";
        Ok(self.change(sql, values![id, tenant_id, at].into()).await? > 0)
    }

    pub async fn sending_addresses(&self) -> Result<Vec<SendingAddress>> {
        self.all("ORDER BY name, id", Vec::new()).await
    }

    pub async fn set_sending_address(&self, address: &SendingAddress) -> Result<()> {
        self.upsert(address.clone()).await
    }

    pub async fn delete_sending_address(&self, id: Uuid) -> Result<bool> {
        self.write(id, |session, id| {
            Box::pin(async move {
                let unused = "UPDATE tenant SET sending_address_id = NULL WHERE sending_address_id = $1";
                session.execute(unused, &values![*id]).await?;
                Ok(session.execute("DELETE FROM sending_address WHERE id = $1", &values![*id]).await? > 0)
            })
        })
        .await
    }
}

async fn set_group(session: &mut Session, group: &MailGroup, members: Option<&[MailGroupMember]>) -> Result<()> {
    let address = values![&group.address];
    let is_taken = stored::exists(session, "mailbox_address WHERE address = $1", &address).await?
        || stored::exists(session, "gateway_address WHERE address = $1", &address).await?
        || stored::exists(session, "mail_group WHERE address = $1 AND id <> $2", &values![&group.address, group.id])
            .await?;
    if is_taken {
        return Err(StorageError::conflict_because(
            ConflictReason::AddressTaken,
            "The address belongs to a mailbox, a group or a linked server.",
        ));
    }

    let own = "domain WHERE id = $1 AND tenant_id = $2";
    if !stored::exists(session, own, &values![group.domain_id, group.tenant_id]).await? {
        return Err(StorageError::conflict("The domain does not exist for this tenant."));
    }

    stored::upsert(session, group).await?;
    if let Some(members) = members {
        session.execute("DELETE FROM mail_group_member WHERE group_id = $1", &values![group.id]).await?;
        stored::upsert_all(session, members).await?;
    }

    Ok(())
}
