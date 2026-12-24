use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;

use eggmail_core::BoxFuture;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthWarning {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthReport {
    pub is_ready: bool,
    pub warnings: Vec<HealthWarning>,
    pub details: BTreeMap<String, String>,
}

impl HealthReport {
    pub fn ready() -> Self {
        Self { is_ready: true, warnings: Vec::new(), details: BTreeMap::new() }
    }
}

pub trait HealthCheck: Send + Sync {
    fn name(&self) -> &str;

    fn check(&self) -> BoxFuture<'_, Result<HealthReport, Box<dyn Error + Send + Sync>>>;
}

#[derive(Clone, Default)]
pub struct HealthChecks {
    checks: Vec<Arc<dyn HealthCheck>>,
}

impl HealthChecks {
    pub fn new(checks: Vec<Arc<dyn HealthCheck>>) -> Self {
        Self { checks }
    }

    pub async fn run(&self) -> HealthReport {
        let mut whole = HealthReport::ready();
        for check in &self.checks {
            let name = check.name();
            let report = check.check().await.unwrap_or_else(|error| failed_check(name, error.as_ref()));
            whole.is_ready &= report.is_ready;
            whole.warnings.extend(report.warnings);
            let details = report.details.into_iter();
            whole.details.extend(details.map(|(key, value)| (format!("{name}.{key}"), value)));
        }

        whole
    }
}

fn failed_check(name: &str, error: &(dyn Error + Send + Sync)) -> HealthReport {
    let warning = HealthWarning { code: format!("{name}_check_failed"), message: error.to_string() };
    HealthReport { is_ready: false, warnings: vec![warning], details: BTreeMap::new() }
}
