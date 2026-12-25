use std::sync::Arc;

use eggmail_core::metrics::{Description, Series};
use eggmail_delivery::{QueueReading, QueueSampler};
use eggmail_observability::metric_catalog::{MetricCatalog, Number, ObservedMetric, labeled, single};
use eggmail_observability::{process_metrics, runtime_metrics};
use eggmail_storage::Storage;
use tokio::runtime::Handle;

use super::intake::Inbound;
use crate::api::agents;
use crate::backup::ScheduledBackups;
use crate::inbound::actions::ActionRunner;
use crate::object_storage::ObjectStorage;
use crate::tls::served_certificates::ServedCertificates;
use crate::{backup, bounces, gateway, imports, inbound, mailboxes, object_storage, spam_filter};

const DEPTH: Description = Description {
    name: "mta.delivery.queue.depth",
    unit: "{delivery}",
    help: "Deliveries in the queue by state (queued: never tried, deferred: waiting for a retry, leased: being \
           delivered); sampled in the background",
    labels: &["state"],
};
const OLDEST_DUE_AGE: Description = Description {
    name: "mta.delivery.queue.oldest_due_age",
    unit: "s",
    help: "How long the oldest due delivery has been waiting, 0 when none is overdue; sampled in the background",
    labels: &[],
};
const SPOOL_SIZE: Description = Description {
    name: "mta.delivery.queue.spool.size",
    unit: "By",
    help: "Bytes of queued message bodies; sampled in the background",
    labels: &[],
};
const SAMPLE_AGE: Description = Description {
    name: "mta.delivery.queue.sample_age",
    unit: "s",
    help: "Age of the last successful queue sample; alert when it keeps growing, the queue gauges are stale",
    labels: &[],
};

pub(super) struct MetricSources<'a> {
    pub(super) storage: &'a Arc<Storage>,
    pub(super) certificates: &'a Arc<ServedCertificates>,
    pub(super) queue_sampler: &'a Arc<QueueSampler>,
    pub(super) inbound_actions: &'a Arc<ActionRunner>,
    pub(super) inbound: Option<&'a Inbound>,
    pub(super) backups: Option<&'a Arc<ScheduledBackups>>,
    pub(super) objects: Option<&'a Arc<ObjectStorage>>,
}

pub(super) fn catalog(sources: MetricSources<'_>) -> MetricCatalog {
    let storage = Arc::clone(sources.storage);
    let of_inbound = |inbound: &Inbound| inbound::metrics::observed(&inbound.configuration, &inbound.rate_limiter);
    with_every_instrument(MetricCatalog::default())
        .prepared_by(move || storage.update_gauges())
        .with_observed(process_metrics::of_this_process())
        .with_observed(runtime_metrics::of_runtime(&Handle::current()))
        .with_observed(sources.certificates.metrics())
        .with_observed(of_queue(sources.queue_sampler))
        .with_observed([inbound::actions::metrics::observed(sources.inbound_actions)])
        .with_observed(sources.inbound.map(of_inbound).into_iter().flatten())
        .with_observed(sources.backups.map(ScheduledBackups::metric))
        .with_observed(sources.objects.map(ObjectStorage::metric))
}

pub fn with_every_instrument(catalog: MetricCatalog) -> MetricCatalog {
    catalog
        .with_instruments(&agents::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_delivery::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_imap_server::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_objects::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_observability::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_smtp_client::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_smtp_server::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_storage::metrics::INSTRUMENTS)
        .with_instruments(&eggmail_webhooks::metrics::INSTRUMENTS)
        .with_instruments(&backup::metrics::INSTRUMENTS)
        .with_instruments(&bounces::metrics::INSTRUMENTS)
        .with_instruments(&gateway::metrics::INSTRUMENTS)
        .with_instruments(&imports::metrics::INSTRUMENTS)
        .with_instruments(&inbound::metrics::INSTRUMENTS)
        .with_instruments(&inbound::actions::metrics::INSTRUMENTS)
        .with_instruments(&mailboxes::metrics::INSTRUMENTS)
        .with_instruments(&object_storage::metrics::INSTRUMENTS)
        .with_instruments(&spam_filter::INSTRUMENTS)
        .with_instruments(&crate::protection::virus_scan::INSTRUMENTS)
        .with_instruments(&crate::audit::INSTRUMENTS)
}

fn of_queue(sampler: &Arc<QueueSampler>) -> [ObservedMetric; 4] {
    let gauge = |description, observe: fn(QueueReading) -> Vec<Series<Number>>| {
        let sampler = Arc::clone(sampler);
        ObservedMetric::gauge(description, move || sampler.reading().map(observe).unwrap_or_default())
    };
    [
        gauge(DEPTH, |reading| {
            let states = [("queued", reading.queued), ("deferred", reading.deferred), ("leased", reading.leased)];
            states.into_iter().map(|(state, deliveries)| labeled(state, deliveries)).collect()
        }),
        gauge(OLDEST_DUE_AGE, |reading| single(reading.oldest_due_age.as_secs_f64())),
        gauge(SPOOL_SIZE, |reading| single(reading.spool_bytes)),
        gauge(SAMPLE_AGE, |reading| single(reading.sample_age.as_secs_f64())),
    ]
}
