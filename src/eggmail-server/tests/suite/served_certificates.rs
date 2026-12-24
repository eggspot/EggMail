use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::LogLevel;
use eggmail_observability::metric_catalog::{MetricCatalog, Number, Readings};
use eggmail_server::tls::material::{CertificateFiles, pem_of};
use eggmail_server::tls::self_signed;
use eggmail_server::tls::served_certificates::{CertificateOptions, ServedCertificates};
use eggmail_storage::records::StoredCertificate;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_testkit::PlainSecrets;

use crate::certificate_samples::{archive_of, certificate_for, key_pem, stored};
use crate::stores::{DAY, MINUTE, TestStore, together};

const HOST: &str = "mx.swap.example";
const LEASE_NAME: &str = "self-signed-certificate";

fn served_with(store: &TestStore, change: impl FnOnce(&mut CertificateOptions)) -> Arc<ServedCertificates> {
    let mut options =
        CertificateOptions { host_name: HOST.to_owned(), follows_host_name: true, files: None, poll_interval: MINUTE };
    change(&mut options);
    let (clock, log) = (Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _);
    Arc::new(ServedCertificates::new(store.config.clone(), Arc::new(PlainSecrets), clock, log, options))
}

fn served(store: &TestStore) -> Arc<ServedCertificates> {
    served_with(store, |_| {})
}

fn row(store: &TestStore, lifetime: Duration) -> StoredCertificate {
    let now = store.now();
    stored("default", &[HOST], &certificate_for(&[HOST], now, lifetime), now)
}

async fn save(config: &ConfigStore, certificate: &StoredCertificate) {
    config.upsert_certificate(certificate).await.expect("saved");
}

async fn save_self_signed(store: &TestStore) {
    let created = self_signed::create(HOST, &PlainSecrets, store.now()).expect("created");
    save(&store.config, &created).await;
}

fn thumbprint(served: &ServedCertificates, name: &str) -> String {
    served.select(Some(name)).expect("a certificate").leaf.sha256()
}

async fn active(store: &TestStore) -> Vec<StoredCertificate> {
    let certificates = store.config.certificates().await.expect("readable");
    certificates.into_iter().filter(|one| one.active).collect()
}

on_both_stores! {
    async fn a_renewed_certificate_is_served_after_the_next_look_and_not_before(store) {
        let first = row(&store, 90 * DAY);
        save(&store.config, &first).await;
        let served = served(&store);
        served.start().await.expect("started");
        assert_eq!(thumbprint(&served, HOST), first.thumbprint);

        let second = StoredCertificate { id: first.id, ..row(&store, 90 * DAY) };
        save(&store.config, &second).await;
        assert_eq!(thumbprint(&served, HOST), first.thumbprint);
        served.reload_if_changed().await.expect("reloaded");
        assert_eq!(thumbprint(&served, HOST), second.thumbprint);
        assert_eq!(served.all().len(), 1);

        let before = served.all();
        served.reload_if_changed().await.expect("nothing to load");
        assert!(Arc::ptr_eq(&before, &served.all()));
    }

    async fn readers_during_many_swaps_only_see_a_certificate_that_was_stored(store) {
        let first = row(&store, 90 * DAY);
        let second = StoredCertificate { id: first.id, ..row(&store, 80 * DAY) };
        save(&store.config, &first).await;
        let served = served(&store);
        served.start().await.expect("started");
        let allowed = [first.thumbprint.clone(), second.thumbprint.clone()];
        let (is_done, reads) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let (served, allowed) = (Arc::clone(&served), allowed.clone());
                let (is_done, reads) = (Arc::clone(&is_done), Arc::clone(&reads));
                tokio::spawn(async move {
                    while !is_done.load(Ordering::Relaxed) {
                        assert!(allowed.contains(&thumbprint(&served, HOST)));
                        reads.fetch_add(1, Ordering::Relaxed);
                        tokio::task::yield_now().await;
                    }
                })
            })
            .collect();
        for swap in 0..24 {
            save(&store.config, if swap % 2 == 0 { &second } else { &first }).await;
            served.reload_if_changed().await.expect("reloaded");
        }

        is_done.store(true, Ordering::Relaxed);
        for reader in readers {
            reader.await.expect("only stored certificates were seen");
        }

        assert!(reads.load(Ordering::Relaxed) > 0);
        assert_eq!(thumbprint(&served, HOST), first.thumbprint);
    }

    async fn a_damaged_replacement_leaves_the_working_certificate_in_service(store) {
        let good = row(&store, 90 * DAY);
        save_self_signed(&store).await;
        save(&store.config, &good).await;
        let served = served(&store);
        served.start().await.expect("started");
        let half = good.chain_pem[..good.chain_pem.len() / 2].to_owned();
        let other_key = row(&store, 90 * DAY).chain_pem;
        for damaged in ["not a certificate".to_owned(), String::new(), half, other_key] {
            save(&store.config, &StoredCertificate { chain_pem: damaged.clone(), ..good.clone() }).await;
            served.reload_if_changed().await.expect("reloaded");
            assert_eq!(thumbprint(&served, HOST), good.thumbprint, "{damaged}");
        }

        let expected = "certificate 'default' is unusable and was skipped; the certificate of that name loaded before \
                        stays in use";
        let errors = store.log.at(LogLevel::Error);
        assert!(errors.len() == 4 && errors.iter().all(|entry| entry.message == expected), "{errors:?}");
    }

    async fn a_certificate_kept_after_damage_is_dropped_once_it_expired(store) {
        let good = row(&store, 10 * DAY);
        save_self_signed(&store).await;
        save(&store.config, &good).await;
        let served = served(&store);
        served.start().await.expect("started");
        store.clock.advance(11 * DAY);
        save(&store.config, &StoredCertificate { chain_pem: "damaged".to_owned(), ..good }).await;
        served.reload_if_changed().await.expect("reloaded");
        assert!(served.is_only_self_signed());
    }

    async fn when_nothing_usable_is_left_the_previous_set_stays(store) {
        let good = row(&store, 90 * DAY);
        save(&store.config, &good).await;
        let served = served(&store);
        served.start().await.expect("started");
        save(&store.config, &StoredCertificate { chain_pem: "damaged".to_owned(), ..good.clone() }).await;
        served.reload_if_changed().await.expect("reloaded");
        assert_eq!(thumbprint(&served, HOST), good.thumbprint);

        store.clock.advance(100 * DAY);
        let expired = certificate_for(&[HOST], store.now() - 3 * DAY, 2 * DAY);
        let expired = StoredCertificate { id: good.id, ..stored("default", &[HOST], &expired, store.now()) };
        save(&store.config, &expired).await;
        served.reload_if_changed().await.expect("reloaded");
        assert_eq!(thumbprint(&served, HOST), good.thumbprint);
        let logged = store.logged();
        for part in ["not serving it", "reload produced no usable certificate; keeping the previous set"] {
            assert!(logged.iter().any(|line| line.contains(part)), "{part} is not in {logged:?}");
        }
    }

    async fn a_store_that_is_down_leaves_the_loaded_certificates_in_service(store) {
        let good = row(&store, 90 * DAY);
        save(&store.config, &good).await;
        let served = served(&store);
        served.start().await.expect("started");
        store.storage.close().await;
        assert!(served.reload_if_changed().await.is_err());
        assert!(served.reload().await.is_err());
        assert_eq!(thumbprint(&served, HOST), good.thumbprint);
    }

    async fn a_first_start_creates_one_self_signed_certificate_and_later_starts_keep_it(store) {
        let first = served(&store);
        first.start().await.expect("started");
        assert!(first.is_only_self_signed());
        let warnings = store.log.at(LogLevel::Warning);
        assert!(warnings.iter().any(|entry| entry.message.contains("SELF-SIGNED certificate for mx.swap.example")));
        let created = active(&store).await;
        assert_eq!(created.len(), 1);
        assert!(store.lease_is_free(LEASE_NAME).await);

        served(&store).start().await.expect("started");
        assert_eq!(active(&store).await, created);
    }

    async fn replicas_that_start_together_serve_the_same_self_signed_certificate(store) {
        let replicas: Vec<_> = (0..4).map(|_| served(&store)).collect();
        for started in together(replicas.iter().map(|replica| replica.start())).await {
            started.expect("started");
        }

        let created = active(&store).await;
        assert_eq!(created.len(), 1);
        assert!(replicas.iter().all(|replica| thumbprint(replica, HOST) == created[0].thumbprint));
    }

    async fn a_self_signed_certificate_is_replaced_before_it_ends_and_when_the_host_name_changes(store) {
        served(&store).start().await.expect("started");
        let first = active(&store).await;
        store.clock.advance(334 * DAY);
        served(&store).start().await.expect("started");
        assert_eq!(active(&store).await, first);
        store.clock.advance(2 * DAY);
        served(&store).start().await.expect("started");
        let second = active(&store).await;
        assert_eq!(second.len(), 1);
        assert_ne!(second[0].thumbprint, first[0].thumbprint);

        let renamed = |follows: bool| {
            served_with(&store, |options| {
                options.host_name = "new.example".to_owned();
                options.follows_host_name = follows;
            })
        };
        renamed(false).start().await.expect("started");
        assert_eq!(active(&store).await, second);
        renamed(true).start().await.expect("started");
        let third = active(&store).await;
        assert_eq!((third.len(), third[0].subjects[0].as_str()), (1, "new.example"));
    }

    async fn no_self_signed_certificate_is_made_while_a_real_one_is_served(store) {
        save(&store.config, &row(&store, 90 * DAY)).await;
        let served = served(&store);
        served.start().await.expect("started");
        assert!(!served.is_only_self_signed());
        assert_eq!(active(&store).await.len(), 1);
        let warnings = store.log.at(LogLevel::Warning);
        assert!(warnings.iter().all(|warning| warning.source != "tls"), "{warnings:?}");
    }
}

on_sqlite_store! {
    async fn certificate_files_come_first_and_follow_changes_on_disk(store) {
        let stored_row = row(&store, 90 * DAY);
        save(&store.config, &stored_row).await;
        let from_file = certificate_for(&[HOST], store.now(), 30 * DAY);
        let certificate = store.write_file("server.pem", pem_of(&from_file.encoded));
        let key = store.write_file("server.key", key_pem(&from_file));
        let files = CertificateFiles { certificate, key: Some(key), password: None };
        let served = served_with(&store, |options| options.files = Some(files));
        served.start().await.expect("started");
        let first = served.all()[0].leaf.sha256();
        assert_eq!((served.all().len(), served.all()[0].source.as_str()), (2, "file"));
        assert_eq!(thumbprint(&served, HOST), first);

        store.write_file("server.key", "a damaged key");
        served.reload_if_changed().await.expect("reloaded");
        assert_eq!(thumbprint(&served, HOST), first);
        let errors = store.log.at(LogLevel::Error);
        assert!(errors[0].message.contains("override files could not be loaded; keeping the previous"));

        let replacement = certificate_for(&[HOST], store.now(), 60 * DAY);
        store.write_file("server.pem", pem_of(&replacement.encoded));
        store.write_file("server.key", key_pem(&replacement) + "\n");
        served.reload_if_changed().await.expect("reloaded");
        assert_ne!(thumbprint(&served, HOST), first);
        assert_ne!(thumbprint(&served, HOST), stored_row.thumbprint);
    }

    async fn an_archive_with_a_password_file_can_be_the_certificate(store) {
        let from_file = certificate_for(&[HOST], store.now(), 30 * DAY);
        let archive = archive_of(&[&from_file.encoded], &from_file.key, "secret");
        let files = CertificateFiles {
            certificate: store.write_file("server.pfx", archive),
            key: None,
            password: Some(store.write_file("password", "secret\n")),
        };
        let served = served_with(&store, |options| options.files = Some(files));
        served.start().await.expect("started");
        assert_eq!((served.all().len(), served.all()[0].source.as_str()), (1, "file"));
    }

    async fn the_asked_name_chooses_the_certificate(store) {
        for (name, hosts) in [
            ("default", &[HOST][..]),
            ("wildcard", &["*.many.example"]),
            ("exact", &["one.many.example", "other.example"]),
        ] {
            let issued = certificate_for(hosts, store.now(), 90 * DAY);
            save(&store.config, &stored(name, hosts, &issued, store.now())).await;
        }

        let served = served(&store);
        served.start().await.expect("started");
        for (asked, expected) in [
            (Some(HOST), "default"),
            (Some("ONE.many.example"), "exact"),
            (Some("two.many.example"), "wildcard"),
            (Some("a.b.many.example"), "default"),
            (Some("other.example"), "exact"),
            (Some("unknown.example"), "default"),
            (None, "default"),
        ] {
            assert_eq!(served.select(asked).expect("a certificate").name, expected, "{asked:?}");
        }
    }

    async fn without_any_certificate_nothing_is_selected(store) {
        let served = served(&store);
        assert!(served.select(Some(HOST)).is_none());
        assert!(!served.is_only_self_signed());
    }

    async fn the_metrics_count_the_certificates_and_the_time_they_have_left(store) {
        save(&store.config, &row(&store, 90 * DAY)).await;
        let served = served(&store);
        served.start().await.expect("started");
        store.clock.advance(DAY);
        let readings = MetricCatalog::default().with_observed(served.metrics()).read();
        let gauge = |name: &str| {
            let reading = readings.iter().find(|reading| reading.description.name == name).expect("a metric");
            match &reading.readings {
                Readings::Gauge(series) => series.clone(),
                other => panic!("{name} is not a gauge: {other:?}"),
            }
        };
        let expiry = &gauge("mta.tls.certificate.expiry")[0];
        assert_eq!(expiry.label_values, ["default", "acme"]);
        assert_eq!(expiry.value, Number::Decimal((89 * DAY).as_secs_f64()));
        assert_eq!(gauge("mta.tls.certificates")[0].value, Number::Integer(1));
    }
}
