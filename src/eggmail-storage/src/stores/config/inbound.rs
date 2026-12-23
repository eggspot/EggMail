use std::collections::HashMap;

use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, Session, SqlBuilder, values};
use crate::error::{ConflictReason, Result, StorageError};
use crate::records::{
    InboundActionKind, InboundDomainConfiguration, InboundDomainSettings, InboundMatchKind, InboundRoute,
    MailboxStatus,
};
use crate::stores::stored::{self, Stored as _};

impl ConfigStore {
    pub async fn inbound_settings(&self, domain_id: Uuid) -> Result<Option<InboundDomainSettings>> {
        self.one("WHERE domain_id = $1", values![domain_id].into()).await
    }

    pub async fn upsert_inbound_settings(&self, settings: &InboundDomainSettings) -> Result<()> {
        self.write(settings.clone(), |session, settings| {
            Box::pin(async move {
                require_domain(session, settings.domain_id, settings.tenant_id).await?;
                stored::upsert(session, settings).await
            })
        })
        .await
    }

    pub async fn inbound_routes(&self, domain_id: Uuid) -> Result<Vec<InboundRoute>> {
        self.all("WHERE domain_id = $1 ORDER BY sort_order, id", values![domain_id].into()).await
    }

    pub async fn inbound_route(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<InboundRoute>> {
        self.one("WHERE id = $1 AND tenant_id = $2", values![id, tenant_id].into()).await
    }

    pub async fn upsert_inbound_route(&self, route: &InboundRoute) -> Result<()> {
        self.write(normalized(route), |session, route| Box::pin(upsert_route(session, route))).await
    }

    pub async fn delete_inbound_route(&self, tenant_id: Uuid, id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM inbound_route WHERE id = $1 AND tenant_id = $2";
        Ok(self.change(sql, values![id, tenant_id].into()).await? > 0)
    }

    pub async fn inbound_routes_using_webhook_endpoint(&self, endpoint_id: Uuid) -> Result<Vec<InboundRoute>> {
        let rest = "WHERE action_kind = $1 AND webhook_endpoint_id = $2 ORDER BY domain_id, sort_order, id";
        self.all(rest, values![InboundActionKind::Webhook, endpoint_id].into()).await
    }

    pub async fn receiving_domains(&self, now: OffsetDateTime) -> Result<Vec<InboundDomainConfiguration>> {
        self.read(now, |session, now| Box::pin(receiving_domains(session, *now))).await
    }

    pub async fn has_mailboxes(&self, domain_id: Uuid) -> Result<bool> {
        self.read(domain_id, |session, domain_id| {
            Box::pin(async move {
                let kept = "mailbox_address a JOIN mailbox m ON m.id = a.mailbox_id \
                    WHERE a.domain_id = $1 AND m.status <> $2";
                stored::exists(session, kept, &values![*domain_id, MailboxStatus::Deleted]).await
            })
        })
        .await
    }

    pub async fn has_linked_servers(&self, domain_id: Uuid) -> Result<bool> {
        self.read(domain_id, |session, domain_id| {
            Box::pin(async move {
                stored::exists(session, "gateway_address WHERE domain_id = $1", &values![*domain_id]).await
            })
        })
        .await
    }

    pub async fn inbound_retention_by_domain(&self) -> Result<HashMap<Uuid, Option<i64>>> {
        self.read((), |session, ()| {
            Box::pin(async move {
                let sql = "SELECT domain_id, retention_days FROM inbound_domain_settings";
                let days = session.records(sql, &[], |row| Ok((row.id()?, row.opt_int()?))).await?;
                Ok(days.into_iter().collect())
            })
        })
        .await
    }
}

fn normalized(route: &InboundRoute) -> InboundRoute {
    let local_part = route.local_part.as_ref().filter(|_| route.match_kind != InboundMatchKind::CatchAll);
    let forward_to = route.forward_to.iter().filter(|_| route.action_kind == InboundActionKind::Forward);
    InboundRoute {
        local_part: local_part.map(|local_part| local_part.to_lowercase()),
        webhook_endpoint_id: route.webhook_endpoint_id.filter(|_| route.action_kind == InboundActionKind::Webhook),
        forward_to: forward_to.map(|address| address.trim().to_owned()).collect(),
        ..route.clone()
    }
}

async fn require_domain(session: &mut Session, domain_id: Uuid, tenant_id: Uuid) -> Result<()> {
    if stored::exists(session, "domain WHERE id = $1 AND tenant_id = $2", &values![domain_id, tenant_id]).await? {
        return Ok(());
    }

    Err(StorageError::conflict("The domain does not exist for this tenant."))
}

async fn upsert_route(session: &mut Session, route: &InboundRoute) -> Result<()> {
    require_domain(session, route.domain_id, route.tenant_id).await?;
    if route.action_kind == InboundActionKind::Webhook {
        let endpoint = values![route.webhook_endpoint_id, route.tenant_id];
        if !stored::exists(session, "webhook_endpoint WHERE id = $1 AND tenant_id = $2", &endpoint).await? {
            return Err(StorageError::conflict_because(
                ConflictReason::WebhookEndpointMissing,
                "The webhook endpoint does not exist for this tenant.",
            ));
        }
    }

    let elsewhere = "inbound_route WHERE id = $1 AND (tenant_id <> $2 OR domain_id <> $3)";
    if stored::exists(session, elsewhere, &values![route.id, route.tenant_id, route.domain_id]).await? {
        return Err(StorageError::conflict("A route id belongs to one tenant and domain."));
    }

    stored::upsert(session, route).await
}

async fn receiving_domains(session: &mut Session, now: OffsetDateTime) -> Result<Vec<InboundDomainConfiguration>> {
    let with_mailboxes = "SELECT a.domain_id FROM mailbox_address a JOIN mailbox m ON m.id = a.mailbox_id \
        WHERE m.status <> $1";
    let with_linked_servers = "SELECT domain_id FROM gateway_address";
    let sql = format!(
        "SELECT d.id, d.tenant_id, d.name, d.status, t.enabled, d.id IN ({with_mailboxes}), \
         d.id IN ({with_linked_servers}) FROM domain d JOIN tenant t ON t.id = d.tenant_id \
         WHERE d.id IN ({with_mailboxes}) OR d.id IN ({with_linked_servers}) \
         OR d.id IN (SELECT domain_id FROM inbound_domain_settings WHERE enabled = $2) ORDER BY d.name"
    );
    let read = |row: &mut Row| domain_configuration(row, now);
    let mut domains = session.records(&sql, &values![MailboxStatus::Deleted, true], read).await?;
    if domains.is_empty() {
        return Ok(domains);
    }

    let ids: Vec<Uuid> = domains.iter().map(|domain| domain.domain_id).collect();
    let mut query = SqlBuilder::new(stored::select_sql::<InboundDomainSettings>("WHERE domain_id IN "));
    query.in_list(&ids);
    let stored_settings = session.records(query.sql(), query.parameters(), InboundDomainSettings::read).await?;
    let mut settings: HashMap<Uuid, InboundDomainSettings> =
        stored_settings.into_iter().map(|settings| (settings.domain_id, settings)).collect();
    let mut query = SqlBuilder::new(stored::select_sql::<InboundRoute>("WHERE enabled = "));
    query.bind(true).push(" AND domain_id IN ").in_list(&ids).push(" ORDER BY sort_order, id");
    let mut routes: HashMap<Uuid, Vec<InboundRoute>> = HashMap::new();
    for route in session.records(query.sql(), query.parameters(), InboundRoute::read).await? {
        routes.entry(route.domain_id).or_default().push(route);
    }

    for domain in &mut domains {
        if let Some(stored_settings) = settings.remove(&domain.domain_id) {
            domain.settings = stored_settings;
        }

        domain.routes = routes.remove(&domain.domain_id).unwrap_or_default();
    }

    Ok(domains)
}

fn domain_configuration(row: &mut Row, now: OffsetDateTime) -> Result<InboundDomainConfiguration> {
    let (domain_id, tenant_id) = (row.id()?, row.id()?);
    Ok(InboundDomainConfiguration {
        domain_name: row.text()?,
        domain_id,
        tenant_id,
        domain_status: row.kind()?,
        tenant_enabled: row.flag()?,
        has_mailboxes: row.flag()?,
        has_linked_servers: row.flag()?,
        settings: InboundDomainSettings::disabled(domain_id, tenant_id, now),
        routes: Vec::new(),
    })
}
