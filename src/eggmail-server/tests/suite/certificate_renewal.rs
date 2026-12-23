use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_core::LogLevel;
use eggmail_server::settings::tls::{AcmeChallenge, AcmeSettings};
use eggmail_server::tls::acme::challenge_listener::{ChallengeListener, ChallengeListenerOptions, PATH_PREFIX};
use eggmail_server::tls::acme::failure_category::describe;
use eggmail_server::tls::acme::renewal::{ISSUED, ORDERING};
use eggmail_server::tls::material::CertificateMaterial;
use eggmail_storage::records::{AcmeAccount, AcmeRenewal};
use eggmail_testkit::PlainSecrets;

use crate::acme_rig::{EMAIL, HOST, ZONE, owned};
use crate::fake_cloudflare::{CREATE, TOKEN, ZONES};
use crate::mock_authority::{AskedProof, CertificateMode, Verdict, problem, url_safe};
use crate::renewal_rig::{
    CERTIFICATE_NAME, LEASE_NAME, RenewalRig, challenges_of, problem_asking_to_wait, settings, settings_for,
};
use crate::stores::{DAY, HOUR, MINUTE, TestStore, only};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const WILDCARD: &str = "*.service.example";
const LEASE: Duration = Duration::from_secs(20 * 60);
const SECOND: Duration = Duration::from_secs(1);
const LATER: Duration = Duration::from_secs(70 * 24 * 60 * 60);

fn renewal_row(name: &str, status: &str, store: &TestStore) -> AcmeRenewal {
    AcmeRenewal {
        certificate_name: name.to_owned(),
        status: status.to_owned(),
        last_attempt_at: Some(store.now()),
        next_attempt_at: None,
        failures: 0,
        last_error: None,
        challenge_state_json: None,
        advice_json: None,
    }
}

async fn account(rig: &RenewalRig<'_>) -> Option<AcmeAccount> {
    let stored = rig.store.config.acme_account(&rig.acme.authority.directory_url()).await;
    stored.expect("the accounts are readable")
}

fn fetched_answer(listener: SocketAddr, proof: &AskedProof) -> Verdict {
    let ask = || -> std::io::Result<String> {
        let mut stream = TcpStream::connect(listener)?;
        write!(stream, "GET {PATH_PREFIX}{} HTTP/1.1\r\nHost: {}\r\n\r\n", proof.token, proof.host)?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        Ok(answer)
    };
    match tokio::task::block_in_place(ask) {
        Ok(answer) if proof.kind == "http-01" && answer.ends_with(&proof.key_authorization) => Verdict::Valid,
        answer => Verdict::Refused("unauthorized", format!("{} answered {answer:?}", proof.kind)),
    }
}

on_both_stores! {
    async fn a_certificate_is_issued_and_stored_with_its_chain_and_key(store) {
        let rig = RenewalRig::start(&store).await;
        let (_, certificate) = rig.issued().await;
        assert_eq!((certificate.name.as_str(), certificate.source.as_str()), (CERTIFICATE_NAME, "acme"));
        assert_eq!((certificate.subjects.clone(), certificate.active), (owned(&[HOST]), true));

        let material = CertificateMaterial::of_stored(&certificate, &PlainSecrets).expect("usable");
        assert_eq!((material.chain.len(), material.leaf.sha256()), (2, certificate.thumbprint.clone()));
        material.certified_key().expect("the key belongs to the certificate");

        let state = rig.state().await;
        assert_eq!((state.status.as_str(), state.failures, state.next_attempt_at), (ISSUED, 0, None));
        assert_eq!(rig.acme.cloudflare.record_count(), 0);
        assert!(store.lease_is_free(LEASE_NAME).await);
    }

    async fn an_answer_that_does_not_fit_the_order_is_never_stored_and_the_old_certificate_stays(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, before) = rig.issued().await;
        store.clock.advance(LATER);
        for (attempt, (mode, expected)) in [
            (CertificateMode::WrongNames, "does not cover 'mx.service.example'"),
            (CertificateMode::WrongKey, "no certificate for the key of this order"),
            (CertificateMode::NoLeaf, "no certificate for the key of this order"),
            (CertificateMode::Truncated, "damaged or cut off"),
            (CertificateMode::Garbage, "The CA sent no certificate"),
            (CertificateMode::Empty, "The CA sent no certificate"),
            (CertificateMode::AlreadyExpired, "already expired"),
        ]
        .into_iter()
        .enumerate()
        {
            rig.acme.authority.change(|rules| rules.certificate_mode = mode);
            assert!(!renewal.check_once().await.expect("checked"), "{mode:?}");
            assert_eq!(rig.certificate().await, before, "{mode:?}");
            let state = rig.state().await;
            assert_eq!(state.failures, i64::try_from(attempt).expect("a small number") + 1);
            assert!(state.last_error.as_deref().is_some_and(|error| error.contains(expected)), "{mode:?}: {state:?}");
            assert_eq!(describe(state.last_error.as_deref()), "the CA sent a certificate that does not match the order");
            store.clock.advance(6 * HOUR);
        }
    }

    async fn a_chain_in_the_wrong_order_or_without_its_intermediate_is_stored_leaf_first(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        for (mode, length) in [(CertificateMode::WrongOrder, 2), (CertificateMode::LeafOnly, 1)] {
            rig.acme.authority.change(|rules| rules.certificate_mode = mode);
            assert!(renewal.check_once().await.expect("checked"), "{mode:?}");
            let material = CertificateMaterial::of_stored(&rig.certificate().await, &PlainSecrets).expect("usable");
            assert!(material.leaf.is_for_host(HOST), "{mode:?}");
            assert_eq!(material.chain.len(), length, "{mode:?}");
            store.clock.advance(LATER);
        }
    }

    async fn a_renewed_certificate_replaces_the_row_of_the_old_one(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal_with(|parts| parts.settings = settings_for(&[ZONE, WILDCARD]));
        assert!(renewal.check_once().await.expect("checked"));
        let first = rig.certificate().await;
        assert_eq!(first.subjects, owned(&[ZONE, WILDCARD]));
        assert!(!renewal.check_once().await.expect("checked"));

        store.clock.advance(LATER);
        assert!(renewal.check_once().await.expect("checked"));
        let second = rig.certificate().await;
        assert_eq!((second.id, second.subjects), (first.id, first.subjects));
        assert_ne!(second.thumbprint, first.thumbprint);
        assert!(rig.acme.authority.placed_orders().iter().all(|order| order.replaces.is_none()));
    }

    async fn failures_back_off_up_to_six_hours_and_the_ca_is_not_asked_a_second_early(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        rig.acme.authority.answer("newOrder", 100, Some(problem(500, "serverInternal", "database is down")));
        for (failures, minutes) in (1..).zip([10, 20, 40, 80, 160, 320, 360, 360, 360]) {
            assert!(!renewal.check_once().await.expect("checked"));
            let state = rig.state().await;
            assert_eq!((state.status.as_str(), state.failures), ("failed", failures));
            assert_eq!(state.next_attempt_at, Some(store.now() + minutes * MINUTE));

            let orders = rig.orders();
            store.clock.advance(minutes * MINUTE - SECOND);
            assert!(!renewal.check_once().await.expect("checked"));
            assert_eq!(rig.orders(), orders);
            store.clock.advance(SECOND);
        }
    }

    async fn a_wait_the_ca_asked_for_postpones_the_next_attempt_by_a_day_at_most(store) {
        for (asked, expected) in [(3 * HOUR, 3 * HOUR), (MINUTE, 10 * MINUTE), (5 * DAY, DAY)] {
            let rig = RenewalRig::start(&store).await;
            let refusal = problem_asking_to_wait(429, "rateLimited", "too many certificates", asked.as_secs());
            rig.acme.authority.answer("newOrder", 1, Some(refusal));
            let renewal = rig.renewal();
            assert!(!renewal.check_once().await.expect("checked"));
            assert_eq!(rig.state().await.next_attempt_at, Some(store.now() + expected), "{asked:?}");
            assert_eq!(renewal.next_check_delay().await, expected.min(HOUR), "{asked:?}");

            store.clock.advance(expected);
            assert!(renewal.check_once().await.expect("checked"));
            store.clock.advance(LATER);
        }
    }

    async fn the_longer_of_the_back_off_and_the_wait_of_the_ca_counts(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        rig.acme.authority.fail("newOrder", 500, "serverInternal", "busy");
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.advance(10 * MINUTE);
        let refusal = problem_asking_to_wait(429, "rateLimited", "slow down", 30 * 60);
        rig.acme.authority.answer("newOrder", 1, Some(refusal));
        assert!(!renewal.check_once().await.expect("checked"));
        let state = rig.state().await;
        assert_eq!((state.failures, state.next_attempt_at), (2, Some(store.now() + 30 * MINUTE)));
    }

    async fn the_next_check_comes_when_a_failed_order_is_due_again(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        assert_eq!(renewal.next_check_delay().await, HOUR);
        rig.acme.authority.fail("newOrder", 500, "serverInternal", "try later");
        assert!(!renewal.check_once().await.expect("checked"));
        for (advance, expected) in [
            (Duration::ZERO, 10 * MINUTE),
            (9 * MINUTE + 50 * SECOND, 30 * SECOND),
            (5 * MINUTE, 30 * SECOND),
        ] {
            store.clock.advance(advance);
            assert_eq!(renewal.next_check_delay().await, expected);
        }

        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!(renewal.next_check_delay().await, HOUR);
    }

    async fn a_failed_row_nobody_retries_does_not_wake_the_renewal(store) {
        let rig = RenewalRig::start(&store).await;
        let orphan = AcmeRenewal {
            next_attempt_at: Some(store.now() + MINUTE),
            failures: 9,
            ..renewal_row("acme:gone.example", "failed", &store)
        };
        store.config.upsert_acme_renewal(&orphan).await.expect("saved");
        assert_eq!(rig.renewal().next_check_delay().await, HOUR);

        let own = AcmeRenewal { certificate_name: CERTIFICATE_NAME.to_owned(), ..orphan };
        store.config.upsert_acme_renewal(&own).await.expect("saved");
        assert_eq!(rig.renewal().next_check_delay().await, MINUTE);
    }

    async fn a_request_ignores_the_back_off_and_success_ends_it(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        rig.acme.authority.fail("newOrder", 500, "serverInternal", "busy");
        assert!(!renewal.check_once().await.expect("checked"));
        assert!(renewal.request(&owned(&[HOST])).await.expect("ordered"));
        let state = rig.state().await;
        assert_eq!((state.status.as_str(), state.failures, state.next_attempt_at), (ISSUED, 0, None));
        assert_eq!(rig.certificate().await.name, CERTIFICATE_NAME);
    }

    async fn a_request_for_other_names_gets_a_certificate_of_its_own_that_is_renewed_too(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, configured) = rig.issued().await;
        assert!(renewal.request(&owned(&["Other.service.example."])).await.expect("ordered"));
        assert!(renewal.request(&owned(&["b.service.example", "a.service.example"])).await.expect("ordered"));

        let certificates = store.config.certificates().await.expect("readable");
        let mut names: Vec<_> = certificates.iter().map(|one| one.name.clone()).collect();
        names.sort();
        assert_eq!(names[0], "acme:a.service.example+".to_owned() + &names[0][names[0].len() - 8..]);
        assert_eq!(names[1..], ["acme:other.service.example", CERTIFICATE_NAME]);

        store.clock.advance(LATER);
        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!(rig.orders(), 6);
        let renewed = store.config.certificates().await.expect("readable");
        assert_eq!(renewed.len(), 3);
        assert!(renewed.iter().all(|one| one.not_before > configured.not_before));
    }

    async fn an_account_the_ca_forgot_is_replaced_in_its_row_and_the_order_succeeds(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        let old = account(&rig).await.expect("an account");
        assert_eq!(old.email, EMAIL);
        rig.acme.authority.forget_accounts();
        store.clock.advance(LATER);
        assert!(renewal.check_once().await.expect("checked"));
        let new = account(&rig).await.expect("an account");
        assert_eq!(new.id, old.id);
        assert_ne!(new.account_key_protected, old.account_key_protected);
        assert_eq!(rig.acme.authority.known_accounts(), 1);
        assert!(store.logged().iter().any(|line| line.contains("does not know the stored ACME account")));
    }

    async fn an_account_the_ca_deactivated_is_a_failure_and_no_second_one_is_registered(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        rig.acme.authority.deactivate_accounts();
        store.clock.advance(LATER);
        assert!(!renewal.check_once().await.expect("checked"));
        assert!(rig.error().await.contains("deactivated"));
        assert_eq!(rig.acme.authority.count_with("newAccount", 201), 1);
    }

    async fn external_account_binding_is_sent_with_a_registration_only(store) {
        let rig = RenewalRig::start(&store).await;
        let key = url_safe(&[1, 2, 3, 4, 5, 6, 7, 8]);
        rig.acme.authority.change(|rules| {
            rules.needs_external_account = true;
            rules.external_keys.insert("kid-7".to_owned(), key.clone());
        });
        let bound = settings(&[("Acme:EabKeyId", "kid-7"), ("Acme:EabHmacKey", &key)]);
        let renewal = rig.renewal_with(|parts| parts.settings = bound);
        for expected_registrations in [1, 1, 2] {
            assert!(renewal.check_once().await.expect("checked"));
            assert_eq!(rig.acme.authority.count_with("newAccount", 201), expected_registrations);
            store.clock.advance(LATER);
            if rig.orders() == 2 {
                rig.acme.authority.forget_accounts();
            }
        }
    }

    async fn the_external_account_key_can_come_from_a_file_and_a_missing_file_is_a_failure(store) {
        let rig = RenewalRig::start(&store).await;
        let key = url_safe(b"file secret");
        rig.acme.authority.change(|rules| {
            rules.needs_external_account = true;
            rules.external_keys.insert("kid-2".to_owned(), key.clone());
        });
        let missing = store.directory().join("missing").display().to_string();
        let file = store.write_file("binding-key", format!("  {key}\n")).display().to_string();
        let bound = |file: &str| settings(&[("Acme:EabKeyId", "kid-2"), ("Acme:EabHmacKeyFile", file)]);
        assert!(!rig.renewal_with(|parts| parts.settings = bound(&missing)).check_once().await.expect("checked"));
        assert!(rig.error().await.contains("Acme:EabHmacKeyFile"));

        store.clock.advance(10 * MINUTE);
        assert!(rig.renewal_with(|parts| parts.settings = bound(&file)).check_once().await.expect("checked"));
        assert!(!store.logged().iter().any(|line| line.contains(&key)));
    }

    async fn a_refused_registration_stores_no_account_and_the_next_order_registers_again(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        let refusal = problem_asking_to_wait(429, "rateLimited", "too many registrations", 900);
        rig.acme.authority.answer("newAccount", 1, Some(refusal));
        assert!(!renewal.check_once().await.expect("checked"));
        assert_eq!(account(&rig).await, None);
        assert_eq!(rig.state().await.next_attempt_at, Some(store.now() + 15 * MINUTE));
        store.clock.advance(15 * MINUTE);
        assert!(renewal.check_once().await.expect("checked"));
        assert!(account(&rig).await.is_some());
    }

    async fn a_dns_provider_that_refuses_the_record_ends_the_order_before_the_ca_validates(store) {
        let rig = RenewalRig::start(&store).await;
        rig.acme.cloudflare.fail(CREATE, 1, 403, 9109, "Invalid access token");
        assert!(!rig.renewal().check_once().await.expect("checked"));
        let error = rig.error().await;
        assert!(error.contains("9109: Invalid access token"), "{error}");
        assert_eq!((rig.acme.authority.answered_challenges(), rig.acme.authority.count("finalize")), (0, 0));
    }

    async fn a_ca_that_does_not_see_the_record_fails_the_order_and_the_record_is_removed(store) {
        let rig = RenewalRig::start(&store).await;
        let detail = "DNS problem: NXDOMAIN looking up TXT for _acme-challenge.mx.service.example";
        rig.acme.authority.validate_with(|_| Verdict::Refused("dns", detail.to_owned()));
        assert!(!rig.renewal().check_once().await.expect("checked"));
        let error = rig.error().await;
        assert!(error.contains("NXDOMAIN"), "{error}");
        assert_eq!(describe(Some(&error)), "the CA could not validate the challenge");
        assert_eq!(rig.acme.cloudflare.record_count(), 0);
    }

    async fn the_dns_token_is_in_no_row_and_no_log_line(store) {
        let rig = RenewalRig::start(&store).await;
        rig.acme.cloudflare.fail(ZONES, 3, 403, 9109, "Invalid access token");
        assert!(!rig.renewal().check_once().await.expect("checked"));
        let error = rig.error().await;
        assert!(error.contains("9109: Invalid access token") && !error.contains(TOKEN), "{error}");
        assert!(!store.logged().iter().any(|line| line.contains(TOKEN)));
        let category = "the DNS provider (Cloudflare) could not publish or remove the challenge record";
        assert_eq!(describe(Some(&error)), category);
    }

    async fn the_challenge_is_dns_with_a_dns_provider_unless_told_otherwise(store) {
        for (challenge, has_provider, expected) in [
            (AcmeChallenge::Auto, false, "http-01"),
            (AcmeChallenge::Auto, true, "dns-01"),
            (AcmeChallenge::Http01, true, "http-01"),
            (AcmeChallenge::Http01, false, "http-01"),
            (AcmeChallenge::Dns01, true, "dns-01"),
        ] {
            let rig = RenewalRig::start(&store).await;
            let kinds = Arc::new(Mutex::new(Vec::new()));
            let asked = Arc::clone(&kinds);
            rig.acme.authority.validate_with(move |proof| {
                asked.lock().expect("unshared").push(proof.kind);
                Verdict::Valid
            });
            let http = challenges_of(&store);
            let options = ChallengeListenerOptions::new(LOOPBACK, 0);
            let listener = ChallengeListener::new(Arc::clone(&http), Arc::clone(&store.log) as _, options);
            let _socket = listener.bind().expect("a free port");
            let renewal = rig.renewal_with(|parts| {
                parts.http = Some(http);
                parts.settings.challenge = challenge;
                parts.dns = parts.dns.take().filter(|_| has_provider);
            });
            assert!(renewal.check_once().await.expect("checked"), "{challenge:?} {has_provider}");
            assert_eq!(*kinds.lock().expect("unshared"), [expected], "{challenge:?} {has_provider}");
            store.clock.advance(LATER);
        }
    }

    async fn an_http_order_is_proven_by_the_listener_of_this_server(store) {
        let rig = RenewalRig::start(&store).await;
        let http = challenges_of(&store);
        let options = ChallengeListenerOptions::new(LOOPBACK, 0);
        let listener = ChallengeListener::new(Arc::clone(&http), Arc::clone(&store.log) as _, options);
        let socket = listener.bind().expect("a free port");
        let address = socket.local_addr().expect("an address");
        let serving = tokio::spawn(listener.serve(socket));
        rig.acme.authority.validate_with(move |proof| fetched_answer(address, proof));
        let renewal = rig.renewal_with(|parts| (parts.dns, parts.http) = (None, Some(http)));
        assert!(renewal.check_once().await.expect("checked"), "{:?}", rig.state().await);
        assert_eq!(rig.state().await.challenge_state_json, None);
        serving.abort();
    }

    async fn an_order_that_cannot_be_proven_fails_without_asking_the_ca(store) {
        for (names, challenge, expected) in [
            (vec![HOST], AcmeChallenge::Dns01, vec!["Acme:CloudflareApiToken"]),
            (vec![HOST], AcmeChallenge::Http01, vec!["HTTP-01 is not available"]),
            (vec![WILDCARD, ZONE], AcmeChallenge::Auto, vec![WILDCARD, "wildcard", "DNS-01", "Acme:CloudflareApiToken"]),
            (vec![WILDCARD, ZONE], AcmeChallenge::Http01, vec![WILDCARD, "wildcard", "Acme:CloudflareApiToken"]),
        ] {
            let rig = RenewalRig::start(&store).await;
            let renewal = rig.renewal_with(|parts| {
                parts.dns = None;
                parts.settings = AcmeSettings { challenge, ..settings_for(&names) };
            });
            assert!(!renewal.check_once().await.expect("checked"));
            let error = rig.error().await;
            assert!(expected.iter().all(|part| error.contains(part)), "{names:?} {challenge:?}: {error}");
            assert!(rig.acme.authority.calls().is_empty());
            store.clock.advance(DAY);
        }
    }

    async fn an_http_order_waits_for_its_listener_and_never_reaches_the_ca_before(store) {
        let rig = RenewalRig::start(&store).await;
        rig.acme.authority.validate_with(|_| Verdict::Valid);
        let occupant = std::net::TcpListener::bind((LOOPBACK, 0)).expect("a free port");
        let port = occupant.local_addr().expect("an address").port();
        let http = challenges_of(&store);
        let options = ChallengeListenerOptions::new(LOOPBACK, port);
        let listener = ChallengeListener::new(Arc::clone(&http), Arc::clone(&store.log) as _, options);
        listener.bind().expect_err("the port is taken");

        let renewal = rig.renewal_with(|parts| (parts.dns, parts.http) = (None, Some(http)));
        assert!(!renewal.check_once().await.expect("checked"));
        let (state, error) = (rig.state().await, rig.error().await);
        assert_eq!((state.failures, state.next_attempt_at), (1, Some(store.now() + 5 * MINUTE)));
        assert_eq!(describe(Some(&error)), "the port for the HTTP-01 challenge could not be bound");
        assert!(rig.acme.authority.calls().is_empty());
        assert!(only(store.log.at(LogLevel::Error)).message.contains("not started (attempt 1)"));

        drop(occupant);
        let _socket = listener.bind().expect("the port is free");
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.advance(5 * MINUTE);
        assert!(renewal.check_once().await.expect("checked"));
    }

    async fn names_in_other_scripts_are_ordered_and_stored_in_ascii(store) {
        let rig = RenewalRig::start(&store).await;
        let first = settings_for(&["Mail.Bücher.Service.Example.", "mail.bücher.service.example", "müller.service.example"]);
        assert!(rig.renewal_with(|parts| parts.settings = first).check_once().await.expect("checked"));
        let expected = owned(&["mail.xn--bcher-kva.service.example", "xn--mller-kva.service.example"]);
        assert_eq!(only(rig.acme.authority.placed_orders()).names, expected);
        assert_eq!(rig.certificate().await.subjects, expected);

        let same = settings_for(&["müller.service.example", "mail.bücher.service.example"]);
        assert!(!rig.renewal_with(|parts| parts.settings = same).check_once().await.expect("checked"));
        assert_eq!(rig.orders(), 1);
    }

    async fn two_replicas_racing_for_a_renewal_place_one_order(store) {
        let (first, second) = (RenewalRig::start(&store).await, RenewalRig::start(&store).await);
        let mut held = first.acme.authority.hold_validation();
        let (ordering, other) = (first.renewal(), second.renewal());
        let race = async {
            held.is_reached().await;
            assert!(!other.check_once().await.expect("checked"));
            assert!(store.logged().iter().any(|line| line.contains("another replica is renewing 'default'")));
            held.release();
        };
        let (issued, ()) = tokio::join!(ordering.check_once(), race);
        assert!(issued.expect("checked"));
        assert!(!other.check_once().await.expect("checked"));
        assert_eq!((first.orders(), second.orders()), (1, 0));
        first.certificate().await;
    }

    async fn a_replica_that_died_is_taken_over_exactly_when_its_lease_ends(store) {
        let rig = RenewalRig::start(&store).await;
        let lease = store.config.acquire_lease(LEASE_NAME, "dead-replica", LEASE, store.now()).await;
        assert!(lease.expect("the lease table is readable").is_some());
        let ordering = renewal_row(CERTIFICATE_NAME, ORDERING, &store);
        store.config.upsert_acme_renewal(&ordering).await.expect("saved");
        let survivor = rig.renewal();
        store.clock.advance(LEASE - SECOND);
        assert!(!survivor.check_once().await.expect("checked"));
        assert_eq!(rig.orders(), 0);
        store.clock.advance(SECOND);
        assert!(survivor.check_once().await.expect("checked"));
        assert_eq!(rig.state().await.status, ISSUED);
    }

    async fn a_slow_replica_that_lost_its_lease_changes_nothing(store) {
        for (mode, message) in [
            (CertificateMode::Normal, "the certificate of this order is discarded"),
            (CertificateMode::Empty, "nothing is recorded"),
        ] {
            let (slow, other) = (RenewalRig::start(&store).await, RenewalRig::start(&store).await);
            slow.acme.authority.change(|rules| rules.certificate_mode = mode);
            let mut held = slow.acme.authority.hold_validation();
            let (ordering, taking_over) = (slow.renewal(), other.renewal());
            let race = async {
                held.is_reached().await;
                store.clock.advance(LEASE + SECOND);
                assert!(taking_over.check_once().await.expect("checked"));
                held.release();
                (other.certificate().await, other.state().await)
            };
            let (issued, (certificate, state)) = tokio::join!(ordering.check_once(), race);
            assert!(!issued.expect("checked"), "{mode:?}");
            assert_eq!(other.certificate().await, certificate, "{mode:?}");
            assert_eq!(other.state().await, state, "{mode:?}");
            assert_eq!((state.status.as_str(), state.last_error), (ISSUED, None));
            let warnings = store.log.at(LogLevel::Warning);
            assert!(warnings.iter().any(|warning| warning.message.contains(message)), "{warnings:?}");
            store.clock.advance(LATER);
        }

        assert!(store.log.at(LogLevel::Error).is_empty());
    }

    async fn a_restarted_server_keeps_the_account_and_the_back_off(store) {
        let rig = RenewalRig::start(&store).await;
        rig.acme.cloudflare.fail(CREATE, 1, 403, 9109, "Invalid access token");
        assert!(!rig.renewal().check_once().await.expect("checked"));
        let restarted = rig.renewal();
        assert!(!restarted.check_once().await.expect("checked"));
        assert_eq!(rig.orders(), 1);
        store.clock.advance(10 * MINUTE);
        assert!(restarted.check_once().await.expect("checked"));
        assert_eq!(rig.acme.authority.count_with("newAccount", 201), 1);
    }

    async fn by_its_lifetime_a_certificate_is_due_when_a_third_is_left(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal_with(|parts| parts.settings.uses_renewal_info = false);
        assert!(renewal.check_once().await.expect("checked"));
        rig.advise(-time::Duration::HOUR, time::Duration::ZERO);
        let certificate = rig.certificate().await;
        let due = certificate.not_after - (certificate.not_after - certificate.not_before) / 3;
        store.clock.set_wall_clock(due - SECOND);
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.set_wall_clock(due + SECOND);
        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!((rig.orders(), rig.questions()), (2, 0));
    }

    async fn the_time_drawn_from_the_cas_window_is_due_one_check_interval_before_it(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, first) = rig.issued().await;
        rig.advise(time::Duration::days(30), time::Duration::days(31));
        let start = store.now() + 30 * DAY;
        store.clock.advance(DAY);
        assert!(!renewal.check_once().await.expect("checked"));
        let state = rig.state().await;
        assert!(state.advice_json.is_some_and(|advice| advice.contains(&first.thumbprint)));
        store.clock.set_wall_clock(start - HOUR - SECOND);
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.set_wall_clock(start - HOUR);
        assert!(renewal.check_once().await.expect("checked"));
        assert_ne!(rig.certificate().await.thumbprint, first.thumbprint);
        assert_eq!(rig.state().await.advice_json, None);
        let replaced: Vec<_> = rig.acme.authority.placed_orders().iter().map(|one| one.replaces.is_some()).collect();
        assert_eq!(replaced, [false, true]);
    }

    async fn a_ca_that_always_says_renew_now_causes_one_order_per_minimum_age(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, first) = rig.issued().await;
        rig.advise(-time::Duration::days(2), -time::Duration::days(1));
        let due = first.not_before + (first.not_after - first.not_before) / 20;
        store.clock.set_wall_clock(due - SECOND);
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.set_wall_clock(due);
        assert!(renewal.check_once().await.expect("checked"));
        for _ in 0..4 * 24 {
            store.clock.advance(HOUR);
            assert!(!renewal.check_once().await.expect("checked"));
        }

        assert_eq!(rig.orders(), 2);
        store.clock.advance(DAY);
        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!(rig.orders(), 3);
    }

    async fn a_window_after_the_expiry_is_followed_until_a_sixth_is_left(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, first) = rig.issued().await;
        rig.advise(time::Duration::days(100), time::Duration::days(110));
        let due = first.not_after - (first.not_after - first.not_before) / 6;
        store.clock.set_wall_clock(due - SECOND);
        assert!(!renewal.check_once().await.expect("checked"));
        store.clock.set_wall_clock(due + SECOND);
        assert!(renewal.check_once().await.expect("checked"));
    }

    async fn the_ca_is_asked_again_only_when_its_wait_has_passed(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        rig.advise(time::Duration::days(20), time::Duration::days(30));
        for (wait, questions) in [(Duration::ZERO, 1), (5 * HOUR, 1), (HOUR, 2), (HOUR, 2), (5 * HOUR, 3)] {
            store.clock.advance(wait);
            assert!(!renewal.check_once().await.expect("checked"));
            assert_eq!(rig.questions(), questions, "{wait:?}");
        }

        store.clock.advance(5 * DAY);
        rig.advise(-time::Duration::HOUR, time::Duration::ZERO);
        assert!(renewal.check_once().await.expect("checked"));
    }

    async fn a_ca_without_renewal_information_is_looked_at_again_after_a_day(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        let looks = || rig.acme.authority.count("directory");
        let issued = looks();
        for (wait, expected) in [(Duration::ZERO, 1), (23 * HOUR, 1), (HOUR, 2)] {
            store.clock.advance(wait);
            assert!(!renewal.check_once().await.expect("checked"));
            assert_eq!(looks() - issued, expected, "{wait:?}");
        }

        assert_eq!(rig.questions(), 0);
        store.clock.advance(60 * DAY);
        assert!(renewal.check_once().await.expect("checked"));
    }

    async fn an_unanswered_question_leaves_the_lifetime_rule_and_waits_as_asked(store) {
        for (status, kind, asked, expected) in [
            (429, "rateLimited", Some(20 * HOUR), 20 * HOUR),
            (429, "rateLimited", Some(10 * DAY), DAY),
            (503, "serverInternal", None, 5 * MINUTE),
            (500, "serverInternal", Some(4 * HOUR), 4 * HOUR),
            (404, "malformed", None, 6 * HOUR),
            (404, "malformed", Some(2 * HOUR), 6 * HOUR),
        ] {
            let rig = RenewalRig::start(&store).await;
            let (renewal, _) = rig.issued().await;
            rig.acme.authority.change(|rules| rules.offers_renewal_info = true);
            let answer = match asked {
                Some(wait) => problem_asking_to_wait(status, kind, "scripted", wait.as_secs()),
                None => problem(status, kind, "scripted"),
            };
            rig.acme.authority.answer("renewalInfo", 100, Some(answer));
            for (wait, questions) in [(Duration::ZERO, 1), (expected - SECOND, 1), (SECOND, 2)] {
                store.clock.advance(wait);
                assert!(!renewal.check_once().await.expect("checked"));
                assert_eq!(rig.questions(), questions, "{status} {asked:?} {wait:?}");
            }

            let reason = format!("HTTP status {status}");
            assert!(rig.state().await.advice_json.is_some_and(|advice| advice.contains(&reason)));
            store.clock.advance(61 * DAY);
            assert!(renewal.check_once().await.expect("checked"));
            store.clock.advance(LATER);
        }
    }

    async fn a_failed_renewal_keeps_the_advice_and_waits_although_the_ca_says_now(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        store.clock.advance(5 * DAY);
        rig.advise(-2 * time::Duration::HOUR, -time::Duration::HOUR);
        rig.acme.authority.answer("newOrder", 2, Some(problem(500, "serverInternal", "busy")));
        assert!(!renewal.check_once().await.expect("checked"));
        let state = rig.state().await;
        assert_eq!((state.status.as_str(), state.failures), ("failed", 1));
        assert!(state.advice_json.is_some_and(|advice| advice.contains("renewAt")));
        let orders = rig.orders();
        assert!(!renewal.check_once().await.expect("checked"));
        assert_eq!(rig.orders(), orders);

        store.clock.advance(10 * MINUTE);
        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!(rig.state().await.advice_json, None);
    }

    async fn other_names_are_ordered_at_once_and_replace_a_certificate_that_shares_one(store) {
        let rig = RenewalRig::start(&store).await;
        rig.acme.authority.change(|rules| rules.offers_renewal_info = true);
        let (_, first) = rig.issued().await;
        for (names, is_replacement) in [(vec![HOST, "other.service.example"], true), (vec!["new.service.example"], false)] {
            let renewal = rig.renewal_with(|parts| parts.settings = settings_for(&names));
            assert!(renewal.check_once().await.expect("checked"));
            let placed = rig.acme.authority.placed_orders();
            assert_eq!(placed.last().map(|order| order.replaces.is_some()), Some(is_replacement), "{names:?}");
            let certificate = rig.certificate().await;
            assert_eq!((certificate.id, certificate.subjects), (first.id, owned(&names)));
        }

        assert_eq!(rig.questions(), 0);
    }

    async fn a_back_off_another_replica_recorded_during_the_question_is_kept_and_honoured(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, _) = rig.issued().await;
        store.clock.advance(LATER);
        rig.acme.authority.change(|rules| rules.offers_renewal_info = true);
        rig.acme.authority.answer("renewalInfo", 1, None);
        let recorded = AcmeRenewal {
            next_attempt_at: Some(store.now() + HOUR),
            failures: 2,
            last_error: Some("dns timeout".to_owned()),
            ..renewal_row(CERTIFICATE_NAME, "failed", &store)
        };
        let meanwhile = async {
            while rig.questions() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            store.config.upsert_acme_renewal(&recorded).await.expect("saved");
        };
        let (issued, ()) = tokio::join!(renewal.check_once(), meanwhile);
        assert!(!issued.expect("checked"));
        assert_eq!(rig.orders(), 1);
        let state = rig.state().await;
        assert!(state.advice_json.is_some());
        assert_eq!(AcmeRenewal { advice_json: None, ..state }, recorded);
    }

    async fn while_acme_is_off_nothing_is_ordered_and_a_request_says_so(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal_with(|parts| parts.settings.enabled = false);
        assert!(!renewal.check_once().await.expect("checked"));
        let error = renewal.request(&owned(&[HOST])).await.expect_err("refused");
        assert_eq!(error.to_string(), "ACME is not enabled on this server (Acme:Enabled).");
        assert!(rig.acme.authority.calls().is_empty());
    }
}

fn change_schema(store: &TestStore, sql: &str) {
    let file = store.options.sqlite.data_directory.join("config.db");
    let connection = rusqlite::Connection::open(file).expect("the database opens");
    connection.execute_batch(sql).expect("the change is applied");
}

on_sqlite_store! {
    async fn a_store_that_fails_after_the_ca_issued_is_a_recorded_failure(store) {
        let rig = RenewalRig::start(&store).await;
        let renewal = rig.renewal();
        change_schema(
            &store,
            "CREATE TRIGGER refuse_certificates BEFORE INSERT ON certificate \
             BEGIN SELECT RAISE(ABORT, 'the database is unavailable'); END",
        );
        assert!(!renewal.check_once().await.expect("checked"));
        assert!(store.config.certificates().await.expect("readable").is_empty());
        assert_eq!(rig.acme.authority.count("finalize"), 1);
        let error = rig.error().await;
        assert!(error.contains("the database is unavailable"), "{error}");

        change_schema(&store, "DROP TRIGGER refuse_certificates");
        store.clock.advance(10 * MINUTE);
        assert!(renewal.check_once().await.expect("checked"));
        assert_eq!(rig.acme.authority.count("finalize"), 2);
        rig.certificate().await;
    }

    async fn advice_that_cannot_be_saved_still_decides(store) {
        let rig = RenewalRig::start(&store).await;
        let (renewal, first) = rig.issued().await;
        store.clock.advance(5 * DAY);
        rig.advise(-2 * time::Duration::HOUR, -time::Duration::HOUR);
        let refuse = "ON acme_renewal WHEN NEW.advice_json IS NOT NULL \
                      BEGIN SELECT RAISE(ABORT, 'the database is unavailable'); END;";
        change_schema(
            &store,
            &format!(
                "CREATE TRIGGER refuse_new_advice BEFORE INSERT {refuse} \
                 CREATE TRIGGER refuse_advice BEFORE UPDATE {refuse}"
            ),
        );
        assert!(renewal.check_once().await.expect("checked"));
        assert_ne!(rig.certificate().await.thumbprint, first.thumbprint);
        let warnings = store.log.at(LogLevel::Warning);
        assert!(warnings.iter().any(|one| one.message.contains("could not be saved")), "{warnings:?}");
    }
}
