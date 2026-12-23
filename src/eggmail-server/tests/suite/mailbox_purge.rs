use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::mailboxes::RESTORABLE_FOR;
use eggmail_server::mailboxes::purge::MailboxPurge;
use eggmail_storage::records::{
    DomainRemoval, DomainStatus, MailDestination, MailDuplicateRule, MailFlags, MailFolderRole, MailMessageKind,
    MailStoreResult, Mailbox, MailboxStatus, NewMailMessage, Tenant,
};
use uuid::Uuid;

use crate::stores::{SECOND, START, TestStore};

const RAW: &[u8] = b"Subject: Hello\r\n\r\nHello there.\r\n";
const LEASE_NAME: &str = "mailbox-purge";

pub(crate) fn mailbox_of(tenant: &Tenant, address: &str) -> Mailbox {
    Mailbox {
        id: ids::new_id(),
        tenant_id: tenant.id,
        domain_id: Uuid::nil(),
        address: address.to_owned(),
        display_name: String::new(),
        status: MailboxStatus::Active,
        quota_bytes: None,
        daily_send_limit: None,
        external_id: None,
        created_at: START,
        deleted_at: None,
    }
}

fn message_in(mailbox: &Mailbox, number: u8) -> NewMailMessage {
    NewMailMessage {
        id: ids::new_id_at(START),
        tenant_id: mailbox.tenant_id,
        mailbox_id: mailbox.id,
        destination: MailDestination::Role(MailFolderRole::Inbox),
        kind: MailMessageKind::Received,
        received_at: START,
        sent_at: None,
        message_id_header: None,
        in_reply_to: None,
        references: Vec::new(),
        subject: Some("Hello".to_owned()),
        from_name: None,
        from_address: Some("alice@example.org".to_owned()),
        addresses_json: "{}".to_owned(),
        snippet: "Hello there.".to_owned(),
        flags: MailFlags::NONE,
        keywords: Vec::new(),
        attachment_count: 0,
        structure_json: "{}".to_owned(),
        verdict_json: None,
        outbound_message_id: None,
        delivery_json: None,
        raw: Bytes::from_static(RAW),
        object_key: None,
        size: RAW.len() as i64,
        digest: vec![number; 32],
        search_terms: Vec::new(),
        quota_bytes: None,
        duplicate_rule: MailDuplicateRule::KeepBoth,
        written_to: Vec::new(),
    }
}

fn purge_of(store: &TestStore) -> MailboxPurge {
    MailboxPurge::new(Arc::clone(&store.storage), Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _)
}

async fn purged(store: &TestStore) -> usize {
    purge_of(store).run_once().await.expect("the pass runs")
}

async fn mailbox_with_mail(store: &TestStore, tenant: &Tenant, address: &str) -> Mailbox {
    let mailbox = mailbox_of(tenant, address);
    store.config.add_mailbox(&mailbox, &[], &[]).await.expect("the mailbox is added");
    store.mail.ensure_mailbox(tenant.id, mailbox.id, START).await.expect("the folders are created");
    let messages = (0..3).map(|number| message_in(&mailbox, number)).collect();
    let stored = store.mail.add(messages).await.expect("the messages are answered");
    assert!(stored.iter().all(|result| matches!(result, MailStoreResult::Stored(_))), "{stored:?}");
    mailbox
}

async fn has_mail(store: &TestStore, mailbox: &Mailbox) -> bool {
    !store.mail.usage(&[mailbox.id]).await.expect("the usage is readable").is_empty()
}

async fn is_known(store: &TestStore, mailbox: &Mailbox) -> bool {
    store.config.mailbox(mailbox.id).await.expect("the mailboxes are readable").is_some()
}

on_both_stores! {
    async fn a_mailbox_is_gone_with_its_mail_30_days_after_it_was_deleted(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        store.add_domain(&tenant, "example.com", DomainStatus::Verified).await;
        let anna = mailbox_with_mail(&store, &tenant, "anna@example.com").await;
        let ben = mailbox_with_mail(&store, &tenant, "ben@example.com").await;
        assert!(store.config.delete_mailbox(anna.id, store.now()).await.expect("the mailbox is deleted"));

        store.clock.advance(RESTORABLE_FOR - SECOND);
        assert_eq!(purged(&store).await, 0);
        assert!(is_known(&store, &anna).await && has_mail(&store, &anna).await);

        store.clock.advance(SECOND);
        assert_eq!(purged(&store).await, 1);
        assert!(!is_known(&store, &anna).await && !has_mail(&store, &anna).await);
        assert!(is_known(&store, &ben).await && has_mail(&store, &ben).await);
        assert_eq!(purged(&store).await, 0);
        let again = mailbox_of(&tenant, "anna@example.com");
        store.config.add_mailbox(&again, &[], &[]).await.expect("the address is free again");
    }

    async fn the_mailboxes_of_a_deleted_domain_go_at_once(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        let domain = store.add_domain(&tenant, "example.com", DomainStatus::Verified).await;
        let anna = mailbox_with_mail(&store, &tenant, "anna@example.com").await;
        let removal = store.config.delete_domain(domain.id, true).await.expect("the domain is deleted");
        assert_eq!(removal, DomainRemoval::Removed);
        assert_eq!(purged(&store).await, 1);
        assert!(!is_known(&store, &anna).await && !has_mail(&store, &anna).await);
    }

    async fn one_replica_purges_at_a_time(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        store.add_domain(&tenant, "example.com", DomainStatus::Verified).await;
        let anna = mailbox_with_mail(&store, &tenant, "anna@example.com").await;
        store.config.delete_mailbox(anna.id, store.now()).await.expect("the mailbox is deleted");
        store.clock.advance(RESTORABLE_FOR);
        let lease = Duration::from_mins(5);
        let held = store.config.acquire_lease(LEASE_NAME, "another replica", lease, store.now()).await;
        assert!(held.expect("the lease is answered").is_some());
        assert_eq!(purged(&store).await, 0);
        assert!(has_mail(&store, &anna).await);

        store.clock.advance(lease);
        assert_eq!(purged(&store).await, 1);
        assert!(store.lease_is_free(LEASE_NAME).await);
    }
}
