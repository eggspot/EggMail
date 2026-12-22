use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{SqlBuilder, values};
use crate::error::Result;
use crate::records::UsageSnapshot;
use crate::stores::stored::{self, Stored as _};

impl ConfigStore {
    pub async fn replace_usage_snapshots(&self, day: i64, snapshots: &[UsageSnapshot]) -> Result<()> {
        self.write((day, snapshots.to_vec()), |session, (day, snapshots)| {
            Box::pin(async move {
                session.execute("DELETE FROM usage_snapshot WHERE day = $1", &values![*day]).await?;
                stored::insert_all(session, snapshots).await
            })
        })
        .await
    }

    pub async fn usage_snapshots(
        &self,
        tenant_id: Option<Uuid>,
        first_day: i64,
        last_day: i64,
    ) -> Result<Vec<UsageSnapshot>> {
        self.read((tenant_id, first_day, last_day), |session, (tenant_id, first_day, last_day)| {
            Box::pin(async move {
                let mut query = SqlBuilder::new(stored::select_sql::<UsageSnapshot>("WHERE day >= "));
                query.bind(*first_day).and("day <= ", *last_day).and_if("tenant_id = ", *tenant_id);
                query.push(" ORDER BY day, tenant_id, domain_id, mailbox_id");
                session.records(query.sql(), query.parameters(), UsageSnapshot::read).await
            })
        })
        .await
    }

    pub async fn delete_usage_snapshots_before(&self, day: i64) -> Result<u64> {
        self.change("DELETE FROM usage_snapshot WHERE day < $1", values![day].into()).await
    }
}
