use std::collections::BTreeMap;
use std::error::Error;

use aws_lc_rs::digest::{SHA256, digest};
use bytes::Bytes;
use eggmail_core::{EmailAddress, LogLevel, hex, ids};
use eggmail_dsn::{DeliveryAction, DeliveryReport, ReportedRecipient};
use eggmail_mime::inspection;
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, ClaimedDelivery, DeliveryOutcome, IdempotencyKey, MessageSource,
};
use uuid::Uuid;

use crate::interpretation::Settled;
use crate::metrics;
use crate::options::DeliveryOptions;
use crate::services::DeliveryServices;

#[cfg(test)]
mod tests;

const EXPIRED_STATUS: &str = "4.4.7";
const UNSPECIFIED_FAILURE_STATUS: &str = "5.0.0";
const KEY_BYTES: usize = 16;

pub(crate) struct BounceReports {
    services: DeliveryServices,
    options: DeliveryOptions,
}

impl BounceReports {
    pub(crate) fn new(services: DeliveryServices, options: DeliveryOptions) -> Self {
        Self { services, options }
    }

    pub(crate) async fn report(&self, results: &[Settled<'_>]) {
        let mut messages = BTreeMap::<Uuid, Vec<&Settled<'_>>>::new();
        for settled in results.iter().filter(|settled| self.is_reported(settled)) {
            messages.entry(settled.delivery.message_id).or_default().push(settled);
        }

        for undelivered in messages.values() {
            if let Err(error) = self.send_report(undelivered).await {
                self.services.log(LogLevel::Error, "could not generate a bounce message", Some(error.as_ref()));
            }
        }
    }

    fn is_reported(&self, settled: &Settled<'_>) -> bool {
        let is_undeliverable = matches!(settled.attempt.outcome, DeliveryOutcome::Failed | DeliveryOutcome::Expired);
        is_undeliverable && self.wants_reports(settled.delivery)
    }

    fn wants_reports(&self, delivery: &ClaimedDelivery) -> bool {
        let is_wanted = match delivery.source {
            MessageSource::Smtp => self.options.reports_bounces_of_smtp_submissions,
            MessageSource::Api => self.options.reports_bounces_of_api_submissions,
            MessageSource::Gateway => true,
            MessageSource::Bounce | MessageSource::System | MessageSource::Forward | MessageSource::Mailbox => false,
        };
        is_wanted && !delivery.envelope_from.is_null()
    }

    async fn send_report(&self, undelivered: &[&Settled<'_>]) -> Result<(), Box<dyn Error + Send + Sync>> {
        let Some(ClaimedDelivery { message_id, tenant_id, envelope_from, created_at, .. }) =
            undelivered.first().map(|settled| settled.delivery)
        else {
            return Ok(());
        };
        let queue = &self.services.storage.queue;
        let original = queue.raw(*message_id).await?.unwrap_or_default();
        let now = self.services.clock.now();
        let recipients = undelivered.iter().map(|settled| reported(settled)).collect();
        let delivery_ids = undelivered.iter().map(|settled| settled.delivery.delivery_id).collect();
        let report = DeliveryReport::new(
            &self.options.host_name,
            envelope_from.clone(),
            DeliveryAction::Failed,
            recipients,
            &original,
            *created_at,
            now,
        );
        let report = DeliveryReport { returned_content: self.options.returned_content, ..report }.to_bytes()?;
        let accepted = queue
            .accept(AcceptedMessage {
                message_id: ids::new_id_at(now),
                tenant_id: *tenant_id,
                source: MessageSource::Bounce,
                envelope_from: EmailAddress::null(),
                recipients: vec![AcceptedRecipient {
                    delivery_id: ids::new_id_at(now),
                    address: envelope_from.clone(),
                }],
                headers_utf8: inspection::has_valid_utf8_headers(&report),
                raw: Bytes::from(report),
                received_at: now,
                expires_at: now + self.options.bounce_report_lifetime,
                idempotency: Some(IdempotencyKey {
                    key: idempotency_key_of(delivery_ids),
                    fingerprint: None,
                    lifetime: None,
                }),
                remote_address: None,
                authenticated: None,
                content: None,
                retain_raw: false,
                sending_domain: None,
                sending_domain_id: None,
                message_id_header: None,
                tags: Vec::new(),
            })
            .await?;
        if accepted.is_accepted() {
            metrics::BOUNCES_GENERATED.add(1);
        }

        Ok(())
    }
}

fn reported(settled: &Settled<'_>) -> ReportedRecipient {
    let Settled { delivery, attempt, .. } = settled;
    let otherwise = match attempt.outcome {
        DeliveryOutcome::Expired => EXPIRED_STATUS,
        _ => UNSPECIFIED_FAILURE_STATUS,
    };
    let status = attempt.enhanced_code.as_deref().unwrap_or(otherwise);
    ReportedRecipient {
        diagnostic: attempt.message.clone(),
        remote_mta: attempt.mx_host.clone(),
        last_attempt: Some(attempt.at),
        ..ReportedRecipient::new(delivery.recipient.clone(), status)
    }
}

fn idempotency_key_of(mut delivery_ids: Vec<Uuid>) -> String {
    delivery_ids.sort_unstable();
    let bytes: Vec<u8> = delivery_ids.iter().flat_map(|id| *id.as_bytes()).collect();
    format!("eggmail-dsn:{}", hex::encode(&digest(&SHA256, &bytes).as_ref()[..KEY_BYTES]))
}
