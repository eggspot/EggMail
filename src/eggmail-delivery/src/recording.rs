use std::time::Duration;

use eggmail_core::futures::{BoxFuture, join_all};
use eggmail_core::message_trace::Span;
use eggmail_core::{LogLevel, ids};
use eggmail_storage::StorageError;
use eggmail_storage::records::DeliveryAttempt;

use crate::interpretation::Settled;
use crate::services::DeliveryServices;
use crate::{metrics, tracing};

const WAITS_BETWEEN_TRIES: [Duration; 3] =
    [Duration::from_millis(250), Duration::from_secs(1), Duration::from_secs(3)];

pub(crate) struct ResultRecorder {
    services: DeliveryServices,
}

struct Unstored {
    attempts: Vec<DeliveryAttempt>,
    error: StorageError,
}

impl ResultRecorder {
    pub(crate) fn new(services: DeliveryServices) -> Self {
        Self { services }
    }

    pub(crate) async fn record(&self, results: Vec<Settled<'_>>, mut span: Option<&mut Span>) {
        let Some(message_id) = results.first().map(|settled| settled.delivery.message_id) else {
            return;
        };
        for Settled { attempt, .. } in &results {
            metrics::ATTEMPTS.add_for(&[metrics::outcome_name(attempt.outcome)], 1);
            if let Some(span) = span.as_deref_mut() {
                tracing::add_result(span, attempt);
            }
        }

        let mut attempts = results.into_iter().map(|settled| settled.attempt).collect();
        let mut waits = WAITS_BETWEEN_TRIES.iter().zip(1..);
        loop {
            let Err(unstored) = self.store(attempts).await else {
                return;
            };
            let Some((wait, tries)) = waits.next() else {
                let message = format!(
                    "results of the group for message {} could not be recorded; the leases will expire",
                    ids::compact(message_id)
                );
                self.services.log(LogLevel::Error, &message, Some(&unstored.error));
                return;
            };
            let message = format!("recording results failed (attempt {tries}); retrying");
            self.services.log(LogLevel::Warning, &message, Some(&unstored.error));
            tokio::time::sleep(*wait).await;
            attempts = unstored.attempts;
        }
    }

    pub(crate) async fn give_back(&self, results: Vec<Settled<'_>>) {
        for Settled { delivery, attempt, .. } in results {
            if let Err(error) = self.services.storage.queue.record_attempt(attempt).await {
                let message = format!(
                    "could not return delivery {} to the queue; its lease will expire",
                    ids::compact(delivery.delivery_id)
                );
                self.services.log(LogLevel::Warning, &message, Some(&error));
            }
        }
    }

    async fn store(&self, attempts: Vec<DeliveryAttempt>) -> Result<(), Unstored> {
        let clock = &self.services.clock;
        let queue = &self.services.storage.queue;
        let started = clock.monotonic();
        let storing = attempts.iter().map(|attempt| -> BoxFuture<'_, _> {
            Box::pin(queue.record_attempt(attempt.clone()))
        });
        let answers = join_all(storing).await;
        let mut last_error = None;
        let mut unstored = Vec::new();
        for (attempt, answer) in attempts.into_iter().zip(answers) {
            if let Err(error) = answer {
                last_error = Some(error);
                unstored.push(attempt);
            }
        }

        match last_error {
            Some(error) => Err(Unstored { attempts: unstored, error }),
            None => {
                metrics::RECORD_DURATION.record(clock.elapsed_since(started).as_secs_f64());
                Ok(())
            }
        }
    }
}
