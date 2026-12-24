use std::ops::Deref;

use eggmail_core::ids;
use eggmail_smtp_protocol::{PlainCredentials, Reply};
use eggmail_storage::records::Domain;
use eggmail_testkit::RawSmtpClient;

use crate::gateway_rig::{GATEWAY_ON, Linked};
use crate::inbound_rig::is_answered;
use crate::intake_rig::{say, send};
use crate::runtime_rig::{RECIPIENT, ServerRig, World};
use crate::stores::{DAY, TestStore, only};

const LAPTOP: &str = "laptop@example.org";
const FROM_LAPTOP: &str = "From: Laptop <laptop@example.org>\r\n";
const OTHERS: [&str; 3] = ["one@dest.example", "two@dest.example", "three@dest.example"];

struct Sending {
    server: ServerRig,
    laptop: Linked,
}

impl Deref for Sending {
    type Target = ServerRig;

    fn deref(&self) -> &ServerRig {
        &self.server
    }
}

impl Sending {
    async fn with_own_domain(store: TestStore, settings: &[(&str, &str)]) -> Self {
        Self::start(store, false, settings).await
    }

    async fn on_the_shared_domain(store: TestStore) -> Self {
        Self::start(store, true, &[]).await
    }

    async fn start(store: TestStore, is_shared: bool, settings: &[(&str, &str)]) -> Self {
        let world = World::new(store).await.with_settings(&GATEWAY_ON).with_settings(settings);
        world.sign_as_example_org().await;
        let laptop = world.link_a_server(&world.acme, LAPTOP, is_shared).await;
        Self { server: world.start().await, laptop }
    }

    async fn encrypted(&self) -> RawSmtpClient {
        let mut client = self.connect("submission").await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("an encrypted connection");
        client.ehlo().await;
        client
    }

    async fn sign_in_as(&self, user_name: &str, secret: &str) -> (RawSmtpClient, Reply) {
        let mut client = self.encrypted().await;
        let credentials = PlainCredentials {
            authorization_id: String::new(),
            user_name: user_name.to_owned(),
            password: secret.to_owned(),
        };
        let reply = say(&mut client, &format!("AUTH PLAIN {}", credentials.initial_response())).await;
        (client, reply)
    }

    async fn signed_in(&self) -> RawSmtpClient {
        let (client, reply) = self.sign_in_as(&ids::compact(self.laptop.link.id), &self.laptop.secret).await;
        assert_eq!(reply.code(), 235, "{reply}");
        client
    }

    async fn send_to(&self, recipients: &[&str]) -> Reply {
        send(&mut self.signed_in().await, LAPTOP, recipients, &letter(FROM_LAPTOP)).await
    }
}

fn letter(headers: &str) -> String {
    format!(
        "{headers}To: {RECIPIENT}\r\nSubject: Hello\r\nMessage-ID: <{}@example.org>\r\n\
         Date: Mon, 12 Oct 2026 12:30:00 +0000\r\n\r\nWritten at home.\r\n",
        ids::compact(ids::new_id())
    )
}

on_both_stores! {
    async fn mail_of_a_linked_server_leaves_signed_and_without_a_trace_of_its_home(store) {
        let rig = Sending::with_own_domain(store, &[]).await;
        assert_eq!(rig.send_to(&[RECIPIENT]).await.code(), 250);
        rig.settle().await;
        let message = only(rig.internet.remote.messages_to(RECIPIENT));
        assert_eq!(message.sender, LAPTOP);
        let text = message.text();
        assert!(text.contains("DKIM-Signature: ") && text.ends_with("\r\nWritten at home.\r\n"), "{text}");
        assert!(!text.contains("Received:") && !text.contains("127.0.0.1"), "{text}");
    }

    async fn a_linked_server_writes_only_from_its_own_addresses(store) {
        let rig = Sending::with_own_domain(store, &[]).await;
        let mut client = rig.signed_in().await;
        for (sender, headers) in [
            ("news@example.org", FROM_LAPTOP),
            ("", FROM_LAPTOP),
            (LAPTOP, "From: news@example.org\r\n"),
            (LAPTOP, "From: laptop@example.org, news@example.org\r\n"),
            (LAPTOP, "From: laptop@example.org\r\nFrom: news@example.org\r\n"),
            (LAPTOP, "From: laptop@example.org\r\nSender: news@example.org\r\n"),
            (LAPTOP, ""),
        ] {
            let reply = send(&mut client, sender, &[RECIPIENT], &letter(headers)).await;
            is_answered(&reply, 550, "5.7.1");
        }

        let reply = send(&mut client, "Laptop@Example.org", &[RECIPIENT], &letter(FROM_LAPTOP)).await;
        assert_eq!(reply.code(), 250, "{reply}");
    }

    async fn only_the_secret_of_the_link_signs_a_server_in(store) {
        let rig = Sending::with_own_domain(store, &[]).await;
        let phone = rig.link_a_server(&rig.acme, "phone@example.org", false).await;
        let (laptop_id, phone_id) = (ids::compact(rig.laptop.link.id), ids::compact(phone.link.id));
        for (user_name, secret) in [
            (laptop_id.as_str(), phone.secret.as_str()),
            (phone_id.as_str(), rig.laptop.secret.as_str()),
            (LAPTOP, rig.laptop.secret.as_str()),
            (laptop_id.as_str(), "egml_wrong"),
        ] {
            let (_, reply) = rig.sign_in_as(user_name, secret).await;
            is_answered(&reply, 535, "5.7.8");
        }
    }

    async fn a_link_that_ends_stops_an_open_connection(store) {
        let rig = Sending::with_own_domain(store, &[]).await;
        let mut client = rig.signed_in().await;
        rig.end_link(&rig.laptop).await;
        is_answered(&say(&mut client, &format!("MAIL FROM:<{LAPTOP}>")).await, 530, "5.7.0");
        let (_, reply) = rig.sign_in_as(&ids::compact(rig.laptop.link.id), &rig.laptop.secret).await;
        assert_eq!(reply.code(), 535, "{reply}");
    }

    async fn a_disabled_owner_stops_the_mail_of_the_server(store) {
        let rig = Sending::with_own_domain(store, &[]).await;
        let mut client = rig.signed_in().await;
        rig.disable_owner_of(&rig.laptop).await;
        is_answered(&say(&mut client, &format!("MAIL FROM:<{LAPTOP}>")).await, 530, "5.7.0");
    }

    async fn a_shared_address_writes_only_to_people_who_wrote_first(store) {
        let rig = Sending::on_the_shared_domain(store).await;
        is_answered(&rig.send_to(&[RECIPIENT]).await, 550, "5.7.1");
        let writer = ["RCPT@dest.example".to_owned()];
        let known = rig.config.add_gateway_correspondents(rig.laptop.link.id, &writer, rig.now()).await;
        known.expect("the writer is saved");
        assert_eq!(rig.send_to(&[RECIPIENT]).await.code(), 250);
        is_answered(&rig.send_to(&[RECIPIENT, OTHERS[0]]).await, 550, "5.7.1");
    }

    async fn a_server_writes_to_a_limited_number_of_recipients_a_day(store) {
        let rig = Sending::with_own_domain(store, &[("Gateway:DailySendLimit", "2")]).await;
        is_answered(&rig.send_to(&OTHERS).await, 450, "4.7.1");
        assert_eq!(rig.send_to(&OTHERS[..2]).await.code(), 250);
        is_answered(&rig.send_to(&OTHERS[2..]).await, 450, "4.7.1");
        rig.settle().await;
        rig.pass(DAY);
        assert_eq!(rig.send_to(&OTHERS[2..]).await.code(), 250);
    }

    async fn mail_the_gateway_refuses_does_not_count(store) {
        let rig = Sending::with_own_domain(store, &[("Gateway:DailySendLimit", "2")]).await;
        let domain = only(rig.config.domains(Some(rig.acme.id)).await.expect("the domains are readable"));
        for (sending_paused, expected) in [(true, 550), (false, 250)] {
            rig.save_domain(Domain { sending_paused, ..domain.clone() }).await;
            rig.runtime.verification.registrar().changes.note();
            assert_eq!(rig.send_to(&OTHERS[..2]).await.code(), expected);
        }
    }
}
