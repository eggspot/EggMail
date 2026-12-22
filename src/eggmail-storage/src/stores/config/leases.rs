use std::time::Duration;

use time::OffsetDateTime;

use super::ConfigStore;
use crate::engine::{Row, values};
use crate::error::Result;
use crate::instants;
use crate::records::Lease;
use crate::stores::stored::Stored as _;

const ACQUIRE: &str = "INSERT INTO lease (name, owner, lease_until, fencing_token) VALUES ($1, $2, $3, 1) \
    ON CONFLICT (name) DO UPDATE SET owner = excluded.owner, lease_until = excluded.lease_until, \
    fencing_token = lease.fencing_token + CASE WHEN lease.lease_until > $4 THEN 0 ELSE 1 END \
    WHERE lease.lease_until <= $4 OR lease.owner = excluded.owner \
    RETURNING name, owner, lease_until, fencing_token";

impl ConfigStore {
    pub async fn acquire_lease(
        &self,
        name: &str,
        owner: &str,
        duration: Duration,
        now: OffsetDateTime,
    ) -> Result<Option<Lease>> {
        let parameters = values![name.to_owned(), owner.to_owned(), now + duration, now];
        self.write(parameters, |session, parameters| {
            Box::pin(async move { session.record(ACQUIRE, parameters, |row: &mut Row| Lease::read(row)).await })
        })
        .await
    }

    pub async fn renew_lease(&self, lease: &Lease, duration: Duration, now: OffsetDateTime) -> Result<bool> {
        let sql = "UPDATE lease SET lease_until = $4 WHERE name = $1 AND owner = $2 AND fencing_token = $3";
        let parameters = values![lease.name.clone(), lease.owner.clone(), lease.fencing_token, now + duration];
        Ok(self.change(sql, parameters.into()).await? > 0)
    }

    pub async fn release_lease(&self, name: &str, owner: &str) -> Result<()> {
        let sql = "UPDATE lease SET lease_until = $3 WHERE name = $1 AND owner = $2";
        self.change(sql, values![name.to_owned(), owner.to_owned(), instants::EPOCH].into()).await.map(drop)
    }
}
