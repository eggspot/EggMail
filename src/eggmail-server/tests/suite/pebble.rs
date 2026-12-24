use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{SecretProtector as _, SecretPurpose};
use eggmail_server::tls::acme::authority::CertificateOrder;
use eggmail_server::tls::acme::renewal::ISSUED;
use eggmail_server::tls::acme::renewal_advice::RenewalAdvice;
use eggmail_smtp_client::{ClientOptions, SmtpConnection, Target};
use eggmail_storage::records::StoredCertificate;
use eggmail_testkit::PlainSecrets;
use eggmail_tls::{TlsRequirements, TrustStore};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

use crate::acme_rig::{dns_proof, owned};
use crate::action_rig::eventually;
use crate::pebble_rig::{
    Pebble, PebbleRig, broken_dns, has_a_serial_pebble_cannot_find, http_port, new_host, own_the_http_port, web_roots,
    working_dns,
};
use crate::runtime_rig::{ServerRig, World};
use crate::stores::{HOUR, TestStore};

const ANSWERED: &str = "answered the ACME HTTP-01 challenge";
const REFUSED_LINK: &str = "the CA refused the replaces link";
const AFTER_THE_FIRST_BACK_OFF: Duration = Duration::from_mins(11);
const MOST_TRIES: usize = 50;
const OVER_HTTP: (&str, &str) = ("Acme:CloudflareApiToken", "");
const BY_LIFETIME: (&str, &str) = ("Acme:UseRenewalInfo", "false");
const FIRST_KEY: &str = "zWNDZM6eQGHWpSRTPal5eIUYFTu7EajVIoguysqZ9wG44nMEtx3MUAsUDkMTQ12W";
const SECOND_KEY: &str = "b10lLJs8l1GPIzsLP0s6pMt8O0XVGnfTaCeROxQM0BIt2XrJMDHJZBM5NuQmQJQH";
const URL_SAFE_KEY: &str = "HjudV5qnbreN-n9WyFSH-t4HXuEx_XFen45zuxY-G1h6fr74V3cUM_dVlwQZBWmc";

fn part_of_the_lifetime(certificate: &StoredCertificate, percent: i32) -> Duration {
    let lifetime = certificate.not_after - certificate.not_before;
    Duration::try_from(lifetime * percent / 100).expect("a certificate ends after it starts")
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

impl PebbleRig<'_> {
    async fn advice_for(&self, certificate: &StoredCertificate) -> RenewalAdvice {
        let state = self.state().await;
        let advice = RenewalAdvice::parse(state.advice_json.as_deref(), &certificate.thumbprint);
        advice.expect("advice for this certificate")
    }

    async fn advise(&self, certificate: &StoredCertificate, starts_in: time::Duration, ends_in: time::Duration) {
        let now = self.store.now();
        let text = |time: OffsetDateTime| time.format(&Rfc3339).expect("a time");
        let window = json!({ "start": text(now + starts_in), "end": text(now + ends_in) });
        self.pebble.advise(certificate, &json!({ "suggestedWindow": window }).to_string()).await;
    }
}

on_both_stores! {
    async fn a_certificate_is_ordered_over_dns_and_stored_with_its_chain(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let certificate = rig.issue(&renewal).await;
        assert_eq!((certificate.name.as_str(), certificate.source.as_str()), ("default", "acme"));
        assert!(certificate.active && !certificate.chain_pem.contains("PRIVATE KEY"));
        assert_eq!(certificate.subjects, [host.as_str()]);
        assert_eq!(dns.record_count(), 0);
        let state = rig.state().await;
        assert_eq!((state.failures, state.next_attempt_at, state.last_error), (0, None, None));

        assert!(!rig.check(&renewal).await);
        assert_eq!(rig.orders(), 1);
    }

    async fn the_account_is_kept_for_the_next_order_after_a_restart(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, dns) = (PebbleRig::new(pebble, &store), working_dns().await);
        let (first, second) = (new_host("mx"), new_host("mail"));
        rig.issue(&rig.over_dns(&dns, rig.settings_for(&[&first], &[]))).await;
        let account = rig.account().await.expect("the account is stored");
        assert!(account.account_url.is_some());

        let certificate = rig.issue(&rig.over_dns(&dns, rig.settings_for(&[&first, &second], &[]))).await;
        assert_eq!(rig.account().await, Some(account));
        assert_eq!(sorted(certificate.subjects), sorted(vec![first, second]));
    }

    async fn a_certificate_is_ordered_over_http_from_the_listener_of_this_server(store) {
        let Some(pebble) = Pebble::find() else { return };
        let _port = own_the_http_port().await;
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (challenges, _served) = rig.listen_on(http_port());
        let renewal = rig.over_http(&challenges, rig.settings_for(&[&host], &[OVER_HTTP, BY_LIFETIME]));
        let first = rig.issue(&renewal).await;
        assert_eq!(first.subjects, [host.as_str()]);
        assert!(rig.count_logged(ANSWERED) > 0, "{:#?}", store.logged());
        assert_eq!(rig.state().await.challenge_state_json, None);
        assert!(!rig.check(&renewal).await);

        store.pass(part_of_the_lifetime(&first, 70));
        let second = rig.issue(&renewal).await;
        assert_eq!(second.id, first.id);
        assert_ne!(second.thumbprint, first.thumbprint);
    }

    async fn any_replica_answers_the_challenge_that_another_one_published(store) {
        let Some(pebble) = Pebble::find() else { return };
        let _port = own_the_http_port().await;
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (_, _reached_by_the_authority) = rig.listen_on(http_port());
        let (challenges, _never_reached) = rig.listen_on(0);
        let renewal = rig.over_http(&challenges, rig.settings_for(&[&host], &[OVER_HTTP]));
        assert_eq!(rig.issue(&renewal).await.subjects, [host.as_str()]);
        assert!(rig.count_logged(ANSWERED) > 0, "{:#?}", store.logged());
    }

    async fn the_window_the_authority_advises_is_stored_and_followed(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let first = rig.issue(&renewal).await;
        assert!(!rig.check(&renewal).await);
        let advice = rig.advice_for(&first).await;
        assert_eq!(advice.error, None);
        assert!(advice.next_check_at > advice.checked_at);
        let window = advice.window.expect("a window");
        assert!(first.not_before - time::Duration::SECOND <= window.start && window.start <= window.end);
        assert!(window.end <= first.not_after + time::Duration::SECOND);
        assert_eq!(window.renew_at, window.start);

        store.pass(part_of_the_lifetime(&first, 40));
        assert!(!rig.check(&renewal).await);
        store.pass(part_of_the_lifetime(&first, 30));
        let second = rig.issue(&renewal).await;
        assert_eq!(second.id, first.id);
        assert_ne!(second.thumbprint, first.thumbprint);
        assert_eq!(rig.orders(), 2);
    }
}

on_sqlite_store! {
    async fn a_wildcard_and_its_domain_are_proven_under_one_name(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, zone, dns) = (PebbleRig::new(pebble, &store), new_host("zone"), working_dns().await);
        let names = [format!("*.{zone}"), zone];
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&names[0], &names[1]], &[]));
        assert_eq!(sorted(rig.issue(&renewal).await.subjects), names);
    }

    async fn a_name_in_another_script_is_certified_in_its_ascii_form(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("bücher"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let certificate = rig.issue(&renewal).await;
        assert!(certificate.subjects[0].starts_with("xn--bcher-"), "{:?}", certificate.subjects);
        assert!(!rig.check(&renewal).await);
    }

    async fn without_advice_a_certificate_is_renewed_when_a_third_of_its_life_is_left(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[BY_LIFETIME]));
        let first = rig.issue(&renewal).await;
        store.pass(part_of_the_lifetime(&first, 60));
        assert!(!rig.check(&renewal).await);
        store.pass(part_of_the_lifetime(&first, 10));
        let second = rig.issue(&renewal).await;
        assert_eq!(second.id, first.id);
        assert_ne!(second.thumbprint, first.thumbprint);
    }

    async fn a_failed_validation_is_recorded_with_its_reason_and_the_next_try_succeeds(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (broken, working) = (broken_dns().await, working_dns().await);
        let settings = rig.settings_for(&[&host], &[]);
        let failing = rig.over_dns(&broken, settings.clone());
        let reason = rig.fail(&failing).await;
        assert!(reason.contains(&format!("Authorization for {host} ended as Invalid: ")), "{reason}");
        assert!(rig.certificates().await.is_empty());
        let account = rig.account().await;
        assert!(account.is_some());

        assert!(!rig.check(&failing).await);
        assert_eq!((rig.orders(), rig.state().await.failures), (1, 1));
        store.pass(AFTER_THE_FIRST_BACK_OFF);
        rig.issue(&rig.over_dns(&working, settings)).await;
        assert_eq!(rig.account().await, account);
        assert_eq!(rig.state().await.failures, 0);
    }

    async fn a_requested_certificate_does_not_wait_for_the_back_off(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (broken, working) = (broken_dns().await, working_dns().await);
        let settings = rig.settings_for(&[&host], &[]);
        rig.fail(&rig.over_dns(&broken, settings.clone())).await;
        let renewal = rig.over_dns(&working, settings);
        assert!(!rig.check(&renewal).await);
        assert!(renewal.request(&owned(&[&host])).await.expect("the order runs"), "{:#?}", store.logged());
        assert_eq!(rig.state().await.status, ISSUED);
    }

    async fn a_name_the_authority_refuses_is_recorded_before_anything_is_published(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, dns) = (PebbleRig::new(pebble, &store), working_dns().await);
        dns.add_zone("blocked-domain.example");
        let reason = rig.fail(&rig.over_dns(&dns, rig.settings_for(&["blocked-domain.example"], &[]))).await;
        assert!(reason.contains("blocked-domain.example"), "{reason}");
        assert!(dns.calls().is_empty() && rig.certificates().await.is_empty());
    }

    async fn a_challenge_nobody_answers_is_explained_with_the_port(store) {
        let Some(pebble) = Pebble::find() else { return };
        let _port = own_the_http_port().await;
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let proxy = TcpListener::bind(("127.0.0.1", http_port())).await.expect("the port is free");
        let answering = tokio::spawn(async move {
            while let Ok((mut stream, _)) = proxy.accept().await {
                let _ = stream.read(&mut [0; 4096]).await;
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
            }
        });
        let (challenges, _never_reached) = rig.listen_on(0);
        let reason = rig.fail(&rig.over_http(&challenges, rig.settings_for(&[&host], &[OVER_HTTP]))).await;
        for part in [host.as_str(), "404", "port 80"] {
            assert!(reason.contains(part), "{part}: {reason}");
        }

        assert_eq!(rig.state().await.challenge_state_json, None);
        answering.abort();
    }

    async fn a_window_in_the_future_counts_more_than_the_lifetime(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let first = rig.issue(&renewal).await;
        rig.advise(&first, time::Duration::hours(108), time::Duration::hours(120)).await;
        for hours in [0, 24, 78] {
            store.pass(hours * HOUR);
            assert!(!rig.check(&renewal).await, "{hours}");
        }

        store.pass(7 * HOUR);
        assert_ne!(rig.issue(&renewal).await.thumbprint, first.thumbprint);
    }

    async fn a_window_in_the_past_renews_a_certificate_that_is_not_brand_new(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let first = rig.issue(&renewal).await;
        rig.advise(&first, time::Duration::hours(-2), time::Duration::hours(-1)).await;
        assert!(!rig.check(&renewal).await);
        store.pass(part_of_the_lifetime(&first, 5).max(24 * HOUR) + HOUR);
        let second = rig.issue(&renewal).await;
        assert_eq!(second.id, first.id);
        assert_ne!(second.thumbprint, first.thumbprint);
    }

    async fn advice_that_cannot_be_read_leaves_the_lifetime_to_decide(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let first = rig.issue(&renewal).await;
        rig.pebble.advise(&first, "this is not json {").await;
        assert!(!rig.check(&renewal).await);
        let advice = rig.advice_for(&first).await;
        assert!(advice.window.is_none() && advice.error.is_some(), "{advice:?}");
        store.pass(part_of_the_lifetime(&first, 70));
        assert_ne!(rig.issue(&renewal).await.thumbprint, first.thumbprint);
    }

    async fn a_replacement_the_authority_refuses_is_ordered_without_the_link(store) {
        let Some(pebble) = Pebble::find() else { return };
        let (rig, host, dns) = (PebbleRig::new(pebble, &store), new_host("mx"), working_dns().await);
        let renewal = rig.over_dns(&dns, rig.settings_for(&[&host], &[]));
        let names = owned(&[&host]);
        let mut replaced = rig.issue(&renewal).await;
        for _ in 0..MOST_TRIES {
            if !has_a_serial_pebble_cannot_find(&replaced) {
                break;
            }

            assert!(renewal.request(&names).await.expect("the order runs"));
            replaced = rig.certificate().await;
        }

        assert!(!has_a_serial_pebble_cannot_find(&replaced));
        let account = rig.account().await.expect("the account is stored");
        let key = PlainSecrets.unprotect(&account.account_key_protected, SecretPurpose::AcmeAccountKey);
        let key = Zeroizing::new(key.expect("the key is readable"));
        let authority = rig.authority();
        let url = account.account_url.expect("the account has a URL");
        let account = authority.restore(url, key).await.expect("the account is known");
        let records = dns.records();
        let is_link_refused = async || {
            let refusals = rig.count_logged(REFUSED_LINK);
            let proof = dns_proof(&records);
            let order = CertificateOrder { names: &names, proof, replaced_chain: Some(&replaced.chain_pem) };
            authority.issue(&account, &order).await.expect("the order succeeds either way");
            rig.count_logged(REFUSED_LINK) > refusals
        };
        assert!(!is_link_refused().await, "{:#?}", store.logged());
        assert!(is_link_refused().await);
    }

    async fn an_account_is_bound_to_an_external_one_when_it_is_registered(store) {
        let Some(pebble) = Pebble::requiring_external_accounts() else { return };
        let _port = own_the_http_port().await;
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (challenges, _served) = rig.listen_on(http_port());
        let with = |values: &[(&str, &str)]| {
            let values = [&[OVER_HTTP, BY_LIFETIME][..], values].concat();
            rig.over_http(&challenges, rig.settings_for(&[&host], &values))
        };
        let reason = rig.fail(&with(&[])).await;
        assert!(reason.contains("Acme:EabKeyId"), "{reason}");
        let refused = [("no-such-key", FIRST_KEY), ("kid-1", SECOND_KEY)];
        for (key_id, key) in refused {
            store.pass(HOUR);
            rig.fail(&with(&[("Acme:EabKeyId", key_id), ("Acme:EabHmacKey", key)])).await;
            assert_eq!(rig.account().await, None, "{key_id}");
        }

        assert_eq!(rig.state().await.failures, 3);
        store.pass(HOUR);
        let first = rig.issue(&with(&[("Acme:EabKeyId", "kid-1"), ("Acme:EabHmacKey", FIRST_KEY)])).await;
        let account = rig.account().await;
        store.pass(part_of_the_lifetime(&first, 70));
        rig.issue(&with(&[])).await;
        assert_eq!(rig.account().await, account);
    }

    async fn an_external_key_in_the_url_safe_alphabet_is_understood(store) {
        let Some(pebble) = Pebble::requiring_external_accounts() else { return };
        let _port = own_the_http_port().await;
        let (rig, host) = (PebbleRig::new(pebble, &store), new_host("mx"));
        let (challenges, _served) = rig.listen_on(http_port());
        let values = [OVER_HTTP, ("Acme:EabKeyId", "kid-3"), ("Acme:EabHmacKey", URL_SAFE_KEY)];
        rig.issue(&rig.over_http(&challenges, rig.settings_for(&[&host], &values))).await;
        assert!(rig.account().await.is_some());
    }
}

struct Swap {
    pebble: Pebble,
    host: String,
}

impl Swap {
    async fn start(&self, store: TestStore) -> ServerRig {
        store.clock.set_wall_clock(OffsetDateTime::now_utc());
        let port = http_port().to_string();
        let settings = [
            ("Hostname", self.host.as_str()),
            ("Tls:CertificatePath", ""),
            ("Tls:KeyPath", ""),
            ("Tls:PollInterval", "00:00:00.050"),
            ("Acme:Enabled", "true"),
            ("Acme:DirectoryUrl", self.pebble.directory_url.as_str()),
            ("Acme:Email", "ops@acme-test.example"),
            ("Acme:Http01BindAddress", "127.0.0.1"),
            ("Acme:Http01ListenPort", port.as_str()),
        ];
        let world = World::new(store).await.with_settings(&settings).with_http_roots(web_roots());
        world.start().await
    }

    async fn connect(&self, rig: &ServerRig) -> Option<SmtpConnection> {
        rig.clock.set_wall_clock(rig.now().max(OffsetDateTime::now_utc()));
        let root = self.pebble.root().await;
        let trust = TrustStore::trusting([&*root]);
        let target = Target::new(rig.listener("submission"), TlsRequirements::verified(&self.host));
        SmtpConnection::connect(target, Arc::new(ClientOptions::default()), &trust, rig.clock.clone()).await.ok()
    }

    async fn until_served(&self, rig: &ServerRig, thumbprint: &str) {
        let is_served = async || {
            let Some(connection) = self.connect(rig).await else {
                return false;
            };
            let peer = connection.tls().peer.as_ref().expect("the certificate of the server");
            let is_expected = peer.certificate.as_ref().is_some_and(|leaf| leaf.sha256 == thumbprint);
            connection.quit().await;
            is_expected
        };
        eventually("the listener serves the new certificate", is_served).await;
    }
}

async fn certificate_of_the_authority(rig: &ServerRig) -> Option<StoredCertificate> {
    let certificates = rig.config.certificates().await.expect("the certificates are readable");
    certificates.into_iter().find(|certificate| certificate.source == "acme")
}

on_sqlite_store! {
    async fn a_new_server_orders_its_certificate_itself_and_swaps_every_renewal_in(store) {
        let Some(pebble) = Pebble::find() else { return };
        let _port = own_the_http_port().await;
        let swap = Swap { pebble, host: new_host("mx") };
        let rig = swap.start(store).await;
        eventually("a certificate is stored", async || certificate_of_the_authority(&rig).await.is_some()).await;
        let first = certificate_of_the_authority(&rig).await.expect("the certificate");
        swap.until_served(&rig, &first.thumbprint).await;
        assert!(!rig.runtime.certificates.is_only_self_signed());

        let acme = rig.runtime.acme.as_ref().expect("certificates are ordered");
        let names = owned(&[&swap.host]);
        assert!(acme.renewal.request(&names).await.expect("the order runs"), "{:#?}", rig.logged());
        let second = certificate_of_the_authority(&rig).await.expect("the certificate");
        assert_eq!(second.id, first.id);
        assert_ne!(second.thumbprint, first.thumbprint);
        swap.until_served(&rig, &second.thumbprint).await;
        rig.shut_down().await;
    }

    async fn a_port_that_is_taken_leaves_the_self_signed_certificate_in_use(store) {
        let Some(pebble) = Pebble::find() else { return };
        let _port = own_the_http_port().await;
        let _occupant = TcpListener::bind(("127.0.0.1", http_port())).await.expect("the port is free");
        let swap = Swap { pebble, host: new_host("mx") };
        let rig = swap.start(store).await;
        let has_failed = async || {
            let renewals = rig.config.acme_renewals().await.expect("the renewals are readable");
            renewals.iter().any(|renewal| renewal.last_error.as_ref().is_some_and(|error| error.contains("in use")))
        };
        eventually("the failure is recorded", has_failed).await;
        assert!(rig.runtime.certificates.is_only_self_signed());
        assert!(swap.connect(&rig).await.is_none());
        let is_loud = |line: &String| line.starts_with("Error ") && line.contains("already in use");
        assert!(rig.logged().iter().any(is_loud), "{:#?}", rig.logged());
        rig.shut_down().await;
    }
}
