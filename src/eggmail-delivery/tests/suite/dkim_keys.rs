use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{LogLevel, SecretProtector, SecretPurpose, SystemClock, ids};
use eggmail_delivery::{DkimKeyUnavailable, DkimSigners};
use eggmail_storage::Storage;
use eggmail_storage::records::{DkimKey, MessageEventType};
use eggmail_testkit::{PlainSecrets, RecordedLog};
use time::OffsetDateTime;

use crate::rig::{
    BreakableTable, MINUTE, RECIPIENT, RepairableSecrets, Rig, RigOptions, add_key, add_signing_key, domain,
    open_storage, open_storage_in,
};

fn signers(storage: &Storage, secrets: &Arc<RepairableSecrets>, remembered_for: Duration) -> DkimSigners {
    DkimSigners::new(storage.config.clone(), secrets.clone(), Arc::new(SystemClock), remembered_for)
}

async fn failure_for(signers: &DkimSigners, sending_domain: &str) -> DkimKeyUnavailable {
    signers.signer_for(sending_domain).await.err().expect("no usable key")
}

#[tokio::test]
async fn mail_of_a_domain_whose_key_cannot_be_read_is_held_and_never_sent_unsigned() {
    let log = Arc::new(RecordedLog::default());
    let secrets = Arc::new(RepairableSecrets::default());
    let rig = Rig::prepare(RigOptions { secrets, log: log.clone(), ..RigOptions::default() }).await;
    add_signing_key(rig.config(), &domain("example.org")).await;
    rig.start_engine();
    let message_id = rig.send_to(&[RECIPIENT]).await;
    rig.until_held().await;
    assert!(rig.remote.messages().is_empty());
    for event_type in [MessageEventType::Deferred, MessageEventType::Delivered, MessageEventType::Bounced] {
        assert!(!rig.has_event(message_id, event_type).await, "{}", event_type.name());
    }

    assert!(rig.claimable_in(4 * MINUTE).await.is_empty());
    assert_eq!(rig.claimable_in(6 * MINUTE).await.len(), 1);
    let errors = log.at(LogLevel::Error);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].message.contains("example.org") && errors[0].error.is_some());
}

#[tokio::test]
async fn a_domain_without_an_active_key_sends_unsigned() {
    let secrets = Arc::new(RepairableSecrets::default());
    let rig = Rig::prepare(RigOptions { secrets: secrets.clone(), ..RigOptions::default() }).await;
    let sending_domain = domain("example.org");
    let inactive = DkimKey {
        id: ids::new_id(),
        domain_id: sending_domain.id,
        selector: "egg1".to_owned(),
        private_key_protected: vec![1],
        public_key_base64: "AAAA".to_owned(),
        created_at: OffsetDateTime::now_utc(),
        active: false,
        retired_at: None,
    };
    add_key(rig.config(), &sending_domain, &inactive).await;
    rig.start_engine();
    rig.deliver_to(&[RECIPIENT]).await;
    assert!(!rig.remote.only_message().text().contains("DKIM-Signature:"));
    assert_eq!(secrets.calls(), 0);
}

#[tokio::test]
async fn a_key_that_cannot_be_read_is_named_and_not_tried_again_for_a_while() {
    let storage = open_storage().await;
    let key = add_signing_key(&storage.config, &domain("example.org")).await;
    let secrets = Arc::new(RepairableSecrets::default());
    let signers = signers(&storage, &secrets, 60 * MINUTE);
    let cases = [("mail.example.org", false), ("example.org", false), ("mail.example.org", true)];
    for (sending_domain, was_known) in cases {
        let failure = failure_for(&signers, sending_domain).await;
        assert_eq!(failure.key_id, Some(key.id));
        assert_eq!(failure.domain, "example.org");
        assert_eq!(failure.was_known, was_known, "{sending_domain}");
    }

    assert_eq!(secrets.calls(), 2);
}

#[tokio::test]
async fn a_repaired_key_is_used_once_the_failure_is_forgotten() {
    let storage = open_storage().await;
    add_signing_key(&storage.config, &domain("example.org")).await;
    let secrets = Arc::new(RepairableSecrets::default());
    let signers = signers(&storage, &secrets, Duration::ZERO);
    failure_for(&signers, "example.org").await;
    secrets.repair();
    let signer = signers.signer_for("example.org").await.expect("a readable key");
    assert!(signer.is_some());
}

#[tokio::test]
async fn a_stored_key_that_is_no_private_key_is_a_failure_and_not_a_missing_key() {
    let storage = open_storage().await;
    let sending_domain = domain("example.org");
    let garbage = [0x30, 0x03, 0x02, 0x01, 0x00];
    let key = DkimKey {
        id: ids::new_id(),
        domain_id: sending_domain.id,
        selector: "egg1".to_owned(),
        private_key_protected: PlainSecrets.protect(&garbage, SecretPurpose::DkimKey).expect("protected"),
        public_key_base64: "AAAA".to_owned(),
        created_at: OffsetDateTime::now_utc(),
        active: true,
        retired_at: None,
    };
    add_key(&storage.config, &sending_domain, &key).await;
    let secrets = Arc::new(RepairableSecrets::default());
    secrets.repair();
    let failure = failure_for(&signers(&storage, &secrets, MINUTE), "example.org").await;
    assert_eq!(failure.key_id, Some(key.id));
}

#[tokio::test]
async fn a_failing_configuration_store_is_a_failure_without_a_key() {
    let directory = tempfile::tempdir().expect("a directory");
    let storage = open_storage_in(directory.path()).await;
    BreakableTable::of(directory.path(), "config.db", "domain").hide();
    let secrets = Arc::new(RepairableSecrets::default());
    let failure = failure_for(&signers(&storage, &secrets, MINUTE), "Example.ORG.").await;
    assert_eq!((failure.domain.as_str(), failure.key_id), ("example.org", None));
}
