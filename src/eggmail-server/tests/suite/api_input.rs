use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use http::{Method, StatusCode};
use mail_parser::{AddressList, Message, MessageParser};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, LOCKOUT, message_with};
use crate::api_sending::attachment;
use crate::user_rig::PASSWORD;

const MESSAGES: &str = "/api/v1/messages";
const RAW_MESSAGES: &str = "/api/v1/messages/raw";
const WEBHOOKS: &str = "/api/v1/webhooks";
const DOMAINS: &str = "/api/v1/domains";
const API_KEYS: &str = "/api/v1/api-keys";
const SMTP_CREDENTIALS: &str = "/api/v1/smtp-credentials";
const SUPPRESSIONS: &str = "/api/v1/suppressions";
const SETTINGS: &str = "/api/v1/settings";
const OWN_PASSWORD: &str = "/api/v1/me/password";
const TENANTS: &str = "/api/v1/admin/tenants";
const USERS: &str = "/api/v1/admin/users";
const RELAY_ROUTES: &str = "/api/v1/admin/relay-routes";
const TLS_POLICIES: &str = "/api/v1/admin/tls-policies";
const GLOBAL_SETTINGS: &str = "/api/v1/admin/settings";
const SESSION: &str = "/api/v1/session";
const HOOK: &str = "https://hooks.example.com/x";
const ADDED_BY_THE_SERVER: [&str; 2] = ["message-id", "date"];

const HOSTILE_TEXTS: [&str; 12] = [
    "x\r\nBcc: evil@x.test",
    "x\nBcc: evil@x.test",
    "x\rBcc: evil@x.test",
    "x\r\n\r\nInjected body",
    "x\u{85}Bcc: evil@x.test",
    "x\u{2028}Bcc: evil@x.test",
    "x\0Bcc: evil@x.test",
    "x\r\n Folded: continuation",
    "x\r\n\tFolded: continuation",
    "=?utf-8?q?x=0D=0ABcc:_evil@x.test?=",
    "\"x\r\nBcc: evil@x.test\" <a@example.com>",
    "x>\r\nBcc: evil@x.test",
];

const HOSTILE_JSON: [&str; 8] = [
    r#""\u0000""#,
    r#""a\u0000b""#,
    r#""\ud800""#,
    r#""a\u0001b""#,
    r#""a\u007fb""#,
    r#""a\r\nb""#,
    r#""a\u2028b""#,
    r#""a\u202eb""#,
];

fn full_message() -> Value {
    let mut file = attachment("report.txt", "text/plain", b"data");
    file["content_id"] = json!("logo1");
    message_with(json!({
        "cc": ["cc@gmail.test"],
        "reply_to": "support@example.com",
        "headers": { "X-Campaign": "autumn" },
        "attachments": [file],
        "tags": ["welcome"],
    }))
}

fn file_with(member: &str, value: &str) -> Value {
    let mut file = attachment("a.txt", "text/plain", b"d");
    file[member] = json!(value);
    json!([file])
}

fn hostile_members(text: &str) -> [(&'static str, Value); 15] {
    [
        ("from", json!(text)),
        ("from", json!(format!("\"{text}\" <noreply@example.com>"))),
        ("from", json!(format!("Acme <{text}>"))),
        ("to", json!([text])),
        ("to", json!([format!("{text}@gmail.test")])),
        ("cc", json!([text])),
        ("bcc", json!([text])),
        ("reply_to", json!(text)),
        ("subject", json!(text)),
        ("headers", json!({ text: "v" })),
        ("headers", json!({ "X-Campaign": text })),
        ("attachments", file_with("filename", text)),
        ("attachments", file_with("content_type", text)),
        ("attachments", file_with("content_id", text)),
        ("tags", json!([text])),
    ]
}

fn read(raw: &[u8]) -> Message<'_> {
    MessageParser::default().parse(raw).expect("a message")
}

fn header_names(message: &Message<'_>) -> Vec<String> {
    let headers = message.headers();
    let names = headers.iter().map(|header| header.raw_name().to_ascii_lowercase());
    names.filter(|name| !ADDED_BY_THE_SERVER.contains(&name.as_str())).collect()
}

fn addresses_in(list: Option<AddressList<'_>>) -> Vec<String> {
    let mailboxes = list.iter().flat_map(AddressList::mailboxes);
    mailboxes.map(|mailbox| mailbox.address().unwrap_or_default().to_owned()).collect()
}

fn is_no_fault_of_the_server(answer: &Answer, told: &str) {
    assert!(!answer.status.is_server_error(), "{told}: {} {}", answer.status, answer.text());
}

struct Callers {
    alice: Client,
    root: Client,
}

impl Callers {
    async fn of(rig: &ApiRig) -> Self {
        Self { alice: rig.signed_in("alice").await, root: rig.signed_in("root").await }
    }

    fn for_path(&self, path: &str) -> &Client {
        if path.contains("/admin/") { &self.root } else { &self.alice }
    }
}

async fn is_unchanged(rig: &ApiRig) {
    let (config, readable) = (&rig.config, "the store is readable");
    assert_eq!(config.tenants().await.expect(readable).len(), 2);
    assert_eq!(config.dashboard_users().await.expect(readable).len(), 3);
    assert_eq!(config.domains(None).await.expect(readable).len(), 2);
    assert!(config.webhook_endpoints(None).await.expect(readable).is_empty());
    assert!(config.relay_routes().await.expect(readable).is_empty());
    assert!(config.tls_policies().await.expect(readable).is_empty());
    assert!(config.settings(None).await.expect(readable).is_empty());
    for tenant in [&rig.acme, &rig.globex] {
        assert!(config.api_keys(tenant.id).await.expect(readable).is_empty());
        assert!(config.smtp_credentials(tenant.id).await.expect(readable).is_empty());
        assert!(config.settings(Some(tenant.id)).await.expect(readable).is_empty());
        assert!(config.suppressions(tenant.id, None, 10).await.expect(readable).items.is_empty());
    }

    assert!(rig.claim_deliveries().await.is_empty());
}

on_sqlite_store! {
    async fn no_text_of_a_caller_adds_a_header_a_recipient_or_a_part(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let good = key.post(MESSAGES, full_message()).await.is_accepted();
        let reference = rig.raw_of(&good).await;
        let expected_names = header_names(&read(&reference));
        let (mut accepted, mut refused) = (0, 0);
        for text in HOSTILE_TEXTS {
            for (member, value) in hostile_members(text) {
                let told = format!("{member} {value}");
                let mut body = full_message();
                body[member] = value;
                let answer = key.post(MESSAGES, body).await;
                if answer.status != StatusCode::ACCEPTED {
                    answer.is_problem(ErrorCode::ValidationFailed);
                    refused += 1;
                    continue;
                }

                accepted += 1;
                assert!(answer["recipients"].as_u64().is_some_and(|count| count <= 3), "{told}");
                let raw = rig.raw_of(&answer).await;
                let message = read(&raw);
                let names = header_names(&message);
                assert!(names.iter().all(|name| expected_names.contains(name)), "{told}: {names:?}");
                assert!(message.bcc().is_none(), "{told}");
                assert_eq!(addresses_in(message.from()), ["noreply@example.com"], "{told}");
                let others = [message.to(), message.cc(), message.reply_to()].map(addresses_in);
                for addresses in &others {
                    assert!(addresses.len() <= 1, "{told}: {addresses:?}");
                    assert!(!addresses.iter().any(|address| address.contains("evil")), "{told}: {addresses:?}");
                }

                assert_eq!(message.body_text(0).as_deref().map(str::trim), Some("plain body"), "{told}");
                assert!(message.attachments().count() <= 1, "{told}");
            }
        }

        assert!(accepted > 0 && refused > accepted, "{accepted} accepted, {refused} refused");
    }

    async fn text_that_looks_like_markup_reads_back_as_it_was_written(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let subject = "=?utf-8?q?x=0D=0ABcc:_evil@x.test?= and \"quotes\" <angle>";
        let sender = r#""Evil\" <bcc@x.test>, Other" <noreply@example.com>"#;
        let answer = key.send_message(json!({ "from": sender, "subject": subject })).await.is_accepted();
        let raw = rig.raw_of(&answer).await;
        let message = read(&raw);
        assert_eq!(message.subject(), Some(subject));
        let from = message.from().and_then(|from| from.first()).expect("a sender");
        assert_eq!((from.name(), from.address()), (Some("Evil\" <bcc@x.test>, Other"), Some("noreply@example.com")));
        assert_eq!(addresses_in(message.from()).len(), 1);
        assert!(message.bcc().is_none());
        for name in ["subject", "from"] {
            assert_eq!(header_names(&message).iter().filter(|header| *header == name).count(), 1, "{name}");
        }
    }

    async fn a_file_name_adds_no_parameter_header_or_part(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for name in [
            "a.txt\"; name=\"b.exe",
            "a;b.txt",
            "a\\b.txt",
            "a\"b.txt",
            "../../etc/passwd",
            "C:\\Windows\\system32\\x.dll",
            "ü ñ 文件.txt",
            "דוח.txt",
            "تقرير.txt",
            "Übersicht (final) – v2.txt",
            "a%0d%0aBcc: evil@x.test.txt",
            "=?utf-8?b?QQ==?=.txt",
            "=?utf-8?q?x=0D=0ABcc:_evil@x.test?=.txt",
            "a b  c.txt",
            "name='x'; size=1.txt",
        ] {
            let file = attachment(name, "text/plain", b"data");
            let answer = key.send_message(json!({ "attachments": [file] })).await.is_accepted();
            let raw = rig.raw_of(&answer).await;
            let message = read(&raw);
            let files: Vec<_> = message.attachments().collect();
            assert_eq!(files.len(), 1, "{name}");
            let disposition = files[0].content_disposition().expect("a disposition");
            assert!(disposition.attributes().all(|(parameter, _)| parameter == "filename"), "{name}: {disposition:?}");
            let shown = files[0].attachment_name().unwrap_or_default();
            let may_be_changed = name.contains("=?") || name.contains(['/', '\\']);
            assert!(shown == name || may_be_changed && !shown.is_empty(), "{name}: {shown}");
            assert!(message.bcc().is_none(), "{name}");
            assert_eq!(files[0].decoded().as_ref(), b"data", "{name}");
        }

        for name in ["a\r\nBcc: evil@x.test.txt", "a\0.txt", "a\u{202e}gnp.exe", "a\u{2028}b.txt"] {
            let file = attachment(name, "text/plain", b"data");
            let refused = key.send_message(json!({ "attachments": [file] })).await;
            refused.is_invalid(&["attachments[0].filename"]);
        }
    }

    async fn an_entry_with_several_addresses_never_counts_as_several(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for entry in [
            "a@gmail.test, b@gmail.test",
            "a@gmail.test; b@gmail.test",
            "a@gmail.test b@gmail.test",
            "<a@gmail.test><b@gmail.test>",
            "Group: a@gmail.test, b@gmail.test;",
        ] {
            let answer = key.send_message(json!({ "to": [entry] })).await;
            is_no_fault_of_the_server(&answer, entry);
            assert!(answer.status != StatusCode::ACCEPTED || answer["recipients"] == 1, "{entry}");
        }
    }

    async fn the_envelope_of_a_raw_message_takes_addresses_only(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let raw = "From: noreply@example.com\r\nTo: alex@gmail.test\r\nSubject: s\r\n\r\nbody\r\n";
        let raw = STANDARD.encode(raw);
        for text in HOSTILE_TEXTS {
            for (from, to) in [
                (text, vec!["alex@gmail.test"]),
                ("noreply@example.com", vec![text]),
                ("noreply@example.com", vec!["alex@gmail.test", text]),
            ] {
                let answer = key.post(RAW_MESSAGES, json!({ "from": from, "to": to, "raw": raw })).await;
                is_no_fault_of_the_server(&answer, text);
                if answer.status != StatusCode::ACCEPTED {
                    continue;
                }

                assert_eq!(answer["recipients"], to.len(), "{text}");
                let stored = rig.queued_message(answer.uuid()).await;
                assert!(stored.ends_with("\r\n\r\nbody\r\n"), "{stored}");
                assert!(!stored.contains("evil"), "{stored}");
                for delivery in rig.claim_deliveries().await {
                    let (sender, recipient) = (delivery.envelope_from.to_string(), delivery.recipient.to_string());
                    assert!(["noreply@example.com", "a@example.com"].contains(&sender.as_str()), "{sender}");
                    let is_plain = |c: char| !c.is_control() && !c.is_whitespace();
                    assert!(!recipient.contains("evil") && recipient.chars().all(is_plain), "{recipient}");
                }
            }
        }
    }

    async fn a_member_an_endpoint_does_not_know_is_refused_and_changes_nothing(store) {
        let rig = ApiRig::new(store).await;
        let callers = Callers::of(&rig).await;
        let (acme, globex) = (ids::compact(rig.acme.id), ids::compact(rig.globex.id));
        let chosen_id = "c0000000000070008000000000000003";
        let domain = || json!({ "name": "mass.example" });
        let webhook = || json!({ "url": HOOK, "event_types": ["*"] });
        let key = || json!({ "name": "k", "scopes": ["read"] });
        let credential = || json!({ "username": "mass-user" });
        let password = || json!({ "currentPassword": PASSWORD, "newPassword": "another long password" });
        let user = || json!({ "userName": "mass-admin", "role": "tenant", "tenantId": acme });
        let tenant = || json!({ "name": "Mass Corp" });
        let relay = || json!({ "name": "mass", "host": "smtp.relay.example", "domains": ["a.example"] });
        let policy = || json!({ "domainPattern": "a.example", "level": "may" });
        let values = || json!({ "values": {} });
        let session = || json!({ "user": "root", "password": PASSWORD });
        for (method, path, mut body, member, value) in [
            (Method::POST, DOMAINS, domain(), "status", json!("verified")),
            (Method::POST, DOMAINS, domain(), "tenantId", json!(globex)),
            (Method::POST, DOMAINS, domain(), "tenant_id", json!(globex)),
            (Method::POST, DOMAINS, domain(), "returnPathVerified", json!(true)),
            (Method::POST, WEBHOOKS, webhook(), "tenantId", json!(globex)),
            (Method::POST, WEBHOOKS, webhook(), "secret", json!("whsec_chosen")),
            (Method::POST, WEBHOOKS, webhook(), "allowlist", json!("169.254.0.0/16")),
            (Method::POST, API_KEYS, key(), "tenantId", json!(globex)),
            (Method::POST, API_KEYS, key(), "role", json!("admin")),
            (Method::POST, API_KEYS, key(), "keyHash", json!("AAAA")),
            (Method::POST, SMTP_CREDENTIALS, credential(), "password", json!("chosen-by-caller")),
            (Method::POST, SMTP_CREDENTIALS, credential(), "tenantId", json!(globex)),
            (Method::POST, SUPPRESSIONS, json!({ "address": "x@example.org" }), "tenantId", json!(globex)),
            (Method::POST, MESSAGES, full_message(), "tenantId", json!(globex)),
            (Method::POST, MESSAGES, full_message(), "envelope_from", json!("x@y.test")),
            (Method::POST, MESSAGES, full_message(), "bounce_address", json!("x@y.test")),
            (Method::POST, OWN_PASSWORD, password(), "role", json!("admin")),
            (Method::POST, OWN_PASSWORD, password(), "user", json!("root")),
            (Method::PUT, SETTINGS, values(), "tenantId", json!(globex)),
            (Method::POST, USERS, user(), "passwordHash", json!("x")),
            (Method::POST, USERS, user(), "enabled", json!(false)),
            (Method::POST, USERS, user(), "mustChangePassword", json!(false)),
            (Method::POST, TENANTS, tenant(), "enabled", json!(false)),
            (Method::POST, TENANTS, tenant(), "id", json!(chosen_id)),
            (Method::POST, RELAY_ROUTES, relay(), "allowInternal", json!(true)),
            (Method::POST, RELAY_ROUTES, relay(), "id", json!(chosen_id)),
            (Method::POST, TLS_POLICIES, policy(), "id", json!(chosen_id)),
            (Method::PUT, GLOBAL_SETTINGS, values(), "tenantId", json!(globex)),
            (Method::POST, SESSION, session(), "role", json!("admin")),
        ] {
            body[member] = value;
            callers.for_path(path).send_json(method, path, &body.to_string()).await.is_invalid(&[member]);
        }

        is_unchanged(&rig).await;
        rig.anonymous().sign_in("alice", PASSWORD).await.is_ok();
    }

    async fn a_tenant_grants_itself_nothing_an_administrator_decides(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for (key, value) in [
            ("Webhooks:AllowedNetworks", json!("169.254.169.254/32")),
            ("Sending:PerHour", json!(1_000_000)),
            ("Sending:PerDay", json!(1_000_000)),
            ("Smtp:MaxRecipients", json!(1_000_000)),
        ] {
            alice.put(SETTINGS, json!({ "values": { key: value } })).await.is_invalid(&[key]);
        }

        let hook = json!({ "url": "https://169.254.169.254/latest/meta-data/", "event_types": ["*"] });
        alice.post(WEBHOOKS, hook).await.is_invalid(&["url"]);
        is_unchanged(&rig).await;
    }

    async fn a_webhook_never_points_to_a_forbidden_address(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let good = json!({ "url": HOOK, "event_types": ["*"] });
        let existing = format!("{WEBHOOKS}/{}", alice.post(WEBHOOKS, good).await.is_created().id());
        for url in [
            "https://127.0.0.1/hook",
            "https://localhost/hook",
            "https://[::1]/hook",
            "https://[::ffff:7f00:1]/hook",
            "https://169.254.169.254/latest/meta-data/",
            "https://2130706433/",
            "https://0x7f.0.0.1/",
            "https://10.0.0.1/",
            "https://user:pass@hooks.example.com/",
            "http://hooks.example.com/",
            "file:///etc/passwd",
            "gopher://hooks.example.com/",
            "https://hooks.example.com/\r\nHost: evil",
            "https://",
            "",
        ] {
            alice.post(WEBHOOKS, json!({ "url": url, "event_types": ["*"] })).await.is_invalid(&["url"]);
            alice.patch(&existing, json!({ "url": url })).await.is_invalid(&["url"]);
        }

        assert_eq!(alice.get(&existing).await.is_ok()["url"], HOOK);
    }

    async fn control_characters_are_refused_in_every_name(store) {
        let rig = ApiRig::new(store).await;
        let callers = Callers::of(&rig).await;
        for text in HOSTILE_JSON {
            for (method, path, body) in [
                (Method::POST, DOMAINS, r#"{"name":$}"#),
                (Method::POST, WEBHOOKS, r#"{"url":$,"event_types":["*"]}"#),
                (Method::POST, WEBHOOKS, r#"{"url":"https://hooks.example.com/x","event_types":[$]}"#),
                (Method::POST, API_KEYS, r#"{"name":$,"scopes":["read"]}"#),
                (Method::POST, API_KEYS, r#"{"name":"k","scopes":[$]}"#),
                (Method::POST, SMTP_CREDENTIALS, r#"{"username":$}"#),
                (Method::POST, SUPPRESSIONS, r#"{"address":$}"#),
                (Method::POST, SUPPRESSIONS, r#"{"address":"x@example.org","reason":$}"#),
                (Method::PUT, SETTINGS, r#"{"values":{$:true}}"#),
                (Method::PUT, SETTINGS, r#"{"values":{"Content:StoreAttachments":$}}"#),
                (Method::POST, TENANTS, r#"{"name":$}"#),
                (Method::POST, USERS, r#"{"userName":$,"role":"admin"}"#),
                (Method::POST, RELAY_ROUTES, r#"{"name":$,"host":"smtp.relay.example","domains":["a.example"]}"#),
                (Method::POST, RELAY_ROUTES, r#"{"name":"r","host":$,"domains":["a.example"]}"#),
                (Method::POST, RELAY_ROUTES, r#"{"name":"r","host":"h.example","userName":$,"password":"p"}"#),
                (Method::POST, RELAY_ROUTES, r#"{"name":"r","host":"smtp.relay.example","domains":[$]}"#),
                (Method::POST, TLS_POLICIES, r#"{"domainPattern":$,"level":"may"}"#),
            ] {
                let body = body.replace('$', text);
                let answer = callers.for_path(path).send_json(method, path, &body).await;
                assert_eq!(answer["code"], ErrorCode::ValidationFailed.name(), "{path} {body}: {}", answer.text());
            }
        }

        is_unchanged(&rig).await;
    }

    async fn hostile_text_in_a_sign_in_is_just_a_wrong_one(store) {
        let rig = ApiRig::new(store).await;
        for text in HOSTILE_JSON {
            for body in [r#"{"user":$,"password":"x"}"#, r#"{"user":"alice","password":$}"#] {
                let answer = rig.anonymous().send_json(Method::POST, SESSION, &body.replace('$', text)).await;
                let is_refused = matches!(answer.status, StatusCode::UNAUTHORIZED | StatusCode::BAD_REQUEST);
                assert!(is_refused, "{body} {text}: {}", answer.text());
            }

            rig.pass(LOCKOUT);
        }
    }

    async fn hostile_text_in_a_password_is_no_error_of_the_server(store) {
        let rig = ApiRig::new(store).await;
        let callers = Callers::of(&rig).await;
        for text in HOSTILE_JSON {
            for (path, body) in [
                (USERS, r#"{"userName":"hostile-pw","role":"admin","password":$}"#),
                (OWN_PASSWORD, r#"{"currentPassword":$,"newPassword":"another long password"}"#),
                (OWN_PASSWORD, r#"{"currentPassword":"correct horse battery","newPassword":$}"#),
            ] {
                let body = body.replace('$', text);
                let answer = callers.for_path(path).send_json(Method::POST, path, &body).await;
                is_no_fault_of_the_server(&answer, &body);
            }
        }
    }

    async fn the_longest_and_oddest_names_are_refused_by_every_check(store) {
        let rig = ApiRig::new(store).await;
        let callers = Callers::of(&rig).await;
        for name in [
            format!("{}!", "a".repeat(250)),
            format!("a{}!", "-".repeat(250)),
            format!("{}!", "a-".repeat(120)),
            format!("{}!", ["a-a-a-a-a-a-a-a-a"; 20].join(".")),
            format!("{}!", ["a"; 120].join(".")),
            format!("{}\n", "_".repeat(250)),
            format!("{}.", "a".repeat(253)),
            format!("{}!", "a".repeat(5000)),
        ] {
            for (path, body, field) in [
                (RELAY_ROUTES, json!({ "name": "r", "host": name, "domains": ["a.example"] }), "host"),
                (RELAY_ROUTES, json!({ "name": name, "host": "h.example", "domains": ["a.example"] }), "name"),
                (TLS_POLICIES, json!({ "domainPattern": name, "level": "may" }), "domainPattern"),
                (SMTP_CREDENTIALS, json!({ "username": name }), "username"),
                (DOMAINS, json!({ "name": name }), "name"),
            ] {
                callers.for_path(path).post(path, body).await.is_invalid(&[field]);
            }
        }

        is_unchanged(&rig).await;
    }
}

on_both_stores! {
    async fn no_filter_reaches_outside_its_tenant_or_its_query(store) {
        let rig = ApiRig::new(store).await;
        let (acme, globex) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        acme.sent(json!({ "to": ["a-user@gmail.test"], "subject": "A subject", "tags": ["a-tag"] })).await;
        let of_globex = json!({
            "from": "noreply@globex.test",
            "to": ["b-secret@gmail.test"],
            "subject": "B subject SECRET",
            "tags": ["b-tag"],
        });
        globex.sent(of_globex).await;
        globex.post(SUPPRESSIONS, json!({ "address": "b-suppressed@example.org" })).await.is_created();

        let long = "x".repeat(400);
        for payload in [
            "' OR '1'='1",
            "'; DROP TABLE message_index; --",
            "\" OR \"\"=\"",
            "%",
            "_",
            "\\",
            "' UNION SELECT 1,2,3 --",
            "%27%20OR%201%3D1",
            "[a-z]",
            "😀",
            "a\0b",
            "\u{202e}",
            &long,
            "\r\nX-Injected: 1",
        ] {
            let value = utf8_percent_encode(payload, NON_ALPHANUMERIC).to_string();
            for filter in ["recipient", "sender", "subject", "status", "tag", "from", "to", "cursor", "limit"] {
                let answer = acme.get(&format!("{MESSAGES}?{filter}={value}")).await;
                let is_expected = matches!(answer.status, StatusCode::OK | StatusCode::BAD_REQUEST);
                assert!(is_expected, "{filter}={payload:?}: {}", answer.text());
                assert!(!answer.text().contains("SECRET") && !answer.text().contains("b-secret"), "{filter}={payload}");
                assert!(answer.status != StatusCode::OK || answer.items().len() <= 1, "{filter}={payload}");
            }

            for path in [
                "/api/v1/stats?domain=",
                "/api/v1/stats?granularity=",
                "/api/v1/stats?from=",
                "/api/v1/stats/recent-events?limit=",
                "/api/v1/suppressions?cursor=",
                "/api/v1/inbound/messages?to=",
                "/api/v1/inbound/messages?cursor=",
            ] {
                let answer = acme.get(&format!("{path}{value}")).await;
                is_no_fault_of_the_server(&answer, &format!("{path}{payload:?}"));
                assert!(!answer.text().contains("b-suppressed"), "{path}{payload}");
                assert!(!answer.text().contains("SECRET"), "{path}{payload}");
            }
        }

        for client in [&acme, &globex] {
            assert_eq!(client.get(MESSAGES).await.is_ok().items().len(), 1);
        }
    }
}
