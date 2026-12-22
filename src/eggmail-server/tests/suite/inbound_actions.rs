use std::collections::HashSet;
use std::time::Duration;

use eggmail_core::{LogLevel, ids};
use eggmail_server::inbound::actions::{ActionResult, ActionRunnerOptions};
use eggmail_storage::StorageError;
use eggmail_storage::records::{
    InboundActionKind, InboundActionState, InboundClaimLimits, InboundMessage, InboundMessageDraft, InboundRoute,
    Tenant,
};
use eggmail_testkit::LogEntry;
use eggmail_webhooks::WebhookOptions;
use serde_json::Value;

use crate::action_rig::{ActionRig, ActionSetup, RunnerLoop, catch_all, endpoint_of, eventually, simple_message};
use crate::inbound_rig::SUPPORT;
use crate::settings_rig::valid;
use crate::stores::{HOUR, MINUTE, START, TestStore, only};

const SECOND: Duration = Duration::from_secs(1);
const FIRST_RETRY: Duration = Duration::from_secs(10);
const PAST_EVERY_RETRY: Duration = Duration::from_mins(11);

async fn claimed_by(store: &TestStore, owner: &str) -> InboundMessage {
    let limits = InboundClaimLimits::default();
    let claimed = store.inbound.claim_actions(owner, 1, store.now(), MINUTE, &limits).await;
    only(claimed.expect("the actions can be claimed")).message
}

async fn set_enabled(store: &TestStore, tenant: &Tenant, enabled: bool) {
    let tenant = Tenant { enabled, ..tenant.clone() };
    store.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
}

fn suppressed_in(payload_json: &str) -> Option<u64> {
    let event: Value = serde_json::from_str(payload_json).expect("valid JSON");
    event["data"]["suppressed"].as_u64()
}

fn is_waiting(message: &InboundMessage, attempts: i64, error: &str) {
    let found = (message.action_state, message.action_attempts, message.action_last_error.as_deref());
    assert_eq!(found, (InboundActionState::Pending, attempts, Some(error)));
}

fn has_failed(message: &InboundMessage, error: &str) {
    let found = (message.action_state, message.action_last_error.as_deref());
    assert_eq!(found, (InboundActionState::Failed, Some(error)));
}

fn is_done(message: &InboundMessage) {
    assert_eq!(message.action_state, InboundActionState::Done, "{:?}", message.action_last_error);
}

on_both_stores! {
    async fn an_attempt_that_crashed_has_been_used_up(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        for attempt in 1..=4 {
            assert_eq!(claimed_by(&rig.store, "crashing-runner").await.action_attempts, attempt);
            rig.store.pass(MINUTE + SECOND);
        }

        assert_eq!(rig.run_due().await, 1);
        has_failed(&rig.message(message.id).await, "attempts_exhausted");
        assert_eq!(rig.receiver.call_count(), 0);
    }

    async fn a_result_is_not_kept_once_another_runner_took_the_message_over(store) {
        let settings = vec![("Inbound:Action:Lease", "00:00:30")];
        let setup = ActionSetup { settings, retry_delays: Vec::new(), ..ActionSetup::default() };
        let rig = ActionRig::start_with(store, setup).await;
        rig.listen_for_failures().await;
        rig.receiver.answers(&[500]);
        rig.receiver.hold(1);
        let message = rig.receive(simple_message()).await;
        let taking_over = async {
            rig.receiver.until_called(1).await;
            rig.store.pass(MINUTE);
            assert_eq!(claimed_by(&rig.store, "other-replica").await.action_attempts, 2);
            rig.receiver.release();
        };
        let (count, ()) = tokio::join!(rig.run_due(), taking_over);
        assert_eq!(count, 1);
        assert_eq!(rig.message(message.id).await.action_state, InboundActionState::Pending);
        assert!(rig.store.webhook_calls().await.is_empty());
    }

    async fn the_first_attempt_never_overwrites_the_second_of_the_same_runner(store) {
        let rig = ActionRig::start(store).await;
        rig.listen_for_failures().await;
        rig.receiver.answers(&[200, 500]);
        rig.receiver.hold(1);
        let message = rig.receive(simple_message()).await;
        let second_attempt = async {
            rig.receiver.until_called(1).await;
            rig.store.pass(3 * MINUTE);
            assert_eq!(rig.run_due().await, 1);
            is_done(&rig.message(message.id).await);
            rig.receiver.release();
        };
        tokio::join!(rig.run_due(), second_attempt);
        let stored = rig.message(message.id).await;
        is_done(&stored);
        assert_eq!(stored.action_last_error, None);
        assert!(rig.store.webhook_calls().await.is_empty());
    }

    async fn while_inbound_is_off_every_action_waits_and_a_manual_retry_brings_it_back(store) {
        let rig = ActionRig::start(store).await;
        let switched_off = rig.runner_with(ActionSetup { receives_mail: false, ..ActionSetup::default() });
        let message = rig.receive(simple_message()).await;
        for attempt in 1..=4 {
            assert_eq!(switched_off.run_due().await.expect("claimed"), 1);
            let stored = rig.message(message.id).await;
            assert_eq!(stored.action_last_error.as_deref(), Some("inbound_disabled"));
            assert_eq!(stored.action_attempts, attempt);
            rig.store.pass(PAST_EVERY_RETRY);
        }

        assert_eq!(rig.message(message.id).await.action_state, InboundActionState::Failed);
        assert_eq!(rig.receiver.call_count(), 0);
        rig.retry(&message).await;
        rig.run_due().await;
        is_done(&rig.message(message.id).await);
    }

    async fn the_mail_of_a_suspended_tenant_waits_until_the_tenant_is_back(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        set_enabled(&rig.store, &rig.tenant, false).await;
        rig.run_due().await;
        is_waiting(&rig.message(message.id).await, 1, "tenant_suspended");
        assert_eq!(rig.receiver.call_count(), 0);
        set_enabled(&rig.store, &rig.tenant, true).await;
        rig.store.pass(FIRST_RETRY);
        rig.run_due().await;
        is_done(&rig.message(message.id).await);
    }

    async fn the_route_is_read_when_the_action_runs_not_when_the_mail_arrived(store) {
        let rig = ActionRig::start(store).await;
        let first = rig.receive(simple_message()).await;
        rig.receive(simple_message()).await;
        rig.receive(simple_message()).await;
        let becomes = async |action_kind: InboundActionKind| {
            let change = |route: &mut InboundRoute| {
                route.action_kind = action_kind;
                route.webhook_endpoint_id = None;
            };
            rig.change_route(change).await;
        };
        becomes(InboundActionKind::Store).await;
        assert_eq!(rig.run_due().await, 2, "one tenant's share");
        assert_eq!(rig.run_due().await, 1);
        let stored = rig.message(first.id).await;
        is_done(&stored);
        assert_eq!((stored.action_note.as_deref(), stored.has_raw), (Some("route_is_now_store"), true));

        becomes(InboundActionKind::Discard).await;
        let later = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(later.id).await;
        assert_eq!((stored.action_note.as_deref(), stored.has_raw), (Some("route_is_now_discard"), true));

        let orphan = rig.receive(simple_message()).await;
        let deleted = rig.store.config.delete_inbound_route(rig.tenant.id, rig.route.id).await;
        assert!(deleted.expect("the route can be deleted"));
        rig.run_due().await;
        has_failed(&rig.message(orphan.id).await, "route_deleted");
        assert_eq!(rig.receiver.call_count(), 0);
    }

    async fn a_disabled_route_still_finishes_what_it_was_given_with_its_newest_endpoint(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        let corrected = endpoint_of(&rig.tenant, &rig.receiver.http.url("/corrected"));
        rig.store.save_endpoint(&corrected).await;
        let point_elsewhere = |route: &mut InboundRoute| {
            route.enabled = false;
            route.webhook_endpoint_id = Some(corrected.id);
        };
        rig.change_route(point_elsewhere).await;
        rig.run_due().await;
        let call = only(rig.receiver.calls());
        assert!(call.request_line.starts_with("POST /corrected "), "{}", call.request_line);
        is_done(&rig.message(message.id).await);
    }

    async fn what_the_forwarder_answers_is_recorded(store) {
        let rig = ActionRig::start_forwarding(store).await;
        rig.listen_for_failures().await;
        let copy_id = ids::new_id();
        rig.forwarder.answers(ActionResult::Forwarded(copy_id));
        let forwarded = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(forwarded.id).await;
        is_done(&stored);
        assert_eq!((stored.forward_message_id, stored.has_raw), (Some(copy_id), false));
        assert_eq!(rig.forwarder.routes(), [rig.route.id]);

        rig.forwarder.answers(ActionResult::NothingToDo("all_targets_suppressed"));
        let noted = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(noted.id).await;
        is_done(&stored);
        assert_eq!((stored.action_note.as_deref(), stored.has_raw), (Some("all_targets_suppressed"), true));
        assert!(rig.store.webhook_calls().await.is_empty());

        rig.forwarder.answers(ActionResult::Failed("loop_detected"));
        let refused = rig.receive(simple_message()).await;
        rig.run_due().await;
        has_failed(&rig.message(refused.id).await, "loop_detected");
        assert_eq!(only(rig.store.webhook_calls().await).event_type, "inbound.action.failed");
    }

    async fn an_unexpected_error_is_one_failed_attempt_and_its_text_stays_in_the_log(store) {
        let rig = ActionRig::start_forwarding(store).await;
        let failure = || Err(StorageError::failed("a bug on a hostile message"));
        rig.forwarder.answers_with(failure);
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(message.id).await;
        is_waiting(&stored, 1, "internal_error");
        assert_eq!(stored.action_next_attempt_at, Some(rig.store.now() + FIRST_RETRY));
        let logged = rig.store.log.at(LogLevel::Error);
        let names_it = |entry: &LogEntry| entry.error.as_ref().is_some_and(|error| error.contains("hostile"));
        assert!(logged.iter().any(names_it), "{logged:?}");
        for _ in 0..3 {
            rig.store.pass(PAST_EVERY_RETRY);
            rig.run_due().await;
        }

        has_failed(&rig.message(message.id).await, "internal_error");
    }

    async fn an_action_that_panics_is_tried_again_when_its_lease_ran_out(store) {
        let rig = ActionRig::start_forwarding(store).await;
        rig.forwarder.answers_with(|| panic!("a bug nobody caught"));
        let message = rig.receive(simple_message()).await;
        assert_eq!(rig.run_due().await, 1);
        rig.forwarder.answers(ActionResult::Forwarded(ids::new_id()));
        assert_eq!(rig.run_due().await, 0);
        rig.store.pass(3 * MINUTE);
        assert_eq!(rig.run_due().await, 1);
        let stored = rig.message(message.id).await;
        is_done(&stored);
        assert_eq!(stored.action_attempts, 2);
    }

    async fn the_backlog_of_one_tenant_never_starves_another(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.hold(usize::MAX);
        for _ in 0..6 {
            rig.receive(simple_message()).await;
            rig.store.pass(SECOND);
        }

        let other = rig.store.add_sending_tenant("Globex", "other.example").await;
        let domain = only(rig.store.config.domains(Some(other.id)).await.expect("the domains are readable"));
        let endpoint = endpoint_of(&other, &rig.receiver.http.url("/other"));
        rig.store.save_endpoint(&endpoint).await;
        let mut route = catch_all(&other, &domain, InboundActionKind::Webhook);
        route.webhook_endpoint_id = Some(endpoint.id);
        rig.store.add_route(route.clone()).await;
        let youngest = |draft: &mut InboundMessageDraft| {
            draft.tenant_id = other.id;
            draft.domain_id = domain.id;
            draft.domain = domain.name.clone();
            draft.route_id = Some(route.id);
        };
        rig.deliver_as(simple_message(), youngest).await;
        let release = async {
            rig.receiver.until_called(3).await;
            assert_eq!(rig.receiver.call_count(), 3);
            rig.receiver.release();
        };
        let (count, ()) = tokio::join!(rig.run_due(), release);
        assert_eq!((count, rig.receiver.call_count()), (3, 3));
        is_done(&only(rig.store.received(&other).await));
        let waiting = rig.in_state(InboundActionState::Pending).await;
        assert_eq!(waiting.iter().map(|message| message.action_attempts).collect::<Vec<_>>(), [0; 4]);
    }

    async fn a_running_tenant_never_has_more_than_its_share_in_flight(store) {
        let settings = [("Inbound:Action:Concurrency", "6"), ("Inbound:Action:MaxConcurrencyPerTenant", "3")];
        let rig = ActionRig::start_with_settings(store, &settings).await;
        rig.receiver.hold(usize::MAX);
        let running = RunnerLoop::start(&rig.runner);
        for expected in 1..=3 {
            rig.receive(simple_message()).await;
            rig.receiver.until_called(expected).await;
        }

        rig.receive(simple_message()).await;
        rig.receive(simple_message()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rig.receiver.call_count(), 3);
        let waiting = rig.in_state(InboundActionState::Pending).await;
        assert_eq!(waiting.iter().filter(|message| message.action_attempts == 1).count(), 3);
        rig.receiver.release();
        let all_done = async || rig.in_state(InboundActionState::Done).await.len() == 5;
        eventually("every action is done", all_done).await;
        assert_eq!(rig.receiver.most_open_calls(), 3);
        running.stop().await;
    }

    async fn a_running_runner_delivers_new_mail_and_stops_cleanly(store) {
        let rig = ActionRig::start(store).await;
        let running = RunnerLoop::start(&rig.runner);
        let message = rig.receive(simple_message()).await;
        rig.runner.wake();
        let is_delivered = async || rig.message(message.id).await.action_state == InboundActionState::Done;
        eventually("the message is delivered", is_delivered).await;
        running.stop().await;
        assert_eq!(rig.receiver.call_count(), 1);
    }

    async fn a_paused_runner_claims_nothing_and_a_quiesce_gives_back_what_it_holds(store) {
        let rig = ActionRig::start(store).await;
        rig.receive(simple_message()).await;
        rig.runner.pause();
        let running = RunnerLoop::start(&rig.runner);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(rig.receiver.call_count(), 0);
        assert_eq!(claimed_by(&rig.store, rig.runner.owner()).await.action_attempts, 1);
        rig.runner.quiesce(SECOND).await.expect("the claims are given back");
        assert_eq!(claimed_by(&rig.store, "someone-else").await.action_attempts, 1);
        running.stop().await;
    }

    async fn a_stop_in_the_middle_of_an_attempt_gives_the_attempt_back(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.hold(usize::MAX);
        let message = rig.receive(simple_message()).await;
        let running = RunnerLoop::start(&rig.runner);
        rig.receiver.until_called(1).await;
        running.stop().await;
        let stored = rig.message(message.id).await;
        assert_eq!((stored.action_state, stored.action_attempts), (InboundActionState::Pending, 0));
        assert!(stored.action_next_attempt_at.is_some_and(|due| due <= rig.store.now()));
        rig.receiver.release();
        assert_eq!(rig.another_runner().run_due().await.expect("claimed"), 1);
        is_done(&rig.message(message.id).await);
    }

    async fn the_result_of_a_finished_attempt_is_recorded_while_the_server_stops(store) {
        let rig = ActionRig::start_forwarding(store).await;
        let running = RunnerLoop::start(&rig.runner);
        let stopper = running.stopper();
        rig.forwarder.answers_with(move || {
            stopper.send_replace(true);
            Ok(ActionResult::Forwarded(ids::new_id()))
        });
        let message = rig.receive(simple_message()).await;
        running.has_ended().await;
        let stored = rig.message(message.id).await;
        is_done(&stored);
        assert_eq!(stored.action_attempts, 1);
    }

    async fn a_dead_receiver_makes_one_notice_a_minute_and_the_next_says_how_many_were_left_out(store) {
        let settings = vec![("Inbound:Action:Concurrency", "8"), ("Inbound:Action:MaxConcurrencyPerTenant", "8")];
        let setup = ActionSetup { settings, retry_delays: Vec::new(), ..ActionSetup::default() };
        let rig = ActionRig::start_with(store, setup).await;
        rig.listen_for_failures().await;
        rig.receiver.answers(&[500]);
        for _ in 0..5 {
            rig.receive(simple_message()).await;
        }

        assert_eq!(rig.run_due().await, 5);
        assert_eq!(rig.in_state(InboundActionState::Failed).await.len(), 5);
        assert_eq!(suppressed_in(&only(rig.store.webhook_calls().await).payload_json), None);
        rig.store.pass(2 * MINUTE);
        rig.receive(simple_message()).await;
        rig.run_due().await;
        let notices = rig.store.webhook_calls().await;
        let mut suppressed: Vec<_> = notices.iter().map(|notice| suppressed_in(&notice.payload_json)).collect();
        suppressed.sort_unstable();
        assert_eq!(suppressed, [None, Some(4)]);
    }

    async fn the_waiting_actions_are_counted_only_while_inbound_is_on(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        let switched_off = rig.runner_with(ActionSetup { receives_mail: false, ..ActionSetup::default() });
        let running = RunnerLoop::start(&switched_off);
        let has_waited = async || rig.message(message.id).await.action_attempts == 1;
        eventually("the action waits", has_waited).await;
        assert!(switched_off.counts().is_empty());
        running.stop().await;

        rig.runner.pause();
        let running = RunnerLoop::start(&rig.runner);
        eventually("the actions are counted", async || rig.runner.counts().len() == 2).await;
        let counts = rig.runner.counts();
        assert_eq!(counts, [(InboundActionState::Pending, 1), (InboundActionState::Failed, 0)]);
        running.stop().await;
    }
}

on_sqlite_store! {
    async fn every_runner_has_an_owner_name_of_its_own(store) {
        let rig = ActionRig::start(store).await;
        let owners: HashSet<String> = (0..50).map(|_| rig.another_runner().owner().to_owned()).collect();
        assert_eq!(owners.len(), 50);
        for owner in owners {
            let id = owner.strip_prefix("inbound-").expect("the prefix");
            assert!(id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')), "{owner}");
        }
    }

    async fn a_message_of_another_route_kind_is_refused_by_name(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive_as(simple_message(), |draft| draft.envelope_to = SUPPORT.to_owned()).await;
        rig.change_route(|route| route.action_kind = InboundActionKind::Gateway).await;
        rig.run_due().await;
        has_failed(&rig.message(message.id).await, "action_not_supported");
    }
}

#[test]
fn without_a_schedule_of_its_own_the_ladder_is_the_one_of_webhooks() {
    let options = ActionRunnerOptions::of_settings(&valid(&[]));
    assert_eq!(options.retry_delays, WebhookOptions::default().retry_delays);
    assert_eq!(options.max_attempts(), 8);
    let whole: Duration = options.retry_delays.iter().sum();
    assert!((27 * HOUR..28 * HOUR).contains(&whole), "{whole:?}");
    assert!(!options.receives_mail);
    let own = [("Inbound:Action:RetrySchedule:0", "00:00:10"), ("Inbound:Action:RetrySchedule:1", "00:01:00")];
    let options = ActionRunnerOptions::of_settings(&valid(&own));
    assert_eq!(options.retry_delays, [FIRST_RETRY, MINUTE]);
    assert_eq!(options.max_attempts(), 3);
}
