use std::time::Duration;

use eggmail_policy::{CircuitState, HealthKey, ReplicaShare, ThrottleSignal};
use eggmail_server::tls_reports::COMPLETION_GRACE;
use eggmail_testkit::{Random, RawSmtpClient, accelerated};
use serde_json::json;

use crate::action_rig::eventually;
use crate::chaos_rig::{HASTY_DELIVERY, PlannedMessage, Senders, let_time_pass};
use crate::runtime_rig::{Internet, RECIPIENT, SUBMITTER_PASSWORD, ServerRig, World, sign_in_command, subject_of};
use crate::stores::{DAY, SECOND, only, together};
use crate::tls_reports::attached_report;

const BUSY_DESTINATION: &str = "big.example";

impl ServerRig {
    async fn start_another(&self) -> Self {
        self.twin().await.start().await
    }

    async fn coordinate(&self) {
        let replicas = self.runtime.outbound.replicas.as_ref().expect("replicas share this database");
        replicas.run_once().await.expect("the replicas are in touch");
    }

    async fn leave_the_replicas(&self) {
        self.runtime.outbound.replicas.as_ref().expect("replicas share this database").leave().await;
    }

    fn connection_ceiling(&self) -> u32 {
        let throttle = &self.runtime.outbound.throttle;
        drop(throttle.acquire(BUSY_DESTINATION).expect("a free connection"));
        throttle.snapshot(BUSY_DESTINATION).expect("a tracked destination").ceiling.connections
    }

    fn message_rate(&self) -> f64 {
        let snapshot = self.runtime.outbound.throttle.snapshot(BUSY_DESTINATION);
        snapshot.expect("a tracked destination").limits.messages_per_minute
    }

    async fn ready_to_sign_in(&self) -> RawSmtpClient {
        let mut client = self.connect("submission").await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("an encrypted connection");
        client.ehlo().await;
        client
    }

    async fn is_refused_with(&self, password: &str) {
        self.ready_to_sign_in().await.command(&sign_in_command(password), 535).await;
    }

    async fn is_locked_out(&self) {
        self.ready_to_sign_in().await.command(&sign_in_command(SUBMITTER_PASSWORD), 454).await;
    }

    async fn first_column_of(&self, sql: &str) -> Vec<String> {
        let database = self.database.as_ref().expect("a PostgreSQL store");
        let rows = database.connect().await.query(sql, &[]).await.expect("the query runs");
        rows.iter().map(|row| row.get(0)).collect()
    }

    async fn registered_replicas(&self) -> usize {
        self.first_column_of("SELECT replica_name FROM replica_heartbeat").await.len()
    }
}

async fn fail_to_sign_in(servers: [&ServerRig; 2], times: usize) {
    together((0..times).map(|number| servers[number % 2].is_refused_with("wrong password"))).await;
}

on_postgres_store! {
    async fn replicas_find_each_other_and_share_the_destination_ceilings(store) {
        let first = ServerRig::start(store).await;
        assert_eq!(first.runtime.outbound.throttle.share(), ReplicaShare::ALONE);
        assert_eq!(first.connection_ceiling(), 16);

        let second = first.start_another().await;
        first.coordinate().await;
        let mut shares = [&first, &second].map(|rig| rig.runtime.outbound.throttle.share());
        shares.sort_by_key(|share| share.index);
        assert_eq!(shares, [0, 1].map(|index| ReplicaShare { index, count: 2 }));
        assert_eq!([first.connection_ceiling(), second.connection_ceiling()], [8, 8]);
        assert_eq!(first.registered_replicas().await, 2);

        second.shut_down().await;
        first.coordinate().await;
        assert_eq!(first.runtime.outbound.throttle.share(), ReplicaShare::ALONE);
        assert_eq!(first.connection_ceiling(), 16);
        assert_eq!(first.registered_replicas().await, 1);
    }

    async fn a_replica_that_left_can_come_back(store) {
        let first = ServerRig::start(store).await;
        let second = first.start_another().await;
        second.leave_the_replicas().await;
        first.coordinate().await;
        assert_eq!(first.connection_ceiling(), 16);
        second.coordinate().await;
        first.coordinate().await;
        assert_eq!([first.connection_ceiling(), second.connection_ceiling()], [8, 8]);
    }

    async fn a_slow_destination_and_a_dead_server_are_known_to_every_replica(store) {
        let first = ServerRig::start(store).await;
        let second = first.start_another().await;
        first.coordinate().await;
        for rig in [&first, &second] {
            rig.connection_ceiling();
        }

        let rate = second.message_rate();
        let dead = HealthKey::mx_host("mx.down.example");
        first.runtime.outbound.throttle.report(BUSY_DESTINATION, ThrottleSignal::Throttled);
        for _ in 0..5 {
            first.runtime.outbound.health.report_failure(&dead);
        }

        assert_eq!(second.runtime.outbound.health.state(&dead), CircuitState::Closed);
        first.coordinate().await;
        second.coordinate().await;
        assert!((second.message_rate() - rate / 2.0).abs() < 1.0, "{} after {rate}", second.message_rate());
        let retry_times = [&first, &second].map(|rig| match rig.runtime.outbound.health.state(&dead) {
            CircuitState::Open { retry_at } => retry_at,
            other => panic!("the server is not avoided: {other:?}"),
        });
        assert!((retry_times[0] - retry_times[1]).abs() <= Duration::from_secs(2), "{retry_times:?}");
        assert!(second.runtime.outbound.health.admit(&dead).is_rejected());
    }

    async fn failed_sign_ins_are_counted_over_all_replicas(store) {
        let first = ServerRig::start(store).await;
        let second = first.start_another().await;
        assert!(first.runtime.intake.throttle.is_shared() && second.runtime.intake.throttle.is_shared());
        fail_to_sign_in([&first, &second], 9).await;
        second.sign_in().await;

        fail_to_sign_in([&first, &second], 10).await;
        first.is_locked_out().await;
        second.is_locked_out().await;
    }

    async fn the_shared_sign_in_failures_do_not_name_who_failed(store) {
        let rig = ServerRig::start(store).await;
        rig.is_refused_with("wrong password").await;
        let digests = rig.first_column_of("SELECT DISTINCT key_digest FROM auth_failure").await;
        assert!(digests.len() >= 2, "{digests:?}");
        let is_digest = |text: &String| text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
        assert!(digests.iter().all(is_digest), "{digests:?}");
        let plain = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, b"127.0.0.1");
        let plain = eggmail_core::hex::encode(plain.as_ref());
        assert!(!digests.iter().any(|digest| digest.eq_ignore_ascii_case(&plain)), "{digests:?}");
    }

    async fn the_tls_sessions_of_all_replicas_are_in_one_report(store) {
        let internet = Internet::offering_start_tls().await;
        internet.dns.txt("_smtp._tls.dest.example", "v=TLSRPTv1; rua=mailto:tlsrpt@dest1.example");
        internet.publish_the_certificate();
        let one_message_per_session = [("Delivery:Throttle:MaxMessagesPerConnection", "1")];
        let first = World::around(store, internet).await.with_settings(&one_message_per_session).start().await;
        let replicas = [first.start_another().await, first.start_another().await, first];
        for (index, replica) in replicas.iter().enumerate() {
            for number in 0..=index {
                replica.submit(&format!("message {number} of {index}"), &[RECIPIENT]).await;
            }
        }

        for replica in &replicas {
            replica.settle().await;
        }

        assert_eq!(replicas[0].internet.remote.messages_to(RECIPIENT).len(), 6);
        let reporting = replicas.each_ref().map(|rig| {
            rig.runtime.outbound.tls_reporting.as_ref().expect("reports are on")
        });
        for replica in reporting {
            replica.journal.flush().await.expect("the counters are saved");
        }

        let midnight = replicas[0].now().replace_time(time::Time::MIDNIGHT) + DAY;
        replicas[0].move_to(midnight + COMPLETION_GRACE).await;
        let sent = together(reporting.into_iter().map(|replica| replica.sender.run_once())).await;
        let sent: usize = sent.into_iter().map(|sent| sent.expect("the reports are sent")).sum();
        assert_eq!(sent, 1);
        eventually("the report arrives", async || {
            !replicas[0].internet.remote.messages_to("tlsrpt@dest1.example").is_empty()
        })
        .await;
        let message = only(replicas[0].internet.remote.messages_to("tlsrpt@dest1.example"));
        let (_, report) = attached_report(&message.body);
        assert_eq!(report["policies"][0]["summary"]["total-successful-session-count"], json!(6), "{report}");

        for replica in reporting {
            assert_eq!(replica.sender.run_once().await.expect("the reports are sent"), 0);
        }

        let today = midnight.date().to_julian_day().into();
        let old = replicas[0].config.tls_report_buckets(today, 10).await.expect("the counters are readable");
        assert!(old.iter().all(|bucket| bucket.policy_domain != "dest.example"), "{old:?}");
    }

    async fn two_replicas_with_short_leases_lose_nothing_on_a_bad_day(store) {
        let seed = accelerated::seed(6_300);
        let mut random = Random::new(seed);
        let internet = Internet::losing_one_answer_in(25, seed + 2).await;
        internet.misbehave(seed + 1);
        internet.remote.delay_answers(|message| {
            let is_slow = subject_of(message).rsplit('-').next().is_some_and(|number| number.ends_with('5'));
            if is_slow { Duration::from_secs(4) } else { Duration::ZERO }
        });
        let world = World::around(store, internet).await.with_settings(&HASTY_DELIVERY);
        let first = world.with_settings(&[("Delivery:ClaimLease", "00:00:01")]).start().await;
        let second = first.start_another().await;
        let _time = let_time_pass(&first.clock, Duration::from_millis(20), Duration::from_millis(20));
        let addresses: [_; 8] = std::array::from_fn(|number| {
            if number % 2 == 0 { first.listener("submission") } else { second.listener("submission") }
        });
        let messages = PlannedMessage::many(accelerated::scaled(90), &mut random);
        let sent = Senders::start(messages, &addresses).all_acknowledged().await;
        first.until_the_queue_is_empty().await;
        first.nothing_was_lost_and_every_duplicate_is_flagged(&sent, seed).await;
    }

    async fn a_message_taken_over_from_a_slow_replica_has_one_result_and_a_flag(store) {
        let first = World::new(store).await.with_settings(&[("Delivery:ClaimLease", "00:00:01")]).start().await;
        let gate = first.internet.remote.message_gate();
        gate.close();
        let id = first.submit("slow", &[RECIPIENT]).await;
        gate.reached().await;
        let second = first.start_another().await;
        first.pass(2 * SECOND);
        second.runtime.outbound.delivery.wake();
        let is_offered_again = async || first.internet.remote.offered_messages() == 2;
        eventually("the other replica takes over", is_offered_again).await;
        gate.open();
        first.until_final(id).await;
        for rig in [&first, &second] {
            rig.settle().await;
        }

        assert_eq!(first.final_states_of(id).await.len(), 1);
        assert!(first.is_flagged(id).await);
    }
}
