use std::time::Duration;

use eggmail_core::ids;
use eggmail_server::startup::gate::{self, StartMode};
use eggmail_server::storage_switch::{StorageSwitch as _, SwitchMode, SwitchRequest, SwitchTarget};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use uuid::Uuid;

use crate::action_rig::eventually;
use crate::runtime_rig::{RECIPIENT, ServerRig, World};
use crate::stores::{MINUTE, SECOND, START};

const PASSPHRASE: &str = "correct horse battery";

impl World {
    pub(crate) fn ready_to_switch(self) -> Self {
        let bundles = self.directory().join("bundles").display().to_string();
        self.with_settings(&[("Switch:BundleDirectory", &bundles), ("Switch:QuiesceTimeoutSeconds", "1")])
    }
}

impl ServerRig {
    pub(crate) async fn switch_away(&self) {
        let directory = self.directory().join("target").display().to_string();
        let request = SwitchRequest {
            target: SwitchTarget::Sqlite { directory },
            mode: SwitchMode::Quiesce,
            includes_queue: true,
            includes_history: true,
        };
        self.runtime.backend_switch.start(request, PASSPHRASE.to_owned()).await.expect("the switch starts");
        self.until_the_switch_is("verified").await;
    }

    pub(crate) async fn call_the_switch_off(&self) {
        self.runtime.backend_switch.roll_back().await.expect("the switch is called off");
    }

    async fn until_the_switch_is(&self, state: &str) {
        let is_there = async || {
            let status = self.runtime.backend_switch.status().await.expect("the status is readable");
            assert_ne!(status.state, "failed", "{:?}", status.error);
            status.state == state
        };
        eventually(state, is_there).await;
    }

    async fn works_normally(&self) {
        assert_eq!(self.greeting("submission").await, 220);
        assert!(self.runtime.mail_gate.is_open());
        assert!(!self.runtime.outbound.delivery.is_paused());
        assert!(!self.transfer.gate().is_closed());
    }

    async fn accepts_nothing(&self) {
        assert_eq!(self.greeting("submission").await, 421);
        assert!(!self.runtime.mail_gate.is_open());
    }

    async fn write_state(&self, switch_id: Uuid, stage: SwitchStage) {
        let state = SwitchState { switch_id, role: SwitchRole::Source, stage, updated_at: START, detail: None };
        self.transfer.set_state(&state).await.expect("the state is written");
    }

    async fn follow_the_state(&self) {
        let state = self.transfer.state().await.expect("the state is readable");
        let followed = self.runtime.switch_control.follow(state.as_ref(), Duration::from_millis(200)).await;
        followed.expect("the state is followed");
    }
}

on_both_stores! {
    async fn a_switch_stops_the_whole_server_and_calling_it_off_starts_it_again(store) {
        let rig = World::new(store).await.ready_to_switch().start().await;
        rig.works_normally().await;
        rig.switch_away().await;
        rig.accepts_nothing().await;
        assert!(rig.runtime.outbound.delivery.is_paused());
        assert!(rig.transfer.gate().is_closed());

        rig.call_the_switch_off().await;
        rig.works_normally().await;
        let id = rig.submit("after the switch", &[RECIPIENT]).await;
        rig.settle().await;
        assert!(rig.final_state_of(id).await.is_some());
    }

    async fn a_state_written_by_the_command_is_followed(store) {
        let rig = ServerRig::start(store).await;
        let switch_id = ids::new_id();
        rig.write_state(switch_id, SwitchStage::Draining).await;
        rig.follow_the_state().await;
        rig.accepts_nothing().await;
        assert!(!rig.runtime.outbound.delivery.is_paused(), "a drain goes on delivering");

        rig.write_state(switch_id, SwitchStage::Fenced).await;
        rig.follow_the_state().await;
        rig.accepts_nothing().await;
        assert!(rig.runtime.outbound.delivery.is_paused());
        let announced = format!("backend switch {switch_id}: this instance is fenced");
        assert!(rig.logged().iter().any(|line| line.contains(&announced)), "{:?}", rig.logged());

        rig.write_state(switch_id, SwitchStage::Active).await;
        rig.follow_the_state().await;
        rig.works_normally().await;
    }

    async fn a_fenced_server_never_takes_mail_again_by_itself(store) {
        let world = World::new(store).await;
        let rig = world.in_mode(StartMode::Fenced).start().await;
        rig.accepts_nothing().await;
        let switch_id = ids::new_id();
        rig.write_state(switch_id, SwitchStage::Quiescing).await;
        rig.follow_the_state().await;
        rig.write_state(switch_id, SwitchStage::Active).await;
        rig.follow_the_state().await;
        rig.accepts_nothing().await;
    }

    async fn a_server_that_restarts_during_a_drain_finishes_the_queue_without_taking_mail(store) {
        let rig = ServerRig::start(store).await;
        rig.internet.disconnect();
        let id = rig.submit("before the drain", &[RECIPIENT]).await;
        rig.settle().await;
        rig.write_state(ids::new_id(), SwitchStage::Draining).await;
        let world = rig.stop().await;
        let start = gate::decide(&world.transfer, &*world.clock, &*world.log).await.expect("the gate decides");
        assert_eq!(start.mode, StartMode::Draining);

        world.internet.reconnect();
        let rig = world.in_mode(start.mode).start().await;
        rig.accepts_nothing().await;
        rig.pass(2 * MINUTE);
        rig.runtime.outbound.delivery.wake();
        rig.until_final(id).await;
        rig.settle().await;
        rig.runtime.switch_watcher.look().await.expect("the drain goes on");
        let state = rig.transfer.state().await.expect("the state is readable").expect("the switch is stored");
        assert_eq!((state.role, state.stage), (SwitchRole::Source, SwitchStage::Fenced));
    }

    async fn a_delivery_cut_off_by_a_switch_is_flagged(store) {
        let rig = ServerRig::start(store).await;
        let gate = rig.internet.remote.message_gate();
        gate.close();
        let id = rig.submit("cut off", &[RECIPIENT]).await;
        gate.reached().await;
        rig.runtime.outbound.delivery.quiesce(SECOND / 5).await.expect("the attempt is given up");
        gate.open();
        assert!(rig.is_flagged(id).await);
        assert_eq!(rig.final_state_of(id).await, None);
        rig.runtime.outbound.delivery.resume();
        rig.until_final(id).await;
        assert_eq!(rig.internet.remote.messages_to(RECIPIENT).last().map(|message| message.recipients.len()), Some(1));
    }
}
