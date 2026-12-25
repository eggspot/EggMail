use std::sync::Arc;

use eggmail_http_client::{HttpClient, HttpClientOptions, Reach};
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::ingest::Wake;
use eggmail_server::mailboxes::automatic_replies::AutomaticReplies;
use eggmail_server::mailboxes::delivery::{MailboxDelivery, MailboxDeliveryServices};
use eggmail_server::mailboxes::mail_writer::MailWriter;
use eggmail_server::mailboxes::quotas::MailboxQuotas;
use eggmail_server::personal_collections::PersonalCollections;
use eggmail_server::platform_events::PlatformEvents;
use eggmail_server::protection::Protection;
use eggmail_server::protection::virus_scan::VirusScanner;
use eggmail_server::web_push::keys::{PushKeys, new_key};
use eggmail_server::web_push::{WebPush, WebPushServices};
use eggmail_testkit::LocalhostTls;

use crate::stores::TestStore;

pub(crate) struct DeliveryParts {
    pub(crate) protection: Arc<Protection>,
    pub(crate) push: Arc<WebPush>,
    pub(crate) platform: PlatformEvents,
    pub(crate) quotas: MailboxQuotas,
    pub(crate) wake_delivery: Wake,
    pub(crate) wake_actions: Wake,
}

impl DeliveryParts {
    pub(crate) fn of(store: &TestStore, platform: PlatformEvents) -> Self {
        Self {
            protection: store.protection(None, &Arc::default()),
            push: store.web_push(),
            quotas: store.quotas(platform.clone()),
            platform,
            wake_delivery: Arc::new(|| {}),
            wake_actions: Arc::new(|| {}),
        }
    }
}

impl TestStore {
    pub(crate) fn protection(
        &self,
        scanner: Option<Arc<VirusScanner>>,
        changes: &Arc<ChangeSignal>,
    ) -> Arc<Protection> {
        let config = self.config.clone();
        Arc::new(Protection::new(config, scanner, Arc::clone(changes), self.clock.clone(), self.log.clone()))
    }

    pub(crate) fn web_push(&self) -> Arc<WebPush> {
        let trusted_roots = LocalhostTls::shared().trusted_roots();
        let http = HttpClient::start(trusted_roots, HttpClientOptions::default()).expect("TLS can be set up");
        let key = new_key().expect("a key can be made");
        Arc::new(WebPush::new(WebPushServices {
            storage: Arc::clone(&self.storage),
            keys: PushKeys::of_key(&key, "localhost").expect("the key is usable"),
            http,
            reach: Reach::Anywhere,
            clock: self.clock.clone(),
            log: self.log.clone(),
        }))
    }

    pub(crate) fn mailbox_delivery(&self, parts: DeliveryParts) -> MailboxDelivery {
        let storage = || Arc::clone(&self.storage);
        MailboxDelivery::new(MailboxDeliveryServices {
            storage: storage(),
            writer: MailWriter::new(self.mail.clone(), None),
            platform: parts.platform,
            log: self.log.clone(),
            quotas: parts.quotas,
            protection: parts.protection,
            replies: AutomaticReplies::new(storage(), self.clock.clone(), parts.wake_delivery),
            wake_actions: parts.wake_actions,
            push: parts.push,
            collections: PersonalCollections::new(storage(), self.clock.clone()),
            clock: self.clock.clone(),
        })
    }
}
