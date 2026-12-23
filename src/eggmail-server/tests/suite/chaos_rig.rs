use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_storage::records::{MessageEventType, QueueStatistics};
use eggmail_testkit::{ManualClock, Random};
use tokio::task::JoinHandle;

use crate::action_rig::eventually;
use crate::runtime_rig::{Internet, SENDER, World, greylisted, mailbox_busy, message_about, no_such_user, subject_of};
use crate::smtp_attempts::{Attempt, attempt, try_to_sign_in};

const LOOKS_AT_AN_EMPTY_QUEUE: usize = 10;

pub(crate) const HASTY_DELIVERY: [(&str, &str); 6] = [
    ("Delivery:RetryDelays:0", "00:00:00.100"),
    ("Delivery:RetryDelays:1", "00:00:00.200"),
    ("Delivery:Throttle:MaxConnections", "8"),
    ("Delivery:Throttle:InitialConnections", "8"),
    ("Delivery:Workers", "8"),
    ("Smtp:MaxConnectionsPerIp", "100"),
];

#[derive(Debug, Clone)]
pub(crate) struct PlannedMessage {
    pub(crate) subject: String,
    pub(crate) recipients: BTreeSet<String>,
}

impl PlannedMessage {
    pub(crate) fn any(subject: String, random: &mut Random) -> Self {
        let count = random.in_range(1..4);
        let mut recipients = BTreeSet::new();
        while recipients.len() < count {
            let name = if random.chance(12) { "gone" } else { "user" };
            recipients.insert(format!("{name}{}@dest{}.example", random.below(1000), random.in_range(1..4)));
        }

        Self { subject, recipients }
    }

    pub(crate) fn many(count: usize, random: &mut Random) -> Vec<Self> {
        (0..count).map(|number| Self::any(format!("chaos-{number}"), random)).collect()
    }
}

fn is_unknown(recipient: &str) -> bool {
    recipient.starts_with("gone")
}

pub(crate) struct PassingTime(JoinHandle<()>);

impl Drop for PassingTime {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn let_time_pass(clock: &Arc<ManualClock>, step: Duration, every: Duration) -> PassingTime {
    let clock = Arc::clone(clock);
    PassingTime(tokio::spawn(async move {
        loop {
            tokio::time::sleep(every).await;
            clock.advance(step);
        }
    }))
}

impl Internet {
    pub(crate) fn misbehave(&self, seed: u64) {
        let dice = Arc::new(Mutex::new(Random::new(seed)));
        let is_one_in = move |chances: usize| dice.lock().unwrap_or_else(PoisonError::into_inner).chance(chances);
        let is_busy = is_one_in.clone();
        self.remote.answer_recipients(move |recipient| {
            if is_unknown(recipient) { Some(no_such_user()) } else { is_busy(10).then(mailbox_busy) }
        });
        self.remote.answer_messages(move |_| is_one_in(12).then(greylisted));
    }
}

pub(crate) struct Senders {
    waiting: Arc<Mutex<VecDeque<PlannedMessage>>>,
    acknowledged: Arc<Mutex<Vec<PlannedMessage>>>,
    count: Arc<AtomicUsize>,
    work: Vec<JoinHandle<()>>,
}

impl Senders {
    pub(crate) fn start(messages: Vec<PlannedMessage>, addresses: &[SocketAddr]) -> Self {
        let waiting = Arc::new(Mutex::new(VecDeque::from(messages)));
        let acknowledged = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let work = addresses.iter().map(|address| {
            let (address, waiting) = (*address, Arc::clone(&waiting));
            let (acknowledged, count) = (Arc::clone(&acknowledged), Arc::clone(&count));
            tokio::spawn(async move {
                let Some(mut client) = try_to_sign_in(address).await else {
                    return;
                };
                loop {
                    let next = waiting.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
                    let Some(message) = next else {
                        return;
                    };
                    let recipients: Vec<_> = message.recipients.iter().map(String::as_str).collect();
                    let text = message_about(&message.subject, &recipients);
                    if !matches!(attempt(&mut client, SENDER, &recipients, &text).await, Attempt::Acknowledged) {
                        return;
                    }

                    acknowledged.lock().unwrap_or_else(PoisonError::into_inner).push(message);
                    count.fetch_add(1, Ordering::SeqCst);
                }
            })
        });
        let work = work.collect();
        Self { waiting, acknowledged, count, work }
    }

    pub(crate) async fn until_acknowledged(&self, messages: usize) {
        while self.count.load(Ordering::SeqCst) < messages && !self.work.iter().all(JoinHandle::is_finished) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    pub(crate) async fn finished(self) -> Vec<PlannedMessage> {
        for sender in self.work {
            sender.await.expect("a sender ends cleanly");
        }

        std::mem::take(&mut *self.acknowledged.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) async fn all_acknowledged(self) -> Vec<PlannedMessage> {
        let waiting = Arc::clone(&self.waiting);
        let acknowledged = self.finished().await;
        assert!(waiting.lock().unwrap_or_else(PoisonError::into_inner).is_empty(), "not everything was accepted");
        acknowledged
    }
}

impl World {
    pub(crate) async fn until_the_queue_is_empty(&self) {
        let mut looks = 0;
        let is_empty = async || {
            let QueueStatistics { queued, leased, deferred, .. } = self.queue_state().await;
            looks = if (queued, leased, deferred) == (0, 0, 0) { looks + 1 } else { 0 };
            tokio::time::sleep(Duration::from_millis(20)).await;
            looks >= LOOKS_AT_AN_EMPTY_QUEUE
        };
        eventually("the queue is empty", is_empty).await;
    }

    pub(crate) async fn nothing_was_lost_and_every_duplicate_is_flagged(&self, sent: &[PlannedMessage], seed: u64) {
        let mut arrivals: HashMap<(String, String), usize> = HashMap::new();
        for message in self.internet.deliveries() {
            let subject = subject_of(&message);
            for recipient in message.recipients {
                *arrivals.entry((subject.clone(), recipient)).or_default() += 1;
            }
        }

        let known: HashMap<_, _> = self
            .all_messages()
            .await
            .into_iter()
            .filter_map(|message| Some((message.subject?, message.message_id)))
            .collect();
        let mut unknown_recipients = BTreeSet::new();
        for PlannedMessage { subject, recipients } in sent {
            let what = format!("{subject} of seed {seed}");
            let message_id = *known.get(subject).unwrap_or_else(|| panic!("{what} was acknowledged and lost"));
            let states = self.final_states_of(message_id).await;
            let flagged = self.flagged_recipients_of(message_id).await;
            for recipient in recipients {
                let times = arrivals.get(&(subject.clone(), recipient.clone())).copied().unwrap_or_default();
                let state = states.get(recipient).copied();
                if is_unknown(recipient) {
                    let is_refused =
                        matches!(state, Some(MessageEventType::Bounced | MessageEventType::Suppressed));
                    assert!(is_refused && times == 0, "{what}: {recipient} is {state:?} and arrived {times} times");
                    unknown_recipients.insert(recipient);
                } else {
                    assert_eq!(state, Some(MessageEventType::Delivered), "{what}: {recipient}");
                    let is_explained = times == 1 || (times > 1 && flagged.contains(recipient));
                    assert!(is_explained, "{what}: {recipient} arrived {times} times");
                }
            }
        }

        assert!(unknown_recipients.is_empty() || !self.internet.notices().is_empty(), "no notice of seed {seed}");
        for recipient in unknown_recipients {
            assert!(self.is_suppressed(&self.acme, recipient).await, "{recipient} of seed {seed}");
        }
    }

    async fn flagged_recipients_of(&self, message_id: uuid::Uuid) -> HashSet<String> {
        let events = self.message_events(message_id).await.into_iter();
        let flags = events.filter(|event| event.event_type == MessageEventType::PossibleDuplicate);
        flags.filter_map(|event| event.recipient).collect()
    }
}
