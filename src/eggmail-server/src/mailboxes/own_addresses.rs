use eggmail_storage::records::MailboxAddress;
use eggmail_storage::rules::inbound_routing::ascii_domain;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::StorageError;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnAddresses(Vec<MailboxAddress>);

impl OwnAddresses {
    pub async fn of(config: &ConfigStore, mailbox_id: Uuid) -> Result<Self, StorageError> {
        config.mailbox_addresses(mailbox_id).await.map(Self)
    }

    pub fn contains(&self, address: &str) -> bool {
        self.find(address).is_some()
    }

    pub fn find(&self, address: &str) -> Option<&str> {
        let address = comparable(address);
        self.0.iter().map(|own| own.address.as_str()).find(|own| *own == address)
    }

    pub fn aliases(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter(|own| !own.is_primary).map(|own| own.address.as_str())
    }
}

pub(crate) fn with_and_without_tag(local_part: &str) -> impl Iterator<Item = &str> {
    let untagged = local_part.split_once('+').map(|(untagged, _)| untagged).filter(|name| !name.is_empty());
    [Some(local_part), untagged].into_iter().flatten()
}

pub(crate) fn comparable(address: &str) -> String {
    match address.rsplit_once('@') {
        Some((local_part, domain)) => format!("{}@{}", local_part.to_lowercase(), ascii_domain(domain)),
        None => String::new(),
    }
}
