use uuid::Uuid;

use super::ConfigStore;
use crate::engine::values;
use crate::error::Result;
use crate::records::{RelayRoute, Setting, SwitchState, TlsPolicy};
use crate::text;

impl ConfigStore {
    pub async fn settings(&self, tenant_id: Option<Uuid>) -> Result<Vec<Setting>> {
        self.all("WHERE tenant_id = $1 ORDER BY key", values![tenant_id.unwrap_or(Uuid::nil())].into()).await
    }

    pub async fn set_setting(&self, setting: &Setting) -> Result<()> {
        self.upsert(setting.clone()).await
    }

    pub async fn tls_policies(&self) -> Result<Vec<TlsPolicy>> {
        self.all("ORDER BY domain_pattern", Vec::new()).await
    }

    pub async fn upsert_tls_policy(&self, policy: &TlsPolicy) -> Result<()> {
        self.upsert(TlsPolicy { domain_pattern: text::normalize_name(&policy.domain_pattern), ..policy.clone() }).await
    }

    pub async fn delete_tls_policy(&self, id: Uuid) -> Result<bool> {
        Ok(self.change("DELETE FROM tls_policy WHERE id = $1", values![id].into()).await? > 0)
    }

    pub async fn relay_routes(&self) -> Result<Vec<RelayRoute>> {
        self.all("ORDER BY priority, name, id", Vec::new()).await
    }

    pub async fn upsert_relay_route(&self, route: &RelayRoute) -> Result<()> {
        self.upsert(route.clone()).await
    }

    pub async fn delete_relay_route(&self, id: Uuid) -> Result<bool> {
        Ok(self.change("DELETE FROM relay_route WHERE id = $1", values![id].into()).await? > 0)
    }

    pub async fn switch_state(&self) -> Result<Option<SwitchState>> {
        self.one("WHERE id = 1", Vec::new()).await
    }

    pub async fn set_switch_state(&self, state: &SwitchState) -> Result<()> {
        let sql = "INSERT INTO switch_state (id, switch_id, role, state, updated_at, detail) \
            VALUES (1, $1, $2, $3, $4, $5) ON CONFLICT (id) DO UPDATE SET switch_id = excluded.switch_id, \
            role = excluded.role, state = excluded.state, updated_at = excluded.updated_at, detail = excluded.detail";
        let SwitchState { switch_id, role, stage, updated_at, detail } = state.clone();
        self.change(sql, values![switch_id, role.name(), stage.name(), updated_at, detail].into()).await?;
        self.shared.gate.apply(Some(state));
        Ok(())
    }
}
