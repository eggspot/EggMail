use eggmail_server::submission::attachment_choice::SETTING_KEY;
use eggmail_server::submission::{Submission, Submitter};
use eggmail_storage::records::{MessageSource, Setting, Tenant};

use crate::intake_rig::{Changes, accepted, address, submission, submission_options, submitter_with};
use crate::stores::{START, TestStore};

const WITH_ATTACHMENT: &str = "From: news@example.org\r\nTo: rcpt@dest.example\r\nSubject: With a file\r\n\
    MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
    --b\r\nContent-Type: text/plain\r\n\r\nsee attached\r\n\
    --b\r\nContent-Type: application/octet-stream; name=a.bin\r\nContent-Disposition: attachment\r\n\
    Content-Transfer-Encoding: base64\r\n\r\nAQIDBA==\r\n--b--\r\n";

struct Archive {
    store: TestStore,
    tenant: Tenant,
    submitter: Submitter,
    changes: Changes,
}

impl Archive {
    async fn new(store: TestStore, by_default: bool, is_allowed: bool) -> Self {
        let store = store
            .reopen_with(|options| {
                options.content.store_attachments = by_default;
                options.content.allow_attachment_storage = is_allowed;
            })
            .await;
        let known = store.config.tenant_by_slug("acme").await.expect("the tenants are readable");
        let tenant = match known {
            Some(tenant) => tenant,
            None => store.add_sending_tenant("Acme", "example.org").await,
        };
        let (submitter, changes) = submitter_with(&store, submission_options());
        Self { store, tenant, submitter, changes }
    }

    async fn choose(&self, value_json: &str) {
        let setting = Setting {
            key: SETTING_KEY.to_owned(),
            tenant_id: Some(self.tenant.id),
            value_json: value_json.to_owned(),
            updated_at: START,
        };
        self.store.config.set_setting(&setting).await.expect("the setting is saved");
        self.changes.content_settings.note();
    }

    async fn keeps(&self, source: MessageSource, requested: Option<bool>) -> bool {
        let submission = Submission {
            message_id: None,
            source,
            envelope_from: address("news@example.org"),
            store_attachments: requested,
            ..submission(&self.tenant, WITH_ATTACHMENT, &["rcpt@dest.example"])
        };
        let id = accepted(self.submitter.submit(submission).await);
        self.store.deliver_everything(self.store.now()).await;
        let detail = self.store.history.message(self.tenant.id, id).await.expect("the history is readable");
        detail.expect("the message is recorded").raw_retained
    }
}

on_both_stores! {
    async fn the_request_decides_before_the_tenant_and_the_tenant_before_the_server(store) {
        use MessageSource::{Api, Smtp};

        let cases = [
            (Smtp, None, None, false, true, false),
            (Smtp, None, None, true, true, true),
            (Smtp, None, Some(true), false, true, true),
            (Smtp, None, Some(false), true, true, false),
            (Api, None, Some(false), true, true, false),
            (Api, None, Some(true), false, true, true),
            (Api, Some(true), Some(false), false, true, true),
            (Api, Some(false), Some(true), true, true, false),
            (Api, None, Some(true), true, false, false),
            (Smtp, None, Some(true), true, false, false),
        ];
        let mut store = store;
        for case in cases {
            let (source, requested, chosen, by_default, is_allowed, expected) = case;
            let archive = Archive::new(store, by_default, is_allowed).await;
            archive.choose(&chosen.map_or("null".to_owned(), |chosen: bool| chosen.to_string())).await;
            assert_eq!(archive.keeps(source, requested).await, expected, "{case:?}");
            store = archive.store;
        }
    }

    async fn the_flag_of_the_tenant_record_counts_until_the_tenant_chooses(store) {
        let mut archive = Archive::new(store, false, true).await;
        archive.tenant.store_attachments = true;
        assert!(archive.keeps(MessageSource::Smtp, None).await);
        archive.choose("false").await;
        assert!(!archive.keeps(MessageSource::Smtp, None).await);
        archive.choose("\"yes\"").await;
        assert!(archive.keeps(MessageSource::Smtp, None).await, "a value that is no choice is ignored");
    }

    async fn a_choice_is_remembered_for_a_moment_and_a_change_is_seen_at_once(store) {
        let archive = Archive::new(store, false, true).await;
        assert!(!archive.keeps(MessageSource::Smtp, None).await);
        let setting = Setting {
            key: SETTING_KEY.to_owned(),
            tenant_id: Some(archive.tenant.id),
            value_json: "true".to_owned(),
            updated_at: START,
        };
        archive.store.config.set_setting(&setting).await.expect("the setting is saved");
        assert!(!archive.keeps(MessageSource::Smtp, None).await);
        archive.changes.content_settings.note();
        assert!(archive.keeps(MessageSource::Smtp, None).await);
        archive.store.config.set_setting(&Setting { value_json: "false".to_owned(), ..setting }).await.expect("saved");
        assert!(archive.keeps(MessageSource::Smtp, None).await);
        archive.store.pass(submission_options().cache_lifetime);
        assert!(!archive.keeps(MessageSource::Smtp, None).await);
    }

    async fn a_message_without_attachments_is_not_kept(store) {
        let archive = Archive::new(store, true, true).await;
        let plain = "From: news@example.org\r\nSubject: s\r\n\r\nbody\r\n";
        let id = accepted(archive.submitter.submit(submission(&archive.tenant, plain, &["r@dest.example"])).await);
        archive.store.deliver_everything(archive.store.now()).await;
        let detail = archive.store.history.message(archive.tenant.id, id).await.expect("the history is readable");
        assert!(!detail.expect("the message is recorded").raw_retained);
    }
}
