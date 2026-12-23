use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    Domain, DomainStatus, InboundActionKind, InboundMatchKind, InboundMessageQuery, InboundRoute, Tenant,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::api_rig::{ApiServer, Client, with_settings};
use crate::inbound_rig::{HOST, InboundRig, RouteTo, SENDER, everything_stored, mail, route, stored_address};
use crate::intake_rig::say;
use crate::stores::{TestStore, only};

const IDN: &str = "xn--bcher-kva.example";

impl InboundRig {
    pub(crate) async fn reading_key(&self, tenant: &Tenant) -> Client {
        let server = ApiServer::start(&self.store, with_settings(&[("Inbound:Enabled", "true"), ("Hostname", HOST)]));
        server.anonymous().with_key(&self.store.add_key(tenant, &[Scope::InboundRead]).await)
    }

    async fn receive_at_an_international_name(&self) -> Domain {
        let domain = self.store.add_domain(&self.globex, IDN, DomainStatus::Verified).await;
        self.store.receive_at(&domain, |_| {}).await;
        self.store.add_route(route(&self.globex, &domain, everything_stored(10))).await;
        self.refresh().await;
        domain
    }

    async fn ask_about(&self, recipient: &str) -> Reply {
        let mut client = self.connect().await;
        let parameters = if recipient.is_ascii() { "" } else { " SMTPUTF8" };
        client.command(&format!("MAIL FROM:<{SENDER}>{parameters}"), 250).await;
        say(&mut client, &format!("RCPT TO:<{recipient}>")).await
    }

    async fn forget_received(&self, tenant: &Tenant, recipient: &str) {
        let recipient = Some(recipient.to_owned());
        let query = InboundMessageQuery { recipient, ..InboundMessageQuery::of_tenant(tenant.id) };
        self.store.inbound.delete_matching(&query).await.expect("the mail is deleted");
    }
}

fn wildcard(order: i64, pattern: &str) -> RouteTo<'_> {
    let (match_kind, action_kind) = (InboundMatchKind::Wildcard, InboundActionKind::Store);
    RouteTo { order, match_kind, local_part: Some(pattern), action_kind }
}

async fn add_unusual_routes(store: &TestStore, tenant: &Tenant, domain: &Domain) {
    let sales = route(tenant, domain, stored_address(40, "sales"));
    let closed = route(tenant, domain, stored_address(60, "closed"));
    let routes = [
        InboundRoute { plus_addressing: true, ..sales },
        route(tenant, domain, wildcard(50, "*-team")),
        InboundRoute { enabled: false, ..closed },
        route(tenant, domain, wildcard(70, "a*b*c")),
    ];
    for route in routes {
        store.add_route(route).await;
    }
}

fn short(reply: &Reply) -> String {
    match reply.enhanced_code() {
        Some(enhanced) if reply.code() != 250 => format!("{} {enhanced}", reply.code()),
        _ => reply.code().to_string(),
    }
}

on_both_stores! {
    async fn the_route_test_and_the_mail_server_agree_on_every_spelling_of_an_address(store) {
        let rig = InboundRig::start(store).await;
        add_unusual_routes(&rig.store, &rig.acme, &rig.example_org).await;
        let international = rig.receive_at_an_international_name().await;
        let (acme, globex) = (rig.reading_key(&rig.acme).await, rig.reading_key(&rig.globex).await);
        let accepted = "250";
        let unknown = "550 5.1.1";
        let of_example_org = [
            ("support", accepted),
            ("SUPPORT", accepted),
            ("Support", accepted),
            ("support+tag", unknown),
            ("sup.port", unknown),
            ("sales", accepted),
            ("sales+q4", accepted),
            ("+sales", unknown),
            ("billing-1", accepted),
            ("BILLING-X", accepted),
            ("billing", unknown),
            ("dev-team", accepted),
            ("team", unknown),
            ("dev-teams", unknown),
            ("abc", accepted),
            ("aXbYc", accepted),
            ("ab", unknown),
            ("acb", unknown),
            ("closed", unknown),
            ("old", accepted),
            ("nobody", unknown),
            ("postmaster", accepted),
            ("POSTMASTER", accepted),
            ("postmaster+x", unknown),
            ("abuse", unknown),
        ];
        let in_domain = |(name, expected)| (format!("{name}@example.org"), expected, &rig.example_org, &acme);
        let of_idn = |domain: &str| (format!("anyone@{domain}"), accepted, &international, &globex);
        let mut cases: Vec<_> = of_example_org.into_iter().map(in_domain).collect();
        cases.push(("Support@Example.ORG".to_owned(), accepted, &rig.example_org, &acme));
        cases.extend([IDN, "b\u{fc}cher.example", "B\u{dc}CHER.example"].map(of_idn));
        for (address, expected, domain, client) in cases {
            assert_eq!(short(&rig.ask_about(&address).await), expected, "{address} over SMTP");
            let encoded = utf8_percent_encode(&address, NON_ALPHANUMERIC);
            let path = format!("/api/v1/domains/{}/inbound/routes/match?address={encoded}", ids::compact(domain.id));
            assert_eq!(client.get(&path).await.is_ok().string("reply"), expected, "{address} over the API");
        }
    }

    async fn an_international_domain_is_one_domain_in_both_of_its_forms(store) {
        let rig = InboundRig::start(store).await;
        rig.receive_at_an_international_name().await;
        for recipient in ["x@xn--bcher-kva.example", "x@b\u{fc}cher.example", "x@B\u{dc}CHER.example"] {
            assert_eq!(rig.ask_about(recipient).await.code(), 250, "{recipient}");
        }

        assert_eq!(rig.deliver(SENDER, "x@xn--bcher-kva.example", &mail()).await.code(), 250);
        assert_eq!(rig.received_by_globex().await.envelope_to, "x@xn--bcher-kva.example");
    }

    async fn a_name_that_only_looks_like_ours_is_refused(store) {
        let rig = InboundRig::start(store).await;
        rig.receive_at_an_international_name().await;
        let look_alikes = [
            "support@\u{435}xample.org",
            "x@b\u{fc}cher.example.evil.test",
            "x@sub.b\u{fc}cher.example",
            "support@example.org..",
            "support@.example.org",
            "support@example.org.evil.test",
            "support@evilexample.org",
            "support@sub.example.org",
            "victim%gmail.test@example.org",
            "gmail.test!victim@example.org",
            "\"victim@gmail.test\"@example.org",
            "@example.org:victim@gmail.test",
        ];
        for recipient in look_alikes {
            let reply = rig.ask_about(recipient).await;
            assert!(reply.is_permanent_failure(), "{recipient}: {reply}");
        }
    }

    async fn a_dot_at_the_end_of_a_domain_changes_nothing_about_the_address(store) {
        let rig = InboundRig::start(store).await;
        rig.receive_at_an_international_name().await;
        let dotted = [
            ("support@example.org.", "support@example.org", &rig.acme),
            ("support@EXAMPLE.ORG.", "support@example.org", &rig.acme),
            ("x@xn--bcher-kva.example.", "x@xn--bcher-kva.example", &rig.globex),
        ];
        for (recipient, address, tenant) in dotted {
            let reply = rig.deliver(SENDER, recipient, &mail()).await;
            if reply.code() == 250 {
                assert_eq!(only(rig.store.received(tenant).await).envelope_to, address);
                rig.forget_received(tenant, address).await;
            } else {
                assert!(reply.is_permanent_failure(), "{recipient}: {reply}");
            }
        }
    }
}
