use std::sync::atomic::Ordering;

use eggmail_auth::dmarc::DmarcPolicy::{self, Quarantine, Reject};
use eggmail_auth::dmarc::{DmarcEvaluator, DmarcStatus};
use eggmail_auth::spf::SpfStatus;

use crate::dmarc::support::{evaluate, evaluator_drawing, input, input_with_spf};
use crate::zone::zone;

#[tokio::test]
async fn a_failing_message_gets_the_disposition_of_the_policy() {
    for policy in [DmarcPolicy::None, Quarantine, Reject] {
        let line = format!("_dmarc.example.com TXT v=DMARC1; p={}", policy.name());
        let evaluation = evaluate(&[&line], &input("example.com")).await;
        assert_eq!((evaluation.disposition, evaluation.is_sampled_out), (policy, false));
    }
}

#[tokio::test]
async fn a_message_outside_the_sample_gets_the_next_lower_policy() {
    let cases = [
        (Reject, 0, Reject, false),
        (Reject, 49, Reject, false),
        (Reject, 50, Quarantine, true),
        (Reject, 99, Quarantine, true),
        (Quarantine, 49, Quarantine, false),
        (Quarantine, 50, DmarcPolicy::None, true),
        (Quarantine, 99, DmarcPolicy::None, true),
    ];
    for (policy, draw, disposition, is_sampled_out) in cases {
        let line = format!("_dmarc.example.com TXT v=DMARC1; p={}; pct=50", policy.name());
        let (evaluator, _) = evaluator_drawing(&[&line], draw);
        let evaluation = evaluator.evaluate(&input("example.com")).await;
        assert_eq!(evaluation.status, DmarcStatus::Fail, "{policy:?} {draw}");
        assert_eq!(evaluation.disposition, disposition, "{policy:?} {draw}");
        assert_eq!(evaluation.is_sampled_out, is_sampled_out, "{policy:?} {draw}");
        assert_eq!(evaluation.applied_policy, Some(policy), "{policy:?} {draw}");
    }
}

#[tokio::test]
async fn a_percentage_of_zero_samples_every_message_out() {
    let (evaluator, _) = evaluator_drawing(&["_dmarc.example.com TXT v=DMARC1; p=reject; pct=0"], 0);
    let evaluation = evaluator.evaluate(&input("example.com")).await;
    assert_eq!((evaluation.disposition, evaluation.is_sampled_out), (Quarantine, true));
}

#[tokio::test]
async fn nothing_is_drawn_when_the_draw_cannot_change_the_outcome() {
    let lines = [
        "_dmarc.example.com TXT v=DMARC1; p=reject",
        "_dmarc.other.com TXT v=DMARC1; p=reject; pct=10",
        "_dmarc.monitored.com TXT v=DMARC1; p=none; pct=10",
    ];
    let (evaluator, draw_count) = evaluator_drawing(&lines, 0);
    evaluator.evaluate(&input("example.com")).await;
    evaluator.evaluate(&input_with_spf("other.com", SpfStatus::Pass, "other.com")).await;
    let monitored = evaluator.evaluate(&input("monitored.com")).await;
    assert_eq!((monitored.disposition, monitored.is_sampled_out), (DmarcPolicy::None, false));
    assert_eq!(draw_count.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn sampling_uses_the_subdomain_policy_for_subdomains() {
    let lines = ["_dmarc.example.com TXT v=DMARC1; p=none; sp=reject; pct=50"];
    let (evaluator, _) = evaluator_drawing(&lines, 75);
    let evaluation = evaluator.evaluate(&input("sub.example.com")).await;
    assert_eq!((evaluation.applied_policy, evaluation.disposition), (Some(Reject), Quarantine));
}

#[tokio::test]
async fn real_draws_split_messages_by_the_percentage() {
    let evaluator = DmarcEvaluator::new(zone(&["_dmarc.example.com TXT v=DMARC1; p=reject; pct=30"]));
    let mut rejected = 0;
    for _ in 0..10_000 {
        rejected += usize::from(evaluator.evaluate(&input("example.com")).await.disposition == Reject);
    }

    assert!((2_500..3_500).contains(&rejected), "{rejected} of 10000 rejected");
}
