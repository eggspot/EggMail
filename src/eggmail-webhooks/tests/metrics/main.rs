#[allow(dead_code)]
#[path = "../suite/rig.rs"]
mod rig;

use std::time::Duration;

use eggmail_core::metrics::Counter;
use eggmail_testkit::http_response;
use eggmail_webhooks::{WebhookOptions, metrics};

use crate::rig::{Rig, RigOptions};

fn value(counter: &'static Counter, label: &str) -> u64 {
    let series = counter.series();
    series.iter().filter(|series| series.label_values.concat() == label).map(|series| series.value).sum()
}

struct Case {
    status: u16,
    retry_delays: Vec<Duration>,
    outcome: &'static str,
    reason: Option<&'static str>,
    disables: bool,
}

#[tokio::test]
async fn every_call_is_counted_by_its_outcome_and_reason() {
    let retries = vec![Duration::from_secs(5)];
    let cases = [
        Case { status: 200, retry_delays: retries.clone(), outcome: "delivered", reason: None, disables: false },
        Case {
            status: 503,
            retry_delays: retries.clone(),
            outcome: "retry",
            reason: Some("http_5xx"),
            disables: false,
        },
        Case { status: 400, retry_delays: vec![], outcome: "failed", reason: Some("http_4xx"), disables: false },
        Case { status: 410, retry_delays: retries, outcome: "failed", reason: Some("gone"), disables: true },
    ];
    for (calls_before, case) in (0_u64..).zip(cases) {
        let options = WebhookOptions { retry_delays: case.retry_delays, ..WebhookOptions::default() };
        let rig = Rig::start(http_response(case.status, "answer"), RigOptions { options, ..Default::default() }).await;
        let outcome_before = value(&metrics::DELIVERIES, case.outcome);
        let disabled_before = value(&metrics::ENDPOINTS_DISABLED, "");
        rig.add_event().await;
        assert_eq!(rig.dispatcher.deliver_due().await.expect("delivered"), 1);
        assert_eq!(value(&metrics::CLAIMED, ""), calls_before + 1, "{}", case.status);
        assert_eq!(value(&metrics::DELIVERIES, case.outcome), outcome_before + 1, "{}", case.status);
        if let Some(reason) = case.reason {
            assert_eq!(value(&metrics::FAILURES, reason), 1, "{}", case.status);
        }

        let disabled = value(&metrics::ENDPOINTS_DISABLED, "") - disabled_before;
        assert_eq!(disabled, u64::from(case.disables), "{}", case.status);
        assert_eq!(metrics::DELIVERY_DURATION.series()[0].value.total(), calls_before + 1);
    }

    let failures: u64 = metrics::FAILURES.series().iter().map(|series| series.value).sum();
    assert_eq!(failures, 3);
    assert_eq!(metrics::INSTRUMENTS.len(), 5);
}
