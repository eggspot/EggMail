use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Part, Session, SqlBuilder, values};
use crate::error::Result;
use crate::instants;
use crate::records::{
    Domain, FormerGatewayAddress, GatewayAddress, GatewayConnection, GatewayCorrespondent, GatewayLink, GatewayLinkApproval,
    GatewayLinkRequest, RelayRoute,
};
use crate::stores::stored::{self, Stored as _};
use crate::text;

const MAX_FORMER_ADDRESSES: usize = 20;
const LINK_DATA: [&str; 4] = [
    "INSERT INTO gateway_former_address (address, user_id, domain_id) \
     SELECT a.address, l.user_id, a.domain_id FROM gateway_address a JOIN gateway_link l ON l.id = a.link_id \
     WHERE l.id = $1 AND l.is_shared ON CONFLICT DO NOTHING",
    "DELETE FROM gateway_correspondent WHERE link_id = $1",
    "DELETE FROM gateway_address WHERE link_id = $1",
    "DELETE FROM gateway_link WHERE id = $1",
];

impl ConfigStore {
    pub async fn gateway_links(&self) -> Result<Vec<GatewayLink>> {
        self.all("ORDER BY created_at, id", Vec::new()).await
    }

    pub async fn gateway_links_of_user(&self, user_id: Uuid) -> Result<Vec<GatewayLink>> {
        self.all("WHERE user_id = $1 ORDER BY created_at, id", values![user_id].into()).await
    }

    pub async fn gateway_link(&self, id: Uuid) -> Result<Option<GatewayLink>> {
        self.one("WHERE id = $1", values![id].into()).await
    }

    pub async fn find_gateway_link(&self, secret_hash: &[u8]) -> Result<Option<GatewayLink>> {
        self.one("WHERE secret_hash = $1", values![secret_hash.to_vec()].into()).await
    }

    pub async fn gateway_link_by_address(&self, address: &str) -> Result<Option<GatewayLink>> {
        if !text::is_storable(address) {
            return Ok(None);
        }

        self.shared
            .database
            .lookup(Part::Config, text::normalize_name(address), |session, address| {
                Box::pin(async move {
                    let holder = "WHERE id = (SELECT link_id FROM gateway_address WHERE address = $1)";
                    stored::select_one(session, holder, &values![address]).await
                })
            })
            .await
    }

    pub async fn gateway_addresses(&self, link_id: Option<Uuid>) -> Result<Vec<GatewayAddress>> {
        match link_id {
            Some(link_id) => {
                self.all("WHERE link_id = $1 ORDER BY created_at, address", values![link_id].into()).await
            }
            None => self.all("ORDER BY created_at, address", Vec::new()).await,
        }
    }

    pub async fn approve_gateway_link(
        &self,
        link: &GatewayLink,
        address: &str,
        max_links_of_user: usize,
    ) -> Result<GatewayLinkApproval> {
        let address = GatewayAddress {
            address: text::normalize_name(address),
            link_id: link.id,
            domain_id: link.domain_id,
            created_at: link.created_at,
        };
        self.write((link.clone(), address, max_links_of_user), |session, (link, address, max)| {
            Box::pin(approve(session, link, address, *max))
        })
        .await
    }

    pub async fn replace_gateway_addresses(
        &self,
        link: &GatewayLink,
        addresses: &[String],
        now: OffsetDateTime,
    ) -> Result<Vec<String>> {
        let mut addresses: Vec<String> = addresses.iter().map(|address| text::normalize_name(address)).collect();
        addresses.sort_unstable();
        addresses.dedup();
        self.write((link.id, link.domain_id, addresses, now), |session, (link_id, domain_id, addresses, now)| {
            Box::pin(async move {
                let mut drop_others = SqlBuilder::new("DELETE FROM gateway_address WHERE link_id = ");
                drop_others.bind(*link_id).push(" AND address NOT IN ");
                if addresses.is_empty() {
                    drop_others.push("('')");
                } else {
                    drop_others.in_list(addresses);
                }

                session.execute(drop_others.sql(), drop_others.parameters()).await?;
                let mut taken = Vec::new();
                for address in addresses {
                    let own = "gateway_address WHERE address = $1 AND link_id = $2";
                    if stored::exists(session, own, &values![address, *link_id]).await? {
                        continue;
                    }

                    if is_taken(session, address).await? {
                        taken.push(address.clone());
                        continue;
                    }

                    let (link_id, domain_id) = (*link_id, *domain_id);
                    let added = GatewayAddress { address: address.clone(), link_id, domain_id, created_at: *now };
                    stored::insert(session, &added).await?;
                }

                Ok(taken)
            })
        })
        .await
    }

    pub async fn touch_gateway_link(&self, id: Uuid, at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE gateway_link SET last_connected_at = $2 WHERE id = $1";
        self.change(sql, values![id, at].into()).await.map(drop)
    }

    pub async fn try_count_gateway_send(
        &self,
        id: Uuid,
        recipients: i64,
        daily_limit: i64,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let sql = "UPDATE gateway_link \
            SET send_count = CASE WHEN send_day = $2 THEN send_count + $3 ELSE $3 END, send_day = $2 \
            WHERE id = $1 AND CASE WHEN send_day = $2 THEN send_count + $3 ELSE $3 END <= $4";
        let parameters = values![id, instants::day_number(now), recipients, daily_limit];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn take_back_gateway_send(&self, id: Uuid, recipients: i64, counted_at: OffsetDateTime) -> Result<()> {
        let sql = "UPDATE gateway_link SET send_count = send_count - $3 \
            WHERE id = $1 AND send_day = $2 AND send_count >= $3";
        self.change(sql, values![id, instants::day_number(counted_at), recipients].into()).await.map(drop)
    }

    pub async fn delete_gateway_link(&self, id: Uuid) -> Result<bool> {
        self.write(id, |session, id| {
            Box::pin(async move {
                let mut deleted = 0;
                for sql in LINK_DATA {
                    deleted = session.execute(sql, &values![*id]).await?;
                }

                Ok(deleted > 0)
            })
        })
        .await
    }

    pub async fn add_gateway_link_request(&self, request: &GatewayLinkRequest) -> Result<()> {
        self.insert(request.clone()).await
    }

    pub async fn gateway_link_request(&self, code: &str, now: OffsetDateTime) -> Result<Option<GatewayLinkRequest>> {
        if !text::is_storable(code) {
            return Ok(None);
        }

        self.one("WHERE code = $1 AND expires_at > $2", values![code.to_owned(), now].into()).await
    }

    pub async fn find_gateway_link_request(
        &self,
        secret_hash: &[u8],
        now: OffsetDateTime,
    ) -> Result<Option<GatewayLinkRequest>> {
        self.one("WHERE secret_hash = $1 AND expires_at > $2", values![secret_hash.to_vec(), now].into()).await
    }

    pub async fn delete_gateway_link_request(&self, code: &str) -> Result<bool> {
        let sql = "DELETE FROM gateway_link_request WHERE code = $1";
        Ok(self.change(sql, values![code.to_owned()].into()).await? > 0)
    }

    pub async fn delete_expired_gateway_link_requests(&self, now: OffsetDateTime) -> Result<u64> {
        self.change("DELETE FROM gateway_link_request WHERE expires_at <= $1", values![now].into()).await
    }

    pub async fn add_gateway_correspondents(
        &self,
        link_id: Uuid,
        addresses: &[String],
        now: OffsetDateTime,
    ) -> Result<()> {
        let correspondents: Vec<GatewayCorrespondent> = addresses
            .iter()
            .filter(|address| text::is_storable(address))
            .map(|address| GatewayCorrespondent { link_id, address: text::normalize_name(address), created_at: now })
            .collect();
        self.write(correspondents, |session, correspondents| {
            Box::pin(async move {
                let sql = format!("{} ON CONFLICT DO NOTHING", stored::insert_sql::<GatewayCorrespondent>());
                for correspondent in correspondents {
                    session.execute(&sql, &correspondent.values()).await?;
                }

                Ok(())
            })
        })
        .await
    }

    pub async fn is_gateway_correspondent(&self, link_id: Uuid, address: &str) -> Result<bool> {
        if !text::is_storable(address) {
            return Ok(false);
        }

        let found: Option<GatewayCorrespondent> = self
            .one("WHERE link_id = $1 AND address = $2", values![link_id, text::normalize_name(address)].into())
            .await?;
        Ok(found.is_some())
    }

    pub async fn gateway_connections(&self) -> Result<Vec<GatewayConnection>> {
        self.all("ORDER BY created_at, id", Vec::new()).await
    }

    pub async fn gateway_connection_of_domain(&self, domain_id: Uuid) -> Result<Option<GatewayConnection>> {
        self.one("WHERE domain_id = $1", values![domain_id].into()).await
    }

    pub async fn add_gateway_connection(
        &self,
        connection: &GatewayConnection,
        domain: &Domain,
        relay_route: &RelayRoute,
    ) -> Result<()> {
        let domain = Domain { name: text::normalize_domain(&domain.name), ..domain.clone() };
        let record = (connection.clone(), domain, relay_route.clone());
        self.write(record, |session, (connection, domain, relay_route)| {
            Box::pin(async move {
                stored::upsert(session, domain).await?;
                stored::upsert(session, relay_route).await?;
                stored::insert(session, connection).await
            })
        })
        .await
    }

    pub async fn delete_gateway_connection(&self, id: Uuid) -> Result<bool> {
        self.write(id, |session, id| {
            Box::pin(async move {
                session.execute("DELETE FROM relay_route WHERE id = $1", &values![*id]).await?;
                Ok(session.execute("DELETE FROM gateway_connection WHERE id = $1", &values![*id]).await? > 0)
            })
        })
        .await
    }
}

async fn is_taken(session: &mut Session, address: &String) -> Result<bool> {
    Ok(stored::exists(session, "mailbox_address WHERE address = $1", &values![address]).await?
        || stored::exists(session, "gateway_address WHERE address = $1", &values![address]).await?)
}

async fn approve(
    session: &mut Session,
    link: &GatewayLink,
    address: &GatewayAddress,
    max_links_of_user: usize,
) -> Result<GatewayLinkApproval> {
    let links: Vec<GatewayLink> = stored::select(session, "WHERE user_id = $1", &values![link.user_id]).await?;
    if links.len() >= max_links_of_user {
        return Ok(GatewayLinkApproval::TooManyLinks);
    }

    if is_taken(session, &address.address).await? {
        return Ok(GatewayLinkApproval::AddressTaken);
    }

    let former: Vec<FormerGatewayAddress> =
        stored::select(session, "WHERE user_id = $1", &values![link.user_id]).await?;
    let is_own_former = former.iter().any(|former| former.address == address.address);
    let of_anyone = "gateway_former_address WHERE address = $1";
    if !is_own_former && stored::exists(session, of_anyone, &values![&address.address]).await? {
        return Ok(GatewayLinkApproval::AddressTaken);
    }

    if link.is_shared && !is_own_former && former.len() >= MAX_FORMER_ADDRESSES {
        return Ok(GatewayLinkApproval::TooManyFormerAddresses);
    }

    let take_request = "DELETE FROM gateway_link_request WHERE secret_hash = $1 AND expires_at > $2";
    if session.execute(take_request, &values![&link.secret_hash, link.created_at]).await? == 0 {
        return Ok(GatewayLinkApproval::RequestGone);
    }

    let take_back = "DELETE FROM gateway_former_address WHERE address = $1";
    session.execute(take_back, &values![&address.address]).await?;
    stored::insert(session, link).await?;
    stored::insert(session, address).await?;
    Ok(GatewayLinkApproval::Linked)
}
