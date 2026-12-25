use std::num::NonZeroU32;

use eggmail_core::{SecretProtector as _, SecretPurpose, ids};
use eggmail_dkim::SigningKey;
use eggmail_server::security::passwords;
use eggmail_storage::records::{DkimKey, Domain, DomainStatus, SmtpCredential, Tenant};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_testkit::PlainSecrets;
use time::OffsetDateTime;

use crate::Result;
use crate::load::options::Login;

pub(crate) const DOMAIN: &str = "bench.test";
const SELECTOR: &str = "bench1";
const USER: &str = "bench";
const PASSWORD: &str = "bench-pass";
const HASH_ITERATIONS: NonZeroU32 = NonZeroU32::new(2000).expect("not zero");

pub(crate) struct Customer {
    pub(crate) tenant: Tenant,
}

impl Customer {
    pub(crate) async fn create(config: &ConfigStore) -> Result<Self> {
        let now = OffsetDateTime::now_utc();
        let tenant = Tenant {
            id: ids::new_id(),
            name: "Bench".to_owned(),
            slug: "bench".to_owned(),
            enabled: true,
            created_at: now,
            store_attachments: false,
            external_id: None,
            quota_bytes: None,
            policy_json: None,
            sending_address_id: None,
        };
        let domain = Domain {
            id: ids::new_id(),
            tenant_id: tenant.id,
            name: DOMAIN.to_owned(),
            status: DomainStatus::Verified,
            return_path_host: None,
            return_path_verified: false,
            created_at: now,
            last_checked_at: Some(now),
            next_check_at: None,
            consecutive_failures: 0,
            temporary_failure_since: None,
            sending_paused: false,
            last_error: None,
        };
        let signing_key = SigningKey::generate()?;
        let dkim_key = DkimKey {
            id: ids::new_id(),
            domain_id: domain.id,
            selector: SELECTOR.to_owned(),
            private_key_protected: PlainSecrets.protect(&signing_key.to_der()?, SecretPurpose::DkimKey)?,
            public_key_base64: signing_key.public_key_base64()?,
            created_at: now,
            active: true,
            retired_at: None,
        };
        let credential = SmtpCredential {
            id: ids::new_id(),
            tenant_id: tenant.id,
            user_name: USER.to_owned(),
            password_hash: passwords::hash_with(PASSWORD, HASH_ITERATIONS),
            enabled: true,
            created_at: now,
        };
        config.upsert_tenant(&tenant).await?;
        config.upsert_domain(&domain).await?;
        config.add_dkim_key(&dkim_key).await?;
        config.upsert_smtp_credential(&credential).await?;
        Ok(Self { tenant })
    }

    pub(crate) fn login() -> Login {
        Login { user: USER.to_owned(), password: PASSWORD.to_owned() }
    }
}
