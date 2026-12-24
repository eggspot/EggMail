use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_policy::RetryOptions;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::options::StorageOptions;
use eggmail_storage::records::{MessageEvent, MessageEventType, StatCounter};
use eggmail_testkit::{LoopbackHttp, Random, accelerated, http_response};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::action_rig::eventually;
use crate::runtime_rig::{
    Internet, RECIPIENT, ServerRig, World, greylisted, mailbox_busy, no_such_user, temporary_refusal,
};
use crate::stores::{DAY, HOUR, MINUTE, SECOND, TestStore, only};

const LADDER: [Duration; 7] = [
    Duration::from_mins(2),
    Duration::from_mins(5),
    Duration::from_mins(15),
    Duration::from_mins(30),
    HOUR,
    Duration::from_hours(2),
    Duration::from_hours(4),
];
const REPEAT: Duration = Duration::from_hours(4);
const LIFETIME: Duration = Duration::from_hours(5 * 24);
const TOLERANCE: Duration = Duration::from_millis(1);
const SHORTEST: f64 = 0.9;
const LONGEST: f64 = 1.1;

fn planned_wait(attempts_made: usize) -> Duration {
    LADDER.get(attempts_made - 1).copied().unwrap_or(REPEAT)
}

fn attempts_until_expiry(factor: f64) -> usize {
    let (mut at, mut attempts) = (Duration::ZERO, 1);
    loop {
        let next = at + planned_wait(attempts).mul_f64(factor);
        if next >= LIFETIME {
            return attempts + usize::from(LIFETIME - at >= 2 * MINUTE);
        }

        at = next;
        attempts += 1;
    }
}

#[track_caller]
fn is_a_full_ladder(attempts: usize) {
    let expected = attempts_until_expiry(LONGEST)..=attempts_until_expiry(SHORTEST);
    assert!(expected.contains(&attempts), "{attempts} attempts, not {expected:?}");
}

fn wait_before(attempts: &[MessageEvent], index: usize) -> Duration {
    (attempts[index].at - attempts[index - 1].at).try_into().expect("later attempts come later")
}

#[track_caller]
fn follows(actual: Duration, planned: Duration, what: &str) {
    let allowed = planned.mul_f64(SHORTEST) - TOLERANCE..=planned.mul_f64(LONGEST) + TOLERANCE;
    assert!(allowed.contains(&actual), "{what}: waited {actual:?}, planned {planned:?}");
}

fn types_of(attempts: &[MessageEvent]) -> Vec<MessageEventType> {
    attempts.iter().map(|attempt| attempt.event_type).collect()
}

impl ServerRig {
    async fn away(store: TestStore) -> Self {
        let internet = Internet::reliable().await;
        internet.disconnect();
        World::around(store, internet).await.start().await
    }

    async fn always_deferred(store: TestStore) -> Self {
        let rig = Self::start(store).await;
        rig.internet.defer_the_destination();
        rig
    }

    async fn at_the_last_attempt(&self, submitted_at: OffsetDateTime) {
        self.run_until(submitted_at + LIFETIME - 2 * MINUTE).await;
        let waiting = self.queue_state().await;
        assert!(waiting.oldest_due_at.is_some_and(|due_at| due_at < submitted_at + LIFETIME), "{waiting:?}");
    }

    fn notices_about(&self, recipient: &str) -> usize {
        let field = format!("Final-Recipient: rfc822; {recipient}\r\n");
        self.internet.notices().iter().filter(|notice| notice.text().contains(&field)).count()
    }

    fn arrivals_of(&self, recipient: &str) -> usize {
        self.internet.remote.messages_to(recipient).len()
    }
}

#[test]
fn the_tested_ladder_is_the_one_the_server_uses() {
    let options = RetryOptions::default();
    assert_eq!((options.delays.as_slice(), options.repeat_interval), (&LADDER[..], REPEAT));
    assert!((options.jitter_share - 0.1).abs() < f64::EPSILON);
    assert_eq!(StorageOptions::default().queue.max_lifetime, LIFETIME);
}

on_both_stores! {
    async fn a_message_that_is_always_deferred_follows_the_ladder_and_expires_with_one_notice(store) {
        let hook = LoopbackHttp::answering(http_response(200, "")).await;
        let rig = ServerRig::always_deferred(store).await;
        rig.call_for(&hook.url("/hook"), &["message.deferred", "message.expired"]).await;
        let submitted_at = rig.now();
        let id = rig.accept("ladder", &[RECIPIENT]).await;
        rig.run_until_quiet().await;

        let attempts = rig.attempts_of(id).await;
        let (last, earlier) = attempts.split_last().expect("attempts were made");
        assert!(earlier.iter().all(|attempt| attempt.event_type == MessageEventType::Deferred), "{earlier:?}");
        assert_eq!((attempts[0].at, last.event_type), (submitted_at, MessageEventType::Expired));
        let expires_at = submitted_at + LIFETIME;
        for index in 1..attempts.len() {
            let is_moved_forward = attempts[index].at == expires_at - MINUTE;
            let (waited, planned) = (wait_before(&attempts, index), planned_wait(index));
            if is_moved_forward {
                assert!(waited <= planned.mul_f64(LONGEST) + TOLERANCE, "{waited:?} before the last attempt");
            } else {
                follows(waited, planned, &format!("retry {index}"));
            }
        }

        is_a_full_ladder(attempts.len());
        assert!(last.at < expires_at && expires_at - last.at <= REPEAT.mul_f64(LONGEST), "{last:?}");
        assert_eq!(rig.internet.remote.offered_messages(), attempts.len() + 1);
        assert_eq!((rig.notices_about(RECIPIENT), rig.internet.notices().len()), (1, 1));
        assert_eq!(rig.status_of(&rig.acme, id).await, "expired");
        assert!(!rig.is_flagged(id).await);

        rig.run_for(3 * DAY).await;
        rig.queue.release_expired_leases(rig.now()).await.expect("the leases are readable");
        rig.settle().await;
        assert_eq!(rig.internet.notices().len(), 1);
        assert_eq!(rig.attempts_of(id).await.len(), attempts.len());
        let deferred = i64::try_from(earlier.len()).expect("a small number");
        assert_eq!(rig.count_of(StatCounter::Expired).await, 1);
        assert_eq!(rig.count_of(StatCounter::Deferred).await, deferred);
        eventually("every outcome is announced", async || hook.call_count() >= attempts.len()).await;
        let announced = |name: &str| {
            let name = format!("\"{name}\"");
            let mut calls = hook.calls();
            calls.retain(|call| String::from_utf8_lossy(&call.body).contains(&name));
            calls.iter().map(|call| call.header("webhook-id")).collect::<HashSet<_>>().len()
        };
        assert_eq!((announced("message.deferred"), announced("message.expired")), (earlier.len(), 1));
    }

    async fn a_server_that_returns_within_the_lifetime_still_gets_the_message(store) {
        let rig = ServerRig::away(store).await;
        let id = rig.accept("patience", &[RECIPIENT]).await;
        rig.run_for(3 * DAY).await;
        assert_eq!(rig.internet.remote.connections(), 0);
        let attempts = rig.attempts_of(id).await;
        assert!(attempts.iter().all(|attempt| attempt.event_type == MessageEventType::Deferred), "{attempts:?}");
        follows(wait_before(&attempts, 1), MINUTE, "the first retry after a refused connection");
        for index in 2..attempts.len() {
            follows(wait_before(&attempts, index), planned_wait(index), &format!("retry {index}"));
        }

        rig.internet.reconnect();
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Delivered));
        assert_eq!(rig.internet.remote.only_message().recipients, [RECIPIENT]);
        assert_eq!(rig.count_of(StatCounter::Expired).await, 0);
    }

    async fn a_server_that_returns_too_late_gets_only_the_notice(store) {
        let rig = ServerRig::away(store).await;
        let id = rig.accept("too late", &[RECIPIENT]).await;
        rig.run_for(LIFETIME + 6 * HOUR).await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Expired));
        assert_eq!(rig.count_of(StatCounter::Expired).await, 1);
        assert_eq!(rig.internet.remote.connections(), 0);

        rig.internet.reconnect();
        rig.run_until_quiet().await;
        assert!(rig.internet.remote.only_message().text().contains(RECIPIENT));
        assert_eq!(rig.notices_about(RECIPIENT), 1);
        assert_eq!(rig.all_messages().await.len(), 2);
        assert_eq!(rig.count_of(StatCounter::Expired).await, 1);
    }

    async fn a_notice_that_cannot_be_delivered_expires_without_another_notice(store) {
        let rig = ServerRig::away(store).await;
        let id = rig.accept("nobody home", &[RECIPIENT]).await;
        rig.run_for(LIFETIME + 3 * DAY).await;
        rig.run_until_quiet().await;
        let messages = rig.all_messages().await;
        let notice = only(messages.iter().filter(|message| message.message_id != id).collect());
        assert_eq!((messages.len(), notice.status.as_str()), (2, "expired"));
        assert_eq!(rig.count_of(StatCounter::Expired).await, 2);

        rig.internet.reconnect();
        rig.run_for(2 * DAY).await;
        assert_eq!(rig.internet.remote.connections(), 0);
    }

    async fn a_greylisted_message_waits_long_enough_and_is_delivered_once(store) {
        let rig = ServerRig::start(store).await;
        let offers = AtomicUsize::new(0);
        rig.internet.remote.answer_messages(move |_| {
            (offers.fetch_add(1, Ordering::SeqCst) == 0).then(greylisted)
        });
        let id = rig.accept("greylisted", &[RECIPIENT]).await;
        rig.run_until_quiet().await;
        let attempts = rig.attempts_of(id).await;
        assert_eq!(types_of(&attempts), [MessageEventType::Deferred, MessageEventType::Delivered]);
        let waited = wait_before(&attempts, 1);
        assert!((5 * MINUTE..=5 * MINUTE + 30 * SECOND).contains(&waited), "{waited:?}");
        assert_eq!(rig.internet.remote.only_message().recipients, [RECIPIENT]);
    }

    async fn every_recipient_of_a_message_ends_in_its_own_state(store) {
        let rig = ServerRig::start(store).await;
        rig.internet.remote.answer_recipients(|recipient| match recipient.split('@').next() {
            Some("gone") => Some(no_such_user()),
            Some("busy") => Some(mailbox_busy()),
            _ => None,
        });
        let (gone, busy) = ("gone@dest.example", "busy@dest.example");
        let id = rig.accept("mixed", &[RECIPIENT, gone, busy]).await;
        rig.run_until_quiet().await;
        let expected = BTreeMap::from([
            (RECIPIENT.to_owned(), MessageEventType::Delivered),
            (gone.to_owned(), MessageEventType::Bounced),
            (busy.to_owned(), MessageEventType::Expired),
        ]);
        assert_eq!(rig.final_states_of(id).await, expected);
        assert_eq!(only(rig.internet.deliveries()).recipients, [RECIPIENT]);
        assert_eq!((rig.notices_about(gone), rig.notices_about(busy)), (1, 1));
        assert_eq!(rig.internet.notices().len(), 2);
        assert!(rig.is_suppressed(&rig.acme, gone).await);
        assert!(!rig.is_suppressed(&rig.acme, busy).await);

        let connections = rig.internet.remote.connections();
        let again = rig.accept("again", &[gone]).await;
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(again).await, Some(MessageEventType::Suppressed));
        assert_eq!(rig.internet.remote.connections(), connections);
    }

    async fn only_a_message_that_may_have_arrived_is_flagged(store) {
        let loses_answers = Arc::new(AtomicBool::new(true));
        let loses = Arc::clone(&loses_answers);
        let internet = Internet::losing_answers(move || loses.load(Ordering::SeqCst)).await;
        let rig = World::around(store, internet).await.start().await;
        let cut = "cut@dest.example";
        let id = rig.accept("cut", &[cut]).await;
        rig.settle().await;
        assert_eq!((rig.arrivals_of(cut), rig.internet.lost_answers()), (1, 1));
        assert!(rig.is_flagged(id).await);

        loses_answers.store(false, Ordering::SeqCst);
        let refused = "refused@dest.example";
        rig.internet.remote.answer_recipients(move |recipient| (recipient == refused).then(temporary_refusal));
        let refused_id = rig.accept("refused", &[refused]).await;
        rig.run_for(2 * HOUR).await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Delivered));
        assert_eq!(rig.arrivals_of(cut), 2);
        assert!(rig.is_flagged(id).await);
        assert!(!rig.is_flagged(refused_id).await);
    }

    async fn a_message_claimed_by_a_server_that_vanished_is_sent_after_its_lease(store) {
        let rig = ServerRig::start(store).await;
        rig.runtime.outbound.delivery.quiesce(SECOND).await.expect("the leases are released");
        let id = rig.accept("orphan", &[RECIPIENT]).await;
        let claimed = rig.queue.claim("vanished", 10, rig.now(), 15 * MINUTE).await.expect("the queue is readable");
        assert_eq!(claimed.len(), 1);
        rig.runtime.outbound.delivery.resume();
        rig.pass(14 * MINUTE);
        rig.runtime.outbound.delivery.wake();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rig.internet.remote.connections(), 0);

        rig.pass(2 * MINUTE);
        rig.runtime.outbound.delivery.wake();
        rig.until_final(id).await;
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Delivered));
        assert_eq!(rig.arrivals_of(RECIPIENT), 1);
        let events = rig.event_types(&rig.acme, id).await;
        let flags = events.iter().filter(|event| **event == MessageEventType::PossibleDuplicate).count();
        assert_eq!(flags, 1, "{events:?}");
    }

    async fn a_pause_keeps_the_place_on_the_ladder(store) {
        let rig = ServerRig::always_deferred(store).await;
        let id = rig.accept("paused", &[RECIPIENT]).await;
        for _ in 0..2 {
            assert!(rig.step().await);
        }

        rig.settle().await;
        assert_eq!(rig.attempts_of(id).await.len(), 3);
        rig.internet.accept_everything();
        rig.internet.remote.message_gate().close();
        assert!(rig.step().await);
        rig.internet.remote.message_gate().reached().await;
        let delivery = &rig.runtime.outbound.delivery;
        delivery.quiesce(Duration::from_millis(200)).await.expect("the attempt is given up");
        rig.internet.defer_the_destination();
        rig.internet.remote.message_gate().open();
        assert_eq!(delivery.pending_groups(), 0);
        assert_eq!(rig.attempts_of(id).await.len(), 3);
        assert!(rig.is_flagged(id).await);

        let offered = rig.internet.remote.offered_messages();
        rig.pass(3 * HOUR);
        delivery.wake();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rig.internet.remote.offered_messages(), offered);

        delivery.resume();
        rig.settle().await;
        assert_eq!(rig.attempts_of(id).await[3].at, rig.now());
        assert!(rig.step().await);
        rig.settle().await;
        let attempts = rig.attempts_of(id).await;
        assert_eq!(attempts.len(), 5);
        follows(wait_before(&attempts, 4), planned_wait(4), "the first retry after a pause");
    }

    async fn restarts_do_not_disturb_the_ladder(store) {
        let mut rig = ServerRig::always_deferred(store).await;
        let id = rig.accept("restarts", &[RECIPIENT]).await;
        let mut restarts = 0;
        for step in 1_usize.. {
            if !rig.step().await {
                break;
            }

            if step.is_multiple_of(5) {
                rig.settle().await;
                rig = rig.restart().await;
                restarts += 1;
            }
        }

        assert!(restarts >= 5, "{restarts} restarts");
        let attempts = rig.attempts_of(id).await;
        for index in 1..attempts.len() - 1 {
            follows(wait_before(&attempts, index), planned_wait(index), &format!("retry {index}"));
        }

        is_a_full_ladder(attempts.len());
        assert_eq!(attempts.last().map(|attempt| attempt.event_type), Some(MessageEventType::Expired));
        assert_eq!((rig.notices_about(RECIPIENT), rig.internet.notices().len()), (1, 1));
        assert_eq!(rig.all_messages().await.len(), 2);
    }

    async fn two_workers_that_give_up_the_same_message_send_one_notice(store) {
        let rig = ServerRig::always_deferred(store).await;
        let submitted_at = rig.now();
        let id = rig.accept("given up twice", &[RECIPIENT]).await;
        rig.at_the_last_attempt(submitted_at).await;
        let gate = rig.internet.remote.message_gate();
        gate.close();
        assert!(rig.step().await);
        gate.reached().await;
        rig.pass(16 * MINUTE);
        rig.runtime.outbound.delivery.wake();
        rig.until_final(id).await;
        gate.open();
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Expired));
        assert_eq!((rig.notices_about(RECIPIENT), rig.internet.notices().len()), (1, 1));
        assert_eq!(rig.all_messages().await.len(), 2);
        assert_eq!(rig.count_of(StatCounter::Expired).await, 1);
    }

    async fn many_messages_with_different_fates_each_end_once_and_every_failure_is_reported_once(store) {
        let rig = ServerRig::start(store).await;
        let answers = Answers::default();
        rig.internet.remote.answer_recipients(move |recipient| answers.to(recipient));
        let seed = accelerated::seed(20_261_012);
        let mut random = Random::new(seed);
        let mut plan: Vec<(Uuid, String, Fate)> = Vec::new();
        for number in 0..accelerated::scaled(24) {
            let fates: Vec<_> = (0..random.in_range(1..4)).map(|_| Fate::any(&mut random)).collect();
            let name = |(index, fate): (usize, &Fate)| format!("{}-{number}-{index}@dest.example", fate.name());
            let recipients: Vec<_> = fates.iter().enumerate().map(name).collect();
            let addresses: Vec<_> = recipients.iter().map(String::as_str).collect();
            let id = rig.accept(&format!("mixed-{number}"), &addresses).await;
            plan.extend(recipients.into_iter().zip(fates).map(|(recipient, fate)| (id, recipient, fate)));
            rig.settle().await;
            rig.pass(MINUTE * u32::try_from(random.in_range(1..120)).expect("a small number"));
            rig.runtime.outbound.delivery.wake();
        }

        rig.run_until_quiet().await;
        rig.run_for(3 * DAY).await;
        for (id, recipient, fate) in &plan {
            let state = rig.final_states_of(*id).await.get(recipient).copied();
            assert_eq!(state, Some(fate.final_state()), "{recipient} (seed {seed})");
            let arrivals = usize::from(fate.final_state() == MessageEventType::Delivered);
            assert_eq!(rig.arrivals_of(recipient), arrivals, "{recipient} (seed {seed})");
            assert_eq!(rig.notices_about(recipient), 1 - arrivals, "{recipient} (seed {seed})");
        }

        let planned = |state| plan.iter().filter(|(_, _, fate)| fate.final_state() == state).count();
        let counted = async |counter| usize::try_from(rig.count_of(counter).await).expect("not negative");
        assert_eq!(counted(StatCounter::HardBounce).await, planned(MessageEventType::Bounced));
        assert_eq!(counted(StatCounter::Expired).await, planned(MessageEventType::Expired));
    }
}

on_postgres_store! {
    async fn two_servers_on_one_database_expire_each_message_once(store) {
        let first = ServerRig::always_deferred(store).await;
        let second = first.twin().await.start().await;
        let recipients: Vec<_> = (0..6).map(|number| format!("rcpt{number}@dest.example")).collect();
        let mut messages = Vec::new();
        for recipient in &recipients {
            messages.push(first.accept("shared", &[recipient]).await);
        }

        let are_idle = async || first.is_idle().await && second.is_idle().await;
        loop {
            eventually("both servers have nothing to do", are_idle).await;
            first.settle().await;
            second.settle().await;
            if !first.step().await {
                break;
            }

            second.runtime.outbound.delivery.wake();
        }

        for (id, recipient) in messages.into_iter().zip(&recipients) {
            assert_eq!(first.final_state_of(id).await, Some(MessageEventType::Expired));
            let attempts = first.attempts_of(id).await;
            assert!(attempts.windows(2).all(|pair| pair[0].at < pair[1].at), "{attempts:?}");
            is_a_full_ladder(attempts.len());
            assert_eq!(first.notices_about(recipient), 1, "{recipient}");
        }

        assert_eq!(first.internet.notices().len(), 6);
        second.statistics.flush().await.expect("the statistics are saved");
        assert_eq!(first.count_of(StatCounter::Expired).await, 6);
        second.shut_down().await;
    }
}

#[derive(Debug, Clone, Copy)]
enum Fate {
    Accepted,
    Greylisted,
    AcceptedAfter(usize),
    AlwaysBusy,
    Unknown,
}

impl Fate {
    fn any(random: &mut Random) -> Self {
        match random.below(10) {
            0..4 => Self::Accepted,
            4 => Self::Greylisted,
            5..7 => Self::AcceptedAfter(random.in_range(1..12)),
            7 => Self::AlwaysBusy,
            _ => Self::Unknown,
        }
    }

    fn name(self) -> String {
        match self {
            Self::Accepted => "ok".to_owned(),
            Self::Greylisted => "grey".to_owned(),
            Self::AcceptedAfter(refusals) => format!("flaky{refusals}"),
            Self::AlwaysBusy => "never".to_owned(),
            Self::Unknown => "gone".to_owned(),
        }
    }

    fn of_name(name: &str) -> Self {
        match name {
            "grey" => Self::Greylisted,
            "never" => Self::AlwaysBusy,
            "gone" => Self::Unknown,
            _ => match name.strip_prefix("flaky") {
                Some(refusals) => Self::AcceptedAfter(refusals.parse().expect("a number of refusals")),
                None => Self::Accepted,
            },
        }
    }

    fn final_state(self) -> MessageEventType {
        match self {
            Self::Accepted | Self::Greylisted | Self::AcceptedAfter(_) => MessageEventType::Delivered,
            Self::AlwaysBusy => MessageEventType::Expired,
            Self::Unknown => MessageEventType::Bounced,
        }
    }
}

#[derive(Default)]
struct Answers {
    questions: Mutex<HashMap<String, usize>>,
}

impl Answers {
    fn to(&self, recipient: &str) -> Option<Reply> {
        let local_part = recipient.strip_suffix("@dest.example")?;
        let mut questions = self.questions.lock().unwrap_or_else(PoisonError::into_inner);
        let asked_before = questions.entry(recipient.to_owned()).or_default();
        let earlier = *asked_before;
        *asked_before += 1;
        match Fate::of_name(local_part.split('-').next().unwrap_or(local_part)) {
            Fate::Accepted => None,
            Fate::Greylisted => (earlier == 0).then(greylisted),
            Fate::AcceptedAfter(refusals) => (earlier < refusals).then(mailbox_busy),
            Fate::AlwaysBusy => Some(mailbox_busy()),
            Fate::Unknown => Some(no_such_user()),
        }
    }
}
