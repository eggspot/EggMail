use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{Jitter, SystemClock};
use eggmail_policy::{
    DeliveryClass, DestinationThrottle, RemoteReply, RetryOptions, RetrySchedule, SendingLimits, SendingLimitsOptions,
    SmtpStage, ThrottleLimits, ThrottleOptions, ThrottleSignal, classify,
};
use time::macros::datetime;
use uuid::Uuid;

use crate::Result;
use crate::measure::Bench;

const DESTINATIONS: usize = 1000;
const FIVE_DAYS: Duration = Duration::from_secs(5 * 24 * 60 * 60);

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    measure_classification(bench).await;
    measure_throttle(bench).await?;
    let schedule = RetrySchedule::new(RetryOptions::default(), Jitter::fixed(0.5))?;
    let now = datetime!(2026-10-12 08:30 UTC);
    let reply = RemoteReply { code: 451, enhanced_code: Some("4.3.0"), text: "Temporary local problem" };
    bench
        .measure("policy: plan the next attempt", async || {
            schedule.next_attempt(3, now, now + FIVE_DAYS, DeliveryClass::Transient, Some(&reply))
        })
        .await;
    let limits = SendingLimits::new(Arc::new(SystemClock), SendingLimitsOptions::default());
    let tenant = Uuid::new_v4();
    bench
        .measure("policy: count a message towards the sending limits", async || {
            limits.reserve(tenant, Some("example.com"), 1)
        })
        .await;
    Ok(())
}

async fn measure_classification(bench: &mut Bench) {
    let missing = "The email account that you tried to reach does not exist. Please try double-checking the \
        recipient's email address.";
    let throttled = "[TSS04] Messages from 203.0.113.5 temporarily deferred due to user complaints";
    let cases = [
        ("delivered", 250, Some("2.0.0"), "Ok: queued as ABC123", SmtpStage::EndOfData),
        ("an enhanced code", 550, Some("5.1.1"), missing, SmtpStage::RcptTo),
        ("a text", 550, None, "Message rejected because it looks like spam (score 12.3)", SmtpStage::EndOfData),
        ("a throttling text", 421, Some("4.7.0"), throttled, SmtpStage::RcptTo),
        ("no known text", 554, None, "Transaction failed", SmtpStage::EndOfData),
    ];
    for (name, code, enhanced_code, text, stage) in cases {
        let reply = RemoteReply { code, enhanced_code, text };
        bench
            .measure(&format!("policy: classify a reply by {name}"), async || {
                classify(&reply, stage)
            })
            .await;
    }
}

async fn measure_throttle(bench: &mut Bench) -> Result<()> {
    let unlimited = ThrottleLimits { connections: 1024, messages_per_minute: 1e8 };
    let options = ThrottleOptions {
        ceiling: unlimited,
        initial: unlimited,
        burst: Duration::from_secs(3600),
        ..ThrottleOptions::default()
    };
    let throttle = DestinationThrottle::new(Arc::new(SystemClock), options)?;
    let destinations: Vec<String> = (0..DESTINATIONS).map(|index| format!("domain{index}.example")).collect();
    for destination in &destinations {
        assert!(throttle.acquire(destination).is_ok());
    }

    bench
        .measure("policy: a delivery slot of one destination", async || {
            throttle.acquire(&destinations[0])
        })
        .await;
    let mut next = destinations.iter().cycle();
    bench
        .measure("policy: a delivery slot of 1,000 destinations", async || {
            next.next().map(|destination| throttle.acquire(destination))
        })
        .await;
    bench
        .measure("policy: report a success", async || {
            throttle.report(&destinations[0], ThrottleSignal::Success)
        })
        .await;
    Ok(())
}
