use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_storage::records::InboundActionState;
use tokio::task::JoinHandle;

use crate::action_rig::{Receiver, eventually};
use crate::inbound_rig::{Mail, SENDER, SUPPORT};
use crate::runtime_rig::{ServerRig, World};
use crate::smtp_attempts::{Attempt, attempt, try_to_connect};
use crate::stores::HOUR;

const PAUSE_BEFORE_ANOTHER_TRY: Duration = Duration::from_millis(10);

struct Sent {
    subject: String,
    message: String,
    doubtful_attempts: usize,
}

struct InboundSenders {
    server: Arc<Mutex<SocketAddr>>,
    acknowledged: Arc<AtomicUsize>,
    work: Vec<JoinHandle<Vec<Sent>>>,
}

impl InboundSenders {
    fn start(server: SocketAddr, senders: usize, messages_each: usize) -> Self {
        let server = Arc::new(Mutex::new(server));
        let acknowledged = Arc::new(AtomicUsize::new(0));
        let work = (0..senders).map(|sender| {
            let (server, acknowledged) = (Arc::clone(&server), Arc::clone(&acknowledged));
            tokio::spawn(async move {
                let mut sent = Vec::new();
                for number in 0..messages_each {
                    let subject = format!("inbound-{sender}-{number}");
                    let message = Mail { subject: &subject, body: &subject, ..Mail::default() }.text();
                    let doubtful_attempts = send_until_acknowledged(&server, &message).await;
                    acknowledged.fetch_add(1, Ordering::SeqCst);
                    sent.push(Sent { subject, message, doubtful_attempts });
                }

                sent
            })
        });
        let work = work.collect();
        Self { server, acknowledged, work }
    }

    fn go_on_with(&self, server: SocketAddr) {
        *self.server.lock().unwrap_or_else(PoisonError::into_inner) = server;
    }

    async fn until_acknowledged(&self, messages: usize) {
        let is_enough = async || self.acknowledged.load(Ordering::SeqCst) >= messages;
        eventually("enough messages are acknowledged", is_enough).await;
    }

    async fn finished(self) -> Vec<Sent> {
        let mut sent = Vec::new();
        for sender in self.work {
            sent.extend(sender.await.expect("a sender ends cleanly"));
        }

        sent
    }
}

async fn send_until_acknowledged(server: &Mutex<SocketAddr>, message: &str) -> usize {
    let mut doubtful_attempts = 0;
    loop {
        let address = *server.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(mut client) = try_to_connect(address).await {
            match attempt(&mut client, SENDER, &[SUPPORT], message).await {
                Attempt::Acknowledged => return doubtful_attempts,
                Attempt::Refused(reply) => {
                    assert!(reply.is_transient_failure(), "{reply}");
                    doubtful_attempts += 1;
                }
                Attempt::CutOff { may_have_arrived } => doubtful_attempts += usize::from(may_have_arrived),
            }
        }

        tokio::time::sleep(PAUSE_BEFORE_ANOTHER_TRY).await;
    }
}

impl World {
    async fn holds_every_message_whole_and_as_often_as_explained(&self, sent: &[Sent]) {
        let mut stored: HashMap<String, Vec<_>> = HashMap::new();
        for message in self.everything_received(&self.acme).await {
            stored.entry(message.subject.clone().unwrap_or_default()).or_default().push(message);
        }

        assert_eq!(stored.len(), sent.len());
        for Sent { subject, message, doubtful_attempts } in sent {
            let copies = stored.get(subject).unwrap_or_else(|| panic!("{subject} was acknowledged and lost"));
            let most = 1 + doubtful_attempts;
            assert!(copies.len() <= most, "{subject} is stored {} times, at most {most} are explained", copies.len());
            for copy in copies {
                assert!(self.received_raw(copy).await.ends_with(message), "{subject} is not complete");
            }
        }
    }
}

impl ServerRig {
    async fn until_every_action_is_done(&self) {
        self.pass(HOUR);
        let are_done = async || {
            let messages = self.everything_received(&self.acme).await;
            messages.iter().all(|message| message.action_state == InboundActionState::Done)
        };
        eventually("every action is done", are_done).await;
    }
}

async fn receive_across_a_restart(world: World, restart: impl AsyncFnOnce(ServerRig) -> World) {
    let receiver = Receiver::start().await;
    let rig = world.calling(&receiver).await.start().await;
    let senders = InboundSenders::start(rig.listener("bounce"), 6, 20);
    senders.until_acknowledged(40).await;
    let rig = restart(rig).await.start().await;
    senders.go_on_with(rig.listener("bounce"));
    let sent = senders.finished().await;
    assert_eq!(sent.len(), 120);
    rig.until_every_action_is_done().await;
    rig.holds_every_message_whole_and_as_often_as_explained(&sent).await;
    assert!(rig.internet.remote.messages().is_empty());
}

on_both_stores! {
    async fn mail_acknowledged_before_a_crash_is_kept_and_its_actions_are_carried_out(store) {
        receive_across_a_restart(World::receiving(store).await, async |rig: ServerRig| rig.crash().await).await;
    }

    async fn a_restart_in_the_middle_of_traffic_loses_nothing(store) {
        receive_across_a_restart(World::receiving(store).await, async |rig: ServerRig| rig.stop().await).await;
    }
}

on_postgres_store! {
    async fn a_lost_database_connection_is_a_temporary_failure_and_never_a_lost_message(store) {
        let database = store.database.clone().expect("a PostgreSQL database");
        let rig = World::receiving(store).await.storing_everything().await.start().await;
        let senders = InboundSenders::start(rig.listener("bounce"), 4, 20);
        let cut_connections = format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{}'",
            database.name()
        );
        for round in 1..=5 {
            senders.until_acknowledged(round * 12).await;
            database.run_on_server(&cut_connections).await;
        }

        let sent = senders.finished().await;
        assert_eq!(sent.len(), 80);
        let rig = rig.restart().await;
        rig.holds_every_message_whole_and_as_often_as_explained(&sent).await;
    }
}
