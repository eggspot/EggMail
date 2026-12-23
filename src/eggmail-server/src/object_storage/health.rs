use std::error::Error;
use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_observability::health::{HealthCheck, HealthReport, HealthWarning};

use super::ObjectStorage;

pub struct ObjectStorageCheck(pub Arc<ObjectStorage>);

impl HealthCheck for ObjectStorageCheck {
    fn name(&self) -> &str {
        "object_storage"
    }

    fn check(&self) -> BoxFuture<'_, Result<HealthReport, Box<dyn Error + Send + Sync>>> {
        Box::pin(async {
            let mut report = HealthReport::ready();
            let warning = |code: &str, message: String| HealthWarning { code: code.to_owned(), message };
            if self.0.belongs_to_another_installation() {
                let message = "The bucket belongs to another installation: message bodies are read from it, and new \
                               ones stay in the database. Give this server a bucket or an ObjectStorage:Prefix of \
                               its own.";
                report.warnings.push(warning("object_storage_foreign", message.to_owned()));
            } else if let Some(problem) = self.0.problem() {
                let message =
                    format!("Message bodies stay in the database until the object storage works again: {problem}.");
                report.warnings.push(warning("object_storage_unavailable", message));
            }

            Ok(report)
        })
    }
}
