use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{Domain, DomainStatus, InboundDomainSettings};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_rig::{ApiRig, ApiServer, Client, one_with, text_of, with_settings};
use crate::intake_rig::BOUNCE_DOMAIN;
use crate::stores::TestStore;

const MESSAGES: &str = "/api/v1/inbound/messages";
const GIBIBYTE: i64 = 1 << 30;
const MAX_RETENTION_DAYS: u32 = 30;

pub(crate) fn inbound_of(domain: &Domain) -> String {
    format!("/api/v1/domains/{}/inbound", ids::compact(domain.id))
}

impl ApiRig {
    async fn stored_inbound_settings(&self, domain_id: Uuid) -> Option<InboundDomainSettings> {
        self.config.inbound_settings(domain_id).await.expect("the inbound settings are readable")
    }
}

async fn key_and_path(rig: &ApiRig) -> (Client, String) {
    (rig.acme_key().await, inbound_of(&rig.domain_of(&rig.acme).await))
}

async fn with_ceilings(store: TestStore) -> ApiRig {
    let store = store.reopen_with(|options| options.inbound.max_retention_days = MAX_RETENTION_DAYS).await;
    let ceilings = with_settings(&[
        ("Inbound:MaxMessageSize", "5000000"),
        ("Inbound:MaxMessagesPerMinute", "100"),
        ("Inbound:MaxMessagesPerMinutePerRemote", "10"),
        ("Inbound:MaxStoredBytesPerDomain", "1073741824"),
    ]);
    ApiRig::with(store, ceilings).await
}

fn above_every_ceiling(settings: &mut InboundDomainSettings) {
    settings.max_message_bytes = Some(20_000_000);
    settings.max_messages_per_minute = Some(900);
    settings.max_messages_per_minute_per_remote = Some(90);
    settings.max_stored_bytes = Some(0);
    settings.retention_days = Some(365);
}

on_both_stores! {
    async fn a_domain_that_was_never_configured_receives_nothing_and_shows_the_server_defaults(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let settings = key.get(&inbound).await.is_ok();
        assert_eq!(settings["enabled"], false);
        assert_eq!(settings["dmarcAction"], "record_only");
        for member in ["maxMessageBytes", "maxMessagesPerMinute", "maxStoredBytes", "retentionDays", "updatedAt"] {
            assert_eq!(settings.json.get(member), Some(&Value::Null), "{member}");
        }

        let effective = json!({
            "maxMessageBytes": 25 * 1024 * 1024,
            "maxMessagesPerMinute": 600,
            "maxMessagesPerMinutePerRemote": 60,
            "maxStoredBytes": 2 * GIBIBYTE,
            "retentionDays": 7,
        });
        assert_eq!(settings["effective"], effective);
        assert_eq!(settings["mx"]["priority"], 10);
        assert!(settings.json.get("warnings").is_none());
    }

    async fn settings_change_member_by_member_and_null_resets_a_limit(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let body = json!({
            "enabled": true,
            "dmarcAction": "flag",
            "maxMessageBytes": 1_000_000,
            "retentionDays": 30,
            "maxMessagesPerMinute": 5,
        });
        let first = key.patch(&inbound, body).await.is_ok();
        assert_eq!(first["enabled"], true);
        assert_eq!(first["dmarcAction"], "flag");
        assert_eq!(first["maxMessageBytes"], 1_000_000);
        assert_eq!(first["effective"]["retentionDays"], 30);
        assert_eq!(first["effective"]["maxMessageBytes"], 1_000_000);
        assert_eq!(first["updatedAt"], "2026-10-12T12:30:00.000Z");

        let body = json!({ "retentionDays": null, "maxMessagesPerMinute": 9 });
        let second = key.patch(&inbound, body).await.is_ok();
        assert_eq!(second["enabled"], true);
        assert_eq!(second["maxMessageBytes"], 1_000_000);
        assert_eq!(second["retentionDays"], Value::Null);
        assert_eq!(second["effective"]["retentionDays"], 7);
        assert_eq!(second["maxMessagesPerMinute"], 9);
        assert_eq!(key.get(&inbound).await.is_ok().json, second.json);
    }

    async fn keeping_mail_forever_is_zero_days_and_comes_with_a_warning(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let changed = key.patch(&inbound, json!({ "retentionDays": 0 })).await.is_ok();
        assert_eq!(changed["retentionDays"], 0);
        for settings in [changed, key.get(&inbound).await.is_ok()] {
            assert_eq!(settings["warnings"][0]["code"], "retention_unlimited");
        }
    }

    async fn invalid_settings_are_refused_with_the_name_of_the_member(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let invalid = [
            ("dmarcAction", json!("burn")),
            ("dmarcAction", json!("quarantine_flag")),
            ("maxMessageBytes", json!(10)),
            ("maxMessagesPerMinute", json!(0)),
            ("maxMessagesPerMinute", json!(3_000_000_000_i64)),
            ("maxMessagesPerMinutePerRemote", json!(20_000)),
            ("maxStoredBytes", json!(5)),
            ("retentionDays", json!(-1)),
            ("retentionDays", json!(100_000)),
            ("retentionDays", json!("seven")),
        ];
        for (member, value) in invalid {
            key.patch(&inbound, json!({ member: value })).await.is_invalid(&[member]);
        }

        let unknown = json!({ "enabled": true, "bogus": 1 });
        key.patch(&inbound, unknown).await.is_problem(ErrorCode::ValidationFailed);
        assert_eq!(rig.stored_inbound_settings(rig.domain_of(&rig.acme).await.id).await, None);
    }

    async fn an_unknown_dmarc_action_is_answered_with_the_accepted_words(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let refused = key.patch(&inbound, json!({ "dmarcAction": "quarantine" })).await.is_invalid(&["dmarcAction"]);
        assert_eq!(refused["errors"][0]["message"], "Must be one of: record_only, flag, reject.");
    }

    async fn only_a_verified_domain_can_start_to_receive(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let unverified = [
            ("pending.example", DomainStatus::Pending),
            ("verifying.example", DomainStatus::Verifying),
            ("failed.example", DomainStatus::Failed),
        ];
        for (name, status) in unverified {
            let domain = rig.add_domain(&rig.acme, name, status).await;
            let inbound = inbound_of(&domain);
            let refused = key.patch(&inbound, json!({ "enabled": true })).await;
            assert_eq!(refused.is_problem(ErrorCode::DomainNotVerified)["reason"], "inbound_domain_not_verified");
            assert_eq!(rig.stored_inbound_settings(domain.id).await, None, "{name}");
            key.patch(&inbound, json!({ "retentionDays": 3 })).await.is_ok();
            key.patch(&inbound, json!({ "enabled": false })).await.is_ok();
        }

        let shaky = rig.add_domain(&rig.acme, "shaky.example", DomainStatus::TemporaryFailure).await;
        let enabled = key.patch(&inbound_of(&shaky), json!({ "enabled": true })).await.is_ok();
        assert_eq!(enabled["enabled"], true);
    }

    async fn the_domain_of_another_tenant_is_not_found(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let theirs = rig.domain_of(&rig.globex).await;
        let inbound = inbound_of(&theirs);
        key.get(&inbound).await.is_problem(ErrorCode::NotFound);
        key.patch(&inbound, json!({ "enabled": true })).await.is_problem(ErrorCode::NotFound);
        key.get(&format!("{inbound}/routes")).await.is_problem(ErrorCode::NotFound);
        assert_eq!(rig.stored_inbound_settings(theirs.id).await, None);
    }

    async fn received_mail_needs_the_inbound_scope(store) {
        let rig = ApiRig::new(store).await;
        let inbound = inbound_of(&rig.domain_of(&rig.acme).await);
        let sender = rig.key_with(&rig.acme, &[Scope::Read, Scope::Domains, Scope::Send]).await;
        sender.get(&inbound).await.is_problem(ErrorCode::Forbidden);
        sender.get(MESSAGES).await.is_problem(ErrorCode::Forbidden);
        rig.anonymous().get(&inbound).await.is_problem(ErrorCode::Unauthorized);

        let alice = rig.signed_in("alice").await;
        let asked = json!({ "name": "inbox reader", "scopes": ["inbound:read"] });
        let created = alice.post("/api/v1/api-keys", asked).await.is_created();
        assert_eq!(created["scopes"], json!(["inbound:read"]));
        let reader = rig.anonymous().with_key(created.string("key"));
        reader.get(&inbound).await.is_ok();
        reader.get("/api/v1/messages").await.is_problem(ErrorCode::Forbidden);
    }

    async fn a_signed_in_user_needs_the_csrf_token_for_changes(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let alice = rig.signed_in("alice").await;
        alice.patch(&inbound, json!({ "retentionDays": 14 })).await.is_ok();
        let alice = alice.without_csrf_token();
        alice.patch(&inbound, json!({ "retentionDays": 15 })).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(key.get(&inbound).await["retentionDays"], 14);
    }

    async fn a_tenant_can_only_lower_the_limits_of_the_operator(store) {
        let rig = with_ceilings(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let limits = |more: i64| json!({
            "maxMessageBytes": 5_000_000 + more,
            "maxMessagesPerMinute": 100 + more,
            "maxMessagesPerMinutePerRemote": 10 + more,
            "maxStoredBytes": GIBIBYTE + more,
            "retentionDays": 30 + more,
        });
        key.patch(&inbound, limits(0)).await.is_ok();
        let above = key.patch(&inbound, limits(1)).await.is_invalid(&[
            "maxMessageBytes",
            "maxMessagesPerMinute",
            "maxMessagesPerMinutePerRemote",
            "maxStoredBytes",
            "retentionDays",
        ]);
        let retention = one_with(&above["errors"], "field", "retentionDays");
        assert!(text_of(&retention["message"]).contains("Inbound:MaxRetentionDays"), "{retention}");

        let unlimited = json!({ "maxStoredBytes": 0, "retentionDays": 0 });
        key.patch(&inbound, unlimited).await.is_invalid(&["maxStoredBytes", "retentionDays"]);
        assert_eq!(key.get(&inbound).await["retentionDays"], 30);
    }

    async fn the_effective_limits_follow_the_operator_even_for_an_older_larger_setting(store) {
        let rig = with_ceilings(store).await;
        let domain = rig.domain_of(&rig.acme).await;
        rig.receive_at(&domain, above_every_ceiling).await;
        let settings = rig.acme_key().await.get(&inbound_of(&domain)).await.is_ok();
        let effective = json!({
            "maxMessageBytes": 5_000_000,
            "maxMessagesPerMinute": 100,
            "maxMessagesPerMinutePerRemote": 10,
            "maxStoredBytes": GIBIBYTE,
            "retentionDays": 30,
        });
        assert_eq!(settings["effective"], effective);
    }

    async fn a_stored_limit_above_a_lowered_ceiling_only_blocks_a_change_that_names_it(store) {
        let rig = with_ceilings(store).await;
        let domain = rig.domain_of(&rig.acme).await;
        rig.receive_at(&domain, above_every_ceiling).await;
        let (key, inbound) = key_and_path(&rig).await;
        let off = key.patch(&inbound, json!({ "enabled": false })).await.is_ok();
        assert_eq!(off["enabled"], false);
        key.patch(&inbound, json!({ "dmarcAction": "flag", "maxMessagesPerMinute": 50 })).await.is_ok();
        let above = json!({ "retentionDays": 365, "maxMessagesPerMinute": 60 });
        key.patch(&inbound, above).await.is_invalid(&["retentionDays"]);
        key.patch(&inbound, json!({ "retentionDays": 30 })).await.is_ok();
    }

    async fn names_that_receive_bounces_cannot_receive_other_mail(store) {
        let rig = ApiRig::new(store).await;
        let (key, inbound) = key_and_path(&rig).await;
        let example_com = rig.domain_of(&rig.acme).await;
        let host = Some("bounce.example.com".to_owned());
        rig.save_domain(Domain { return_path_host: host, ..example_com }).await;
        for name in [BOUNCE_DOMAIN, "bounce.example.com"] {
            let domain = rig.add_domain(&rig.acme, name, DomainStatus::Verified).await;
            key.patch(&inbound_of(&domain), json!({ "enabled": true })).await.is_invalid(&["enabled"]);
            assert_eq!(rig.stored_inbound_settings(domain.id).await, None, "{name}");
            key.patch(&inbound_of(&domain), json!({ "retentionDays": 3 })).await.is_ok();
        }

        key.patch(&inbound, json!({ "enabled": true })).await.is_ok();
    }

    async fn the_capabilities_say_whether_the_server_receives_mail(store) {
        let rig = ApiRig::new(store).await;
        for (setting, receives) in [("false", false), ("true", true)] {
            let setup = with_settings(&[("Inbound:Enabled", setting)]);
            let server = ApiServer::start(&rig, setup);
            let capabilities = server.anonymous().get("/api/v1/capabilities").await.is_ok();
            assert_eq!(capabilities["inbound"]["enabled"], receives);
        }
    }
}
