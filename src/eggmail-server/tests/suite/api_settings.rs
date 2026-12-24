use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::layers::SettingInputs;
use eggmail_server::settings::stored::stored_settings;
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::Tenant;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, text_of, with_settings};
use crate::stores::{DAY, TestStore};

const SETTINGS: &str = "/api/v1/settings";
const GLOBAL_SETTINGS: &str = "/api/v1/admin/settings";
const STORE_ATTACHMENTS: &str = "Content:StoreAttachments";
const METADATA_DAYS: &str = "Retention:MetadataDays";

fn item<'a>(answer: &'a Answer, key: &str) -> &'a Value {
    one_with(&answer["items"], "key", key)
}

async fn allowing_attachments(store: TestStore) -> ApiRig {
    ApiRig::new(store.reopen_with(|options| options.content.allow_attachment_storage = true).await).await
}

impl ApiRig {
    async fn stores_attachments(&self, tenant: &Tenant) -> bool {
        let stored = self.config.tenant(tenant.id).await.expect("the tenants are readable");
        stored.expect("the tenant is stored").store_attachments
    }

    async fn stored_values(&self, tenant: Option<&Tenant>) -> Vec<(String, String)> {
        let settings = self.config.settings(tenant.map(|tenant| tenant.id)).await.expect("the settings are readable");
        settings.into_iter().map(|setting| (setting.key, setting.value_json)).collect()
    }
}

impl Client {
    async fn set(&self, path: &str, values: Value) -> Answer {
        self.put(path, json!({ "values": values })).await
    }
}

on_both_stores! {
    async fn a_tenant_sees_its_settings_and_what_is_locked(store) {
        let rig = allowing_attachments(store).await;
        let answer = rig.signed_in("alice").await.get(SETTINGS).await.is_ok();
        let attachments = item(&answer, STORE_ATTACHMENTS);
        let expected = json!({
            "key": STORE_ATTACHMENTS,
            "value": false,
            "type": "boolean",
            "description": attachments["description"],
            "locked": false,
            "requiresRestart": false,
        });
        assert_eq!(attachments, &expected);
        assert!(!text_of(&attachments["description"]).is_empty());
        let recipients = item(&answer, "Smtp:MaxRecipients");
        assert_eq!((&recipients["locked"], &recipients["value"]), (&json!(true), &json!(50)));
        for for_administrators in ["Webhooks:AllowedNetworks", "Sending:PerHour", "Sending:PerDay"] {
            assert_eq!(item(&answer, for_administrators)["locked"], true, "{for_administrators}");
        }
    }

    async fn a_tenant_can_choose_to_keep_attachments(store) {
        let rig = allowing_attachments(store).await;
        let alice = rig.signed_in("alice").await;
        let changed = alice.set(SETTINGS, json!({ STORE_ATTACHMENTS: true })).await.is_ok();
        assert_eq!(item(&changed, STORE_ATTACHMENTS)["value"], true);
        assert!(rig.stores_attachments(&rig.acme).await);
        assert!(!rig.stores_attachments(&rig.globex).await);

        let key = rig.acme_key().await;
        let file = json!({ "filename": "a.bin", "content": STANDARD.encode([1, 2, 3]) });
        let id = key.sent(json!({ "attachments": [file] })).await;
        rig.deliver_everything(rig.now()).await;
        assert_eq!(key.get(&format!("/api/v1/messages/{id}")).await.is_ok()["rawRetained"], true);
    }

    async fn attachments_stay_locked_until_the_operator_allows_them(store) {
        let store = store.reopen_with(|options| options.content.allow_attachment_storage = false).await;
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        assert_eq!(item(&alice.get(SETTINGS).await.is_ok(), STORE_ATTACHMENTS)["locked"], true);
        alice.set(SETTINGS, json!({ STORE_ATTACHMENTS: true })).await.is_invalid(&[STORE_ATTACHMENTS]);
    }

    async fn every_refused_setting_is_named_in_order(store) {
        let rig = allowing_attachments(store).await;
        let alice = rig.signed_in("alice").await;
        let body = r#"{"values":{"Nope":1,"Content:StoreAttachments":"yes","Smtp:MaxRecipients":10}}"#;
        let refused = alice.send_json(http::Method::PUT, SETTINGS, body).await;
        refused.is_invalid(&["Nope", STORE_ATTACHMENTS, "Smtp:MaxRecipients"]);
        assert!(!rig.stores_attachments(&rig.acme).await);
        alice.put(SETTINGS, json!({})).await.is_invalid(&["values"]);
        alice.put(SETTINGS, json!({ "values": {}, "extra": 1 })).await.is_invalid(&["extra"]);
    }

    async fn a_key_reads_settings_and_never_changes_them(store) {
        let rig = allowing_attachments(store).await;
        let key = rig.acme_key().await;
        key.get(SETTINGS).await.is_ok();
        key.set(SETTINGS, json!({ STORE_ATTACHMENTS: true })).await.is_problem(ErrorCode::Forbidden);
    }

    async fn an_administrator_changes_the_settings_of_the_named_tenant(store) {
        let rig = allowing_attachments(store).await;
        rig.signed_in("root").await.get(SETTINGS).await.is_problem(ErrorCode::ValidationFailed);
        let admin = rig.admin_of(&rig.globex).await;
        let values = json!({ STORE_ATTACHMENTS: true, "Sending:PerHour": 100, "Sending:PerDay": 1000 });
        let changed = admin.set(SETTINGS, values).await.is_ok();
        assert_eq!(item(&changed, "Sending:PerHour")["value"], 100);
        assert!(rig.stores_attachments(&rig.globex).await);
        assert!(!rig.stores_attachments(&rig.acme).await);
        assert!(rig.stored_values(Some(&rig.acme)).await.is_empty());
    }

    async fn global_settings_show_what_the_deployment_fixes(store) {
        let rig = ApiRig::with(store, with_settings(&[("Content:RetentionDays", "10")])).await;
        let admin = rig.signed_in("root").await;
        let answer = admin.get(GLOBAL_SETTINGS).await.is_ok();
        let mode = item(&answer, "History:Mode");
        assert_eq!((&mode["value"], &mode["type"]), (&json!("Full"), &json!("enum")));
        assert_eq!(mode["options"], json!(["StatsOnly", "Full"]));
        assert_eq!(item(&answer, METADATA_DAYS)["value"], 30);
        assert_eq!(item(&answer, "Queue:MaxLifetimeDays")["value"], 5);
        for locked in ["Content:RetentionDays", "Sqlite:SyncMode", "Smtp:MaxMessageSize", "Smtp:MaxRecipients"] {
            assert_eq!(item(&answer, locked)["locked"], true, "{locked}");
        }

        let open: Vec<_> = items_of(&answer["items"]).iter().filter(|item| item["locked"] == false).collect();
        assert!(open.len() > 10);
        for item in open {
            assert_eq!(item["requiresRestart"], true, "{item} would have to be applied live");
        }
    }

    async fn global_settings_are_stored(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let values = json!({ METADATA_DAYS: 0, "Queue:MaxLifetimeDays": 3, "History:Mode": "StatsOnly" });
        let changed = admin.set(GLOBAL_SETTINGS, values).await.is_ok();
        assert_eq!(item(&changed, METADATA_DAYS)["value"], 0);
        assert_eq!(item(&changed, "History:Mode")["value"], "StatsOnly");
        let mut stored = rig.stored_values(None).await;
        stored.sort();
        let expected =
            [("History:Mode", "\"StatsOnly\""), ("Queue:MaxLifetimeDays", "3"), (METADATA_DAYS, "0")];
        assert_eq!(stored, expected.map(|(key, value)| (key.to_owned(), value.to_owned())));
        let answer = admin.get(GLOBAL_SETTINGS).await.is_ok();
        assert_eq!(item(&answer, "Queue:MaxLifetimeDays")["value"], 3);
        assert!(rig.stored_values(Some(&rig.acme)).await.is_empty());
    }

    async fn the_next_start_reads_the_stored_settings(store) {
        let rig = ApiRig::new(store).await;
        let values = json!({
            "History:Mode": "StatsOnly",
            "Retention:MetadataDays": 12,
            "Webhooks:OutboxRetentionDays": 4,
            "Webhooks:AttemptLogDays": 5,
            "Stats:HourlyRetentionDays": 6,
            "Stats:DailyRetentionDays": 7,
            "Content:RetentionDays": 14,
            "Content:StoreAttachments": true,
            "Content:AllowAttachmentStorage": false,
            "Queue:MaxLifetimeDays": 3,
            "Sending:GlobalPerHour": 11,
            "Sending:GlobalPerDay": 22,
            "Sending:TenantPerHour": 33,
            "Sending:TenantPerDay": 44,
            "Sending:DomainPerHour": 55,
            "Sending:DomainPerDay": 66,
            "Sending:WarmupEnabled": true,
        });
        rig.signed_in("root").await.set(GLOBAL_SETTINGS, values).await.is_ok();
        let stored = stored_settings(&rig.config).await.expect("the settings are readable");
        let loaded = LoadedSettings::load(&SettingInputs { stored_settings: stored, ..SettingInputs::default() });
        assert!(loaded.is_valid(), "{:?}", loaded.problems);

        let (storage, sending) = (&loaded.settings.storage, &loaded.settings.sending);
        assert_eq!(storage.history.mode, HistoryMode::StatsOnly);
        let retention = &storage.retention;
        let days = [
            retention.metadata_days,
            retention.webhook_outbox_days,
            retention.webhook_attempt_log_days,
            retention.stats_hourly_days,
            retention.stats_daily_days,
            storage.content.retention_days,
        ];
        assert_eq!(days, [12, 4, 5, 6, 7, 14]);
        assert!(storage.content.store_attachments && !storage.content.allow_attachment_storage);
        assert_eq!(storage.queue.max_lifetime, 3 * DAY);
        let limits = [sending.global, sending.tenant, sending.sending_domain];
        let limits = limits.map(|limits| (limits.per_hour, limits.per_day));
        assert_eq!(limits, [(Some(11), Some(22)), (Some(33), Some(44)), (Some(55), Some(66))]);
        assert!(sending.warm_up_enabled);
    }

    async fn one_refused_global_setting_stops_all_of_them(store) {
        let rig = ApiRig::with(store, with_settings(&[("Content:RetentionDays", "10")])).await;
        let admin = rig.signed_in("root").await;
        let body = r#"{"values":{"Content:RetentionDays":10,"Sqlite:SyncMode":"Full","Retention:MetadataDays":-1,
            "Stats:HourlyRetentionDays":"many","History:Mode":"Everything","Nope":true,"Stats:DailyRetentionDays":9}}"#;
        let refused = admin.send_json(http::Method::PUT, GLOBAL_SETTINGS, body).await;
        refused.is_invalid(&[
            "Content:RetentionDays",
            "Sqlite:SyncMode",
            METADATA_DAYS,
            "Stats:HourlyRetentionDays",
            "History:Mode",
            "Nope",
        ]);
        assert!(rig.stored_values(None).await.is_empty());
        admin.set(GLOBAL_SETTINGS, json!({ "Queue:MaxLifetimeDays": 90 })).await.is_invalid(&["Queue:MaxLifetimeDays"]);
    }

    async fn content_is_never_kept_without_a_limit(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for (days, is_allowed) in [(0, false), (5, false), (6, true), (14, true), (30, true), (31, false)] {
            let answer = admin.set(GLOBAL_SETTINGS, json!({ "Content:RetentionDays": days })).await;
            if is_allowed { answer.is_ok() } else { answer.is_invalid(&["Content:RetentionDays"]) };
        }
    }

    async fn global_settings_are_for_administrators(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        alice.get(GLOBAL_SETTINGS).await.is_problem(ErrorCode::Forbidden);
        alice.set(GLOBAL_SETTINGS, json!({ METADATA_DAYS: 1 })).await.is_problem(ErrorCode::Forbidden);
        assert!(rig.stored_values(None).await.is_empty());
    }
}
