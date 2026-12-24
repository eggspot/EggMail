use std::num::NonZeroU32;
use std::sync::LazyLock;

use eggmail_core::ids;
use eggmail_server::security::passwords;
use eggmail_storage::records::{DashboardRole, DashboardUser, Tenant};

use crate::stores::TestStore;

pub(crate) const PASSWORD: &str = "correct horse battery";
const FAST_ITERATIONS: NonZeroU32 = NonZeroU32::new(1000).expect("not zero");

static PASSWORD_HASH: LazyLock<String> = LazyLock::new(|| passwords::hash_with(PASSWORD, FAST_ITERATIONS));

impl TestStore {
    pub(crate) async fn add_user(&self, name: &str, role: DashboardRole, tenant: Option<&Tenant>) -> DashboardUser {
        let user = DashboardUser {
            id: ids::new_id(),
            user_name: name.to_owned(),
            password_hash: PASSWORD_HASH.clone(),
            role,
            tenant_id: tenant.map(|tenant| tenant.id),
            enabled: true,
            created_at: self.now(),
            external_id: None,
            display_name: None,
            scopes: None,
            has_second_factor: false,
        };
        self.config.upsert_dashboard_user(&user).await.expect("the user is saved");
        user
    }
}
