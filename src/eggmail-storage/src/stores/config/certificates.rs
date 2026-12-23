use super::ConfigStore;
use crate::engine::{Row, values};
use crate::error::Result;
use crate::records::{AcmeAccount, AcmeRenewal, EncryptionKey, ObjectEncryptionKey, StoredCertificate};
use crate::stores::stored;
use crate::text;

const MAX_VERSION: &str = "SELECT coalesce(max(version), 0) FROM certificate";

impl ConfigStore {
    pub async fn certificates(&self) -> Result<Vec<StoredCertificate>> {
        self.all("ORDER BY name", Vec::new()).await
    }

    pub async fn certificate_version(&self) -> Result<i64> {
        self.read((), |session, ()| {
            Box::pin(async move { Ok(session.record(MAX_VERSION, &[], Row::int).await?.unwrap_or(0)) })
        })
        .await
    }

    pub async fn upsert_certificate(&self, certificate: &StoredCertificate) -> Result<()> {
        self.write(certificate.clone(), |session, certificate| {
            Box::pin(async move {
                let version = session.record(MAX_VERSION, &[], Row::int).await?.unwrap_or(0) + 1;
                stored::upsert(session, &StoredCertificate { version, ..certificate.clone() }).await
            })
        })
        .await
    }

    pub async fn acme_account(&self, directory_url: &str) -> Result<Option<AcmeAccount>> {
        if !text::is_storable(directory_url) {
            return Ok(None);
        }

        self.one("WHERE directory_url = $1", values![directory_url.to_owned()].into()).await
    }

    pub async fn upsert_acme_account(&self, account: &AcmeAccount) -> Result<()> {
        self.upsert(account.clone()).await
    }

    pub async fn acme_renewals(&self) -> Result<Vec<AcmeRenewal>> {
        self.all("ORDER BY certificate_name", Vec::new()).await
    }

    pub async fn upsert_acme_renewal(&self, renewal: &AcmeRenewal) -> Result<()> {
        self.upsert(renewal.clone()).await
    }

    pub async fn set_acme_advice(&self, certificate_name: &str, advice_json: Option<&str>) -> Result<()> {
        let sql = "INSERT INTO acme_renewal (certificate_name, status, failures, advice_json) \
            VALUES ($1, 'issued', 0, $2) ON CONFLICT (certificate_name) DO UPDATE SET advice_json = excluded.advice_json";
        let parameters = values![certificate_name.to_owned(), advice_json.map(str::to_owned)];
        self.change(sql, parameters.into()).await.map(drop)
    }

    pub async fn set_acme_challenge_state(&self, certificate_name: &str, state_json: Option<&str>) -> Result<()> {
        let sql = "INSERT INTO acme_renewal (certificate_name, status, failures, challenge_state_json) \
            VALUES ($1, 'ordering', 0, $2) \
            ON CONFLICT (certificate_name) DO UPDATE SET challenge_state_json = excluded.challenge_state_json";
        let parameters = values![certificate_name.to_owned(), state_json.map(str::to_owned)];
        self.change(sql, parameters.into()).await.map(drop)
    }

    pub async fn encryption_keys(&self) -> Result<Vec<EncryptionKey>> {
        self.all("ORDER BY key_id", Vec::new()).await
    }

    pub async fn add_encryption_key(&self, key: &EncryptionKey) -> Result<()> {
        self.insert(key.clone()).await
    }

    pub async fn object_encryption_keys(&self) -> Result<Vec<ObjectEncryptionKey>> {
        self.all("ORDER BY key_id", Vec::new()).await
    }

    pub async fn add_object_encryption_key(&self, key: &ObjectEncryptionKey) -> Result<()> {
        self.insert(key.clone()).await
    }

    pub async fn rewrap_encryption_keys(&self, keys: &[EncryptionKey]) -> Result<()> {
        self.write(keys.to_vec(), |session, keys| {
            Box::pin(async move {
                for key in keys {
                    stored::upsert(session, key).await?;
                }

                Ok(())
            })
        })
        .await
    }
}
