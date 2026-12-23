use std::time::Duration;

use eggmail_testkit::{Random, accelerated};

use crate::chaos_rig::{HASTY_DELIVERY, PlannedMessage, Senders, let_time_pass};
use crate::runtime_rig::{Internet, World};
use crate::stores::MINUTE;

const CLAIM_LEASE: Duration = Duration::from_mins(15);

on_both_stores! {
    async fn a_bad_day_on_the_internet_loses_nothing(store) {
        let seed = accelerated::seed(4_100);
        let mut random = Random::new(seed);
        let internet = Internet::losing_one_answer_in(25, seed + 2).await;
        internet.misbehave(seed + 1);
        let rig = World::around(store, internet).await.with_settings(&HASTY_DELIVERY).start().await;
        let _time = let_time_pass(&rig.clock, Duration::from_millis(20), Duration::from_millis(20));
        let messages = PlannedMessage::many(accelerated::scaled(150), &mut random);
        let sent = Senders::start(messages, &[rig.listener("submission"); 8]).all_acknowledged().await;
        rig.until_the_queue_is_empty().await;
        rig.nothing_was_lost_and_every_duplicate_is_flagged(&sent, seed).await;
        assert!(rig.internet.lost_answers() > 0, "no answer was lost with seed {seed}");
    }

    async fn a_server_that_dies_again_and_again_loses_no_acknowledged_message(store) {
        let seed = accelerated::seed(8_800);
        let mut random = Random::new(seed);
        let internet = Internet::losing_one_answer_in(20, seed + 2).await;
        internet.misbehave(seed + 1);
        internet.remote.delay_answers(|_| Duration::from_millis(250));
        let mut rig = World::around(store, internet).await.with_settings(&HASTY_DELIVERY).start().await;
        let _time = let_time_pass(&rig.clock, Duration::from_secs(5), Duration::from_millis(40));
        let mut sent = Vec::new();
        for life in 0..=accelerated::scaled(3) {
            let is_last = life == accelerated::scaled(3);
            let subjects = (0..8).map(|number| format!("life-{life}-{number}"));
            let messages = subjects.map(|subject| PlannedMessage::any(subject, &mut random)).collect();
            let senders = Senders::start(messages, &[rig.listener("submission"); 2]);
            if is_last {
                sent.extend(senders.all_acknowledged().await);
                break;
            }

            senders.until_acknowledged(random.in_range(1..5)).await;
            rig.pass(MINUTE);
            let world = rig.crash().await;
            sent.extend(senders.finished().await);
            world.pass(CLAIM_LEASE + MINUTE);
            rig = world.start().await;
        }

        rig.until_the_queue_is_empty().await;
        assert!(sent.len() >= 8, "only {} messages were acknowledged with seed {seed}", sent.len());
        rig.nothing_was_lost_and_every_duplicate_is_flagged(&sent, seed).await;
    }
}
