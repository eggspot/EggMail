use eggmail_core::EmailAddress;
use eggmail_storage::records::{SentMailOutcome, SentMailState};
use time::macros::datetime;
use uuid::Uuid;

use super::{SentDelivery, SentState};

const ANNA: &str = "anna@example.org";
const BOB: &str = "bob@example.org";

fn outcome(recipient: Option<&str>, state: SentMailState) -> SentMailOutcome {
    SentMailOutcome {
        id: Uuid::nil(),
        message_id: Uuid::nil(),
        tenant_id: Uuid::nil(),
        sender: "sender@example.com".to_owned(),
        recipient: recipient.map(str::to_owned),
        state,
        smtp_code: Some(550),
        enhanced_code: Some("5.1.1".to_owned()),
        message: Some("No such user".to_owned()),
        mx_host: None,
        at: datetime!(2026-12-23 08:00 UTC),
    }
}

fn after(outcomes: &[(Option<&str>, SentMailState)]) -> SentDelivery {
    let recipients = [ANNA, BOB].map(|address| EmailAddress::parse(address, true).expect("a valid address"));
    let mut delivery = SentDelivery::starting(&recipients);
    for (recipient, state) in outcomes {
        delivery.apply(&outcome(*recipient, *state));
    }

    delivery
}

#[test]
fn the_state_of_a_sent_message_follows_its_recipients() {
    use SentMailState::{Cancelled, Deferred, Delivered, Expired, Failed, Queued, Suppressed};

    let cases = [
        (vec![], SentState::Sending),
        (vec![(None, Queued)], SentState::Queued),
        (vec![(Some(ANNA), Delivered)], SentState::Queued),
        (vec![(Some(ANNA), Delivered), (Some(BOB), Deferred)], SentState::Delayed),
        (vec![(Some(ANNA), Delivered), (Some(BOB), Delivered)], SentState::Delivered),
        (vec![(Some(ANNA), Delivered), (Some(BOB), Failed)], SentState::PartlyDelivered),
        (vec![(Some(ANNA), Expired), (Some(BOB), Suppressed)], SentState::Failed),
        (vec![(Some(ANNA), Cancelled), (Some(BOB), Failed)], SentState::Failed),
    ];
    for (outcomes, expected) in cases {
        assert_eq!(after(&outcomes).state(), expected, "{outcomes:?}");
    }
}

#[test]
fn a_late_or_repeated_outcome_never_takes_a_result_back() {
    use SentMailState::{Deferred, Delivered, Failed, Queued};

    let in_order = after(&[(None, Queued), (Some(ANNA), Deferred), (Some(ANNA), Delivered)]);
    let out_of_order = after(&[(Some(ANNA), Delivered), (Some(ANNA), Deferred), (None, Queued)]);
    let bounced_later = after(&[(Some(ANNA), Delivered), (Some(ANNA), Failed), (Some(ANNA), Delivered)]);

    assert_eq!(in_order.recipients[0].state, "delivered");
    assert_eq!(in_order, out_of_order);
    assert_eq!(bounced_later.recipients[0].state, "failed");
}

#[test]
fn the_reason_of_a_failure_is_kept_in_the_json() {
    let delivery = after(&[(Some("ANNA@example.org"), SentMailState::Failed)]);
    let json = serde_json::to_string(&delivery).expect("a delivery becomes JSON");
    let read = SentDelivery::of_json(Some(&json));

    assert_eq!(read, delivery);
    assert_eq!(read.recipients.len(), 2);
    let anna = &read.recipients[0];
    assert_eq!((anna.address.as_str(), anna.code, anna.status.as_deref()), (ANNA, Some(550), Some("5.1.1")));
    assert_eq!(anna.reason.as_deref(), Some("No such user"));
    assert_eq!(SentDelivery::of_json(Some("not json")), SentDelivery::default());
}
