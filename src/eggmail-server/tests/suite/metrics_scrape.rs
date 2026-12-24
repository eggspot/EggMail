use std::collections::BTreeSet;
use std::sync::Arc;

use eggmail_observability::prometheus;
use eggmail_server::runtime::Runtime;

use crate::api_rig::Client;
use crate::intake_rig::{accepted, submission};
use crate::route_index::repository;
use crate::runtime_rig::{RECIPIENT, World, message_about};
use crate::stores::{MINUTE, TestStore};

const EVERYTHING_MEASURED: [(&str, &str); 8] = [
    ("Backup:Enabled", "true"),
    ("Inbound:Enabled", "true"),
    ("Tls:CertificatePath", ""),
    ("Tls:KeyPath", ""),
    ("ObjectStorage:Endpoint", "https://objects.example"),
    ("ObjectStorage:Bucket", "mail"),
    ("ObjectStorage:AccessKeyId", "test-access-key"),
    ("ObjectStorage:SecretAccessKey", "test-secret-key"),
];
const KINDS: [&str; 3] = ["counter", "gauge", "histogram"];
const SHORTEST_MEANING: usize = 10;

struct MeasuredServer {
    world: World,
    runtime: Runtime,
}

impl MeasuredServer {
    async fn build(store: TestStore) -> Self {
        let world = World::new(store).await.with_settings(&EVERYTHING_MEASURED);
        let runtime = world.build().await;
        runtime.queue_sampler.sample_once().await;
        Self { world, runtime }
    }

    async fn scrape(&self) -> String {
        let router = Arc::clone(&self.runtime.api).router();
        Client::of(router).get("/metrics").await.is_ok().text().to_owned()
    }
}

fn has_line(exposition: &str, start: &str) -> bool {
    exposition.lines().any(|line| line.starts_with(start))
}

fn families(exposition: &str) -> Vec<(&str, &str)> {
    let declared = exposition.lines().filter_map(|line| line.strip_prefix("# TYPE ")?.split_once(' '));
    declared.collect()
}

on_sqlite_store! {
    async fn a_scrape_shows_the_queue_the_store_the_certificate_and_the_backup(store) {
        let server = MeasuredServer::build(store).await;
        let backups = server.runtime.backups.as_ref().expect("backups are on");
        backups.back_up_when_due().await.expect("the backup is written").expect("a backup was due");
        let exposition = server.scrape().await;
        for expected in [
            "# TYPE mta_delivery_queue_depth gauge",
            "mta_delivery_queue_depth{state=\"queued\"} 0",
            "mta_delivery_queue_depth{state=\"deferred\"} 0",
            "mta_delivery_queue_oldest_due_age_seconds 0",
            "mta_delivery_queue_sample_age_seconds ",
            "# TYPE mta_storage_sqlite_commit_duration_seconds histogram",
            "mta_storage_sqlite_commit_duration_seconds_count{file=\"config.db\"} ",
            "mta_storage_sqlite_writer_queue_depth{file=\"queue.db\"} ",
            "mta_storage_sqlite_sync_off{file=\"config.db\"} ",
            "mta_storage_sqlite_wal_size_bytes{file=\"stats.db\"} ",
            "mta_storage_sqlite_quarantined{file=\"queue.db\"} ",
            "mta_tls_certificate_expiry_seconds{name=\"selfsigned:",
            "mta_tls_certificates 1",
            "# TYPE mta_backup_runs_total counter",
            "mta_backup_runs_total{outcome=\"success\"} ",
            "mta_backup_last_success_timestamp_seconds ",
        ] {
            assert!(has_line(&exposition, expected), "{expected} is not in {exposition}");
        }

        let samples = exposition.lines().filter(|line| !line.starts_with('#'));
        for sample in samples {
            let (_, value) = sample.rsplit_once(' ').expect("a name and a value");
            assert!(value.parse::<f64>().is_ok(), "{sample}");
        }

        let names: Vec<_> = families(&exposition).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len(), "{names:?}");
    }

    async fn the_queue_is_as_it_was_at_the_last_sample(store) {
        let server = MeasuredServer::build(store).await;
        let submission = submission(&server.world.acme, message_about("measured", &[RECIPIENT]), &[RECIPIENT]);
        accepted(server.runtime.intake.submitter.submit(submission).await);
        assert!(has_line(&server.scrape().await, "mta_delivery_queue_depth{state=\"queued\"} 0"));

        server.world.pass(5 * MINUTE);
        assert!(has_line(&server.scrape().await, "mta_delivery_queue_sample_age_seconds 300"));
        server.runtime.queue_sampler.sample_once().await;
        let exposition = server.scrape().await;
        for expected in [
            "mta_delivery_queue_depth{state=\"queued\"} 1",
            "mta_delivery_queue_oldest_due_age_seconds 300",
            "mta_delivery_queue_sample_age_seconds 0",
        ] {
            assert!(has_line(&exposition, expected), "{expected} is not in {exposition}");
        }
    }

    async fn the_operations_guide_describes_every_metric_and_no_other(store) {
        let server = MeasuredServer::build(store).await;
        let exposition = prometheus::render(&server.runtime.metrics.read_even_without_series());
        let exported: BTreeSet<_> = families(&exposition).into_iter().collect();
        let guide = std::fs::read_to_string(repository().join("docs/operations.md")).expect("the guide is readable");
        let mut documented = BTreeSet::new();
        for row in guide.lines().filter(|line| line.starts_with("| `")) {
            let cells: Vec<_> = row.trim_matches('|').split(" | ").map(str::trim).collect();
            let [name, kind, labels, meaning] = cells[..] else {
                continue;
            };
            if KINDS.contains(&kind) {
                let name = name.trim_matches('`');
                assert!(documented.insert((name, kind)), "{name} is described twice");
                assert!(!labels.is_empty() && meaning.len() > SHORTEST_MEANING, "{name} is not described");
            }
        }

        let missing: Vec<_> = exported.difference(&documented).collect();
        let unknown: Vec<_> = documented.difference(&exported).collect();
        assert!(missing.is_empty(), "docs/operations.md does not describe {missing:#?}");
        assert!(unknown.is_empty(), "docs/operations.md describes metrics nothing exports: {unknown:#?}");
    }
}
