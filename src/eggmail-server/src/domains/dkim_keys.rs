use std::sync::Arc;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_dkim::{SigningKey, dns_record};
use eggmail_storage::records::{DkimKey, Domain};
use time::OffsetDateTime;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::records::{ExpectedRecord, PublishedDkimKey, RecordOptions, RecordPurpose};
use crate::error::{Result, ServerError};

pub const RETIREMENT_GRACE: Duration = Duration::from_hours(7 * 24);

pub async fn create(
    domain_id: Uuid,
    selector: String,
    secrets: Arc<dyn SecretProtector>,
    now: OffsetDateTime,
    active: bool,
) -> Result<DkimKey> {
    let failed = |error| ServerError::new("The DKIM key could not be created.").caused_by(error);
    let generate = move || {
        let key = SigningKey::generate().map_err(failed)?;
        let private_key = Zeroizing::new(key.to_der().map_err(failed)?);
        Ok(DkimKey {
            id: ids::new_id_at(now),
            domain_id,
            selector,
            private_key_protected: secrets.protect(&private_key, SecretPurpose::DkimKey)?,
            public_key_base64: key.public_key_base64().map_err(failed)?,
            created_at: now,
            active,
            retired_at: None,
        })
    };
    let generated = tokio::task::spawn_blocking(generate).await;
    generated.map_err(|error| ServerError::new("The DKIM key could not be created.").caused_by(error))?
}

pub fn next_selector(existing: &[DkimKey], now: OffsetDateTime) -> String {
    let base = dns_record::suggest_selector(now);
    let is_free = |selector: &String| !existing.iter().any(|key| key.selector.eq_ignore_ascii_case(selector));
    let numbered = (2..).map(|number: u32| format!("{base}-{number}"));
    std::iter::once(base.clone()).chain(numbered).find(is_free).unwrap_or(base)
}

pub fn published(keys: &[DkimKey], now: OffsetDateTime) -> Vec<&DkimKey> {
    let is_published =
        |key: &&DkimKey| key.active || key.retired_at.is_none_or(|retired_at| now < retired_at + RETIREMENT_GRACE);
    let mut published: Vec<_> = keys.iter().filter(is_published).collect();
    published.sort_by_key(|key| (key.created_at, key.id));
    published
}

pub fn plan_records(
    domain: &Domain,
    keys: &[DkimKey],
    now: OffsetDateTime,
    options: &RecordOptions,
    receives_mail: bool,
) -> Vec<ExpectedRecord> {
    let published = published(keys, now);
    let signs = published.iter().any(|key| key.active);
    let newest = published.last().map(|key| key.id);
    let is_needed = |key: &DkimKey| if signs { key.active } else { newest == Some(key.id) };
    let needed: Vec<_> = published.iter().filter(|key| is_needed(key)).map(|key| record_name(domain, key)).collect();
    let of_published = |key: &&DkimKey| PublishedDkimKey {
        selector: key.selector.clone(),
        public_key_base64: key.public_key_base64.clone(),
    };
    let mut records =
        options.plan(&domain.name, &published.iter().map(of_published).collect::<Vec<_>>(), receives_mail);
    for record in records.iter_mut().filter(|record| record.purpose == RecordPurpose::Dkim) {
        record.is_required = needed.contains(&record.host);
    }

    records
}

pub fn record_name(domain: &Domain, key: &DkimKey) -> String {
    dns_record::name(&domain.name, &key.selector)
}
