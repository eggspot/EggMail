use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eggmail_auth::dmarc::{DkimOutcome, DmarcEvaluation, DmarcEvaluator, DmarcInput, SpfOutcome};
use eggmail_auth::spf::SpfStatus;

use crate::zone::zone;

pub(crate) fn input(from_domain: &str) -> DmarcInput {
    DmarcInput { from_domain: from_domain.to_owned(), spf: SpfOutcome::default(), dkim: Vec::new() }
}

pub(crate) fn input_with_spf(from_domain: &str, status: SpfStatus, domain: &str) -> DmarcInput {
    DmarcInput { spf: SpfOutcome { status, domain: Some(domain.to_owned()) }, ..input(from_domain) }
}

pub(crate) fn input_with_dkim(from_domain: &str, signatures: &[(&str, bool)]) -> DmarcInput {
    DmarcInput { dkim: signatures.iter().map(|(domain, passed)| dkim(domain, *passed)).collect(), ..input(from_domain) }
}

pub(crate) fn dkim(domain: &str, has_passed: bool) -> DkimOutcome {
    DkimOutcome { domain: domain.to_owned(), selector: None, has_passed }
}

pub(crate) async fn evaluate(lines: &[&str], input: &DmarcInput) -> DmarcEvaluation {
    evaluator(lines).evaluate(input).await
}

pub(crate) fn evaluator(lines: &[&str]) -> DmarcEvaluator {
    DmarcEvaluator::with_draw(zone(lines), Arc::new(|| panic!("a draw nobody expected")))
}

pub(crate) fn evaluator_drawing(lines: &[&str], percentage: u8) -> (DmarcEvaluator, Arc<AtomicUsize>) {
    let draw_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&draw_count);
    let draw = move || {
        counter.fetch_add(1, Ordering::Relaxed);
        percentage
    };
    (DmarcEvaluator::with_draw(zone(lines), Arc::new(draw)), draw_count)
}
