use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::settings::mail_clients::MailServers;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::MailFolderRole;
use http::{Method, StatusCode};
use serde_json::json;

use crate::api_mail::{ANNA, MailRig, has_reason, letter};
use crate::api_rig::{ApiRig, ApiSetup, Client, with_settings};
use crate::certificate_samples::{certificate_for, stored};
use crate::stores::{DAY, TestStore};
use crate::web_site::{Pages, site_with};

const HOST: &str = "mail.example.com";
const PROFILE_TYPE: &str = "application/x-apple-aspen-config";
const PATHS: [&str; 2] = ["/mail/config-v1.1.xml", "/.well-known/autoconfig/mail/config-v1.1.xml"];

fn holds(content: &[u8], text: &str) -> bool {
    memchr::memmem::find(content, text.as_bytes()).is_some()
}

fn visitor_of(rig: &ApiRig, mail_servers: Option<MailServers>) -> Client {
    rig.anonymous().through(&site_with(rig, Pages::new().files, mail_servers))
}

fn mail_servers() -> MailServers {
    MailServers { host: HOST.to_owned(), imap_port: Some(993), submission_port: 465 }
}

on_both_stores! {
    async fn a_person_is_told_how_to_set_up_a_mail_app(store) {
        let settings =
            [("Hostname", "mx.example.com"), ("MailClients:Hostname", HOST), ("MailClients:ImapPort", "4993")];
        let rig = MailRig::with(store, with_settings(&settings)).await;
        let expected = json!({
            "address": ANNA,
            "userName": ANNA,
            "imap": { "host": HOST, "port": 4993, "security": "tls" },
            "smtp": { "host": HOST, "port": 465, "security": "tls" },
        });
        assert_eq!(rig.get("/client-settings").await.is_ok().json, expected);
    }

    async fn a_server_without_a_public_name_or_imap_says_so(store) {
        let rig = MailRig::new(store).await;
        for rest in ["/client-settings", "/apple-profile"] {
            has_reason(rig.get(rest).await, ErrorCode::Conflict, "no_mail_host");
        }
    }

    async fn without_imap_an_app_can_only_send(store) {
        let rig = MailRig::with(store, with_settings(&[("Hostname", HOST), ("Imap:Enabled", "false")])).await;
        let shown = rig.get("/client-settings").await.is_ok();
        assert_eq!((&shown["imap"], &shown["smtp"]["port"]), (&json!(null), &json!(465)));
        has_reason(rig.get("/apple-profile").await, ErrorCode::Conflict, "imap_disabled");
    }

    async fn an_apple_device_gets_a_profile_signed_by_the_server(store) {
        let rig = MailRig::with(store, with_settings(&[("Hostname", HOST)])).await;
        let unsigned = rig.get("/apple-profile").await.is_ok();
        assert_eq!(unsigned.header("Content-Type"), Some(PROFILE_TYPE));
        let file_name = format!("mail-{}.mobileconfig", ids::compact(rig.mailbox.id));
        assert!(unsigned.header("Content-Disposition").is_some_and(|value| value.contains(&file_name)), "{unsigned:?}");
        assert!(unsigned.text().starts_with("<?xml") && unsigned.text().contains("<string>Anna Ngô</string>"));

        let certificate = certificate_for(&[HOST], rig.now(), 90 * DAY);
        let row = stored("mail", &[HOST], &certificate, rig.now());
        rig.config.upsert_certificate(&row).await.expect("the certificate is saved");
        rig.server.certificates.reload_if_changed().await.expect("the certificate is loaded");
        let signed = rig.get("/apple-profile").await.is_ok();
        assert_eq!(signed.header("Content-Type"), Some(PROFILE_TYPE));
        assert_eq!(signed.body[0], 0x30, "a signed profile is a DER sequence");
        assert!(holds(&signed.body, unsigned.text()) && holds(&signed.body, HOST));
    }

    async fn nothing_in_a_mailbox_changes_while_the_storage_is_switched(store) {
        let mail_gate = MailGate::default();
        let rig = MailRig::with(store, ApiSetup { mail_gate: mail_gate.clone(), ..ApiSetup::default() }).await;
        let message = rig.received(&letter("one", "first")).await;
        mail_gate.close();
        rig.get("/folders").await.is_ok();
        rig.anna.get(&rig.message_path(&message, "")).await.is_ok();
        for (method, rest) in [
            (Method::POST, "/folders"),
            (Method::POST, "/messages/update"),
            (Method::POST, "/messages/delete"),
            (Method::POST, "/drafts"),
            (Method::POST, "/send"),
            (Method::PUT, "/signature"),
        ] {
            rig.anna.send_json(method, &rig.path(rest), "{}").await.is_problem(ErrorCode::NotReady);
        }

        mail_gate.open();
        rig.post("/folders", json!({ "name": "Clients" })).await.is_created();
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);
    }
}

on_sqlite_store! {
    async fn a_mail_app_finds_the_servers_by_itself(store) {
        let rig = ApiRig::new(store).await;
        let visitor = visitor_of(&rig, Some(mail_servers()));
        for path in PATHS {
            let answer = visitor.get(&format!("{path}?emailaddress=anna%40Example.com")).await.is_ok();
            assert_eq!(answer.header("Content-Type"), Some("text/xml; charset=utf-8"));
            assert!(answer.text().contains("<domain>example.com</domain>"), "{}", answer.text());
            assert!(answer.text().contains("<hostname>mail.example.com</hostname>"), "{}", answer.text());
            assert!(answer.text().contains("<port>993</port>") && answer.text().contains("<port>465</port>"));
        }

        for (host, query, domain) in [
            ("autoconfig.example.com", "", "example.com"),
            ("autoconfig.example.com", "?emailaddress=x@other.example", "other.example"),
            (HOST, "?emailaddress=nonsense", HOST),
            (HOST, "?emailaddress=x@%3Cscript%3E", HOST),
            (HOST, "", HOST),
        ] {
            let answer = visitor.clone().with("Host", host).get(&format!("{}{query}", PATHS[0])).await.is_ok();
            assert!(answer.text().contains(&format!("<domain>{domain}</domain>")), "{host} {query}: {}", answer.text());
        }
    }

    async fn an_app_that_cannot_read_mail_here_is_not_set_up(store) {
        let rig = ApiRig::new(store).await;
        for servers in [None, Some(MailServers { imap_port: None, ..mail_servers() })] {
            let visitor = visitor_of(&rig, servers);
            for path in PATHS {
                visitor.get(path).await.has_status(StatusCode::NOT_FOUND);
            }
        }
    }
}
