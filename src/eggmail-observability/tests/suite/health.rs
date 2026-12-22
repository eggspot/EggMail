use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_observability::{HealthCheck, HealthChecks, HealthReport, HealthWarning};

struct Scripted {
    name: &'static str,
    report: Result<HealthReport, &'static str>,
}

impl HealthCheck for Scripted {
    fn name(&self) -> &str {
        self.name
    }

    fn check(&self) -> BoxFuture<'_, Result<HealthReport, Box<dyn Error + Send + Sync>>> {
        Box::pin(async { self.report.clone().map_err(Into::into) })
    }
}

fn check(name: &'static str, report: Result<HealthReport, &'static str>) -> Arc<dyn HealthCheck> {
    Arc::new(Scripted { name, report })
}

fn warning(code: &str, message: &str) -> HealthWarning {
    HealthWarning { code: code.to_owned(), message: message.to_owned() }
}

#[tokio::test]
async fn the_server_is_ready_when_every_check_is_and_warnings_and_details_are_gathered() {
    let details = BTreeMap::from([("backend".to_owned(), "sqlite".to_owned())]);
    let warnings = vec![warning("sqlite_sync_off", "not power-loss safe")];
    let storage = HealthReport { is_ready: true, warnings: warnings.clone(), details };
    let checks = HealthChecks::new(vec![check("storage", Ok(storage)), check("tls", Ok(HealthReport::ready()))]);
    let expected = HealthReport {
        is_ready: true,
        warnings,
        details: BTreeMap::from([("storage.backend".to_owned(), "sqlite".to_owned())]),
    };
    assert_eq!(checks.run().await, expected);
}

#[tokio::test]
async fn a_check_that_fails_or_is_not_ready_makes_the_server_not_ready() {
    let not_ready = HealthReport { is_ready: false, ..HealthReport::ready() };
    let cases = [
        (Err("no connection"), vec![warning("db_check_failed", "no connection")]),
        (Ok(not_ready), Vec::new()),
    ];
    for (report, warnings) in cases {
        let checks = [check("db", report), check("tls", Ok(HealthReport::ready()))];
        let whole = HealthChecks::new(checks.to_vec()).run().await;
        assert!(!whole.is_ready);
        assert_eq!(whole.warnings, warnings);
    }
}

#[tokio::test]
async fn a_server_without_checks_is_ready() {
    assert_eq!(HealthChecks::default().run().await, HealthReport::ready());
}
