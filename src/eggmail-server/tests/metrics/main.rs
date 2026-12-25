#[macro_use]
#[path = "../suite/stores.rs"]
#[expect(dead_code, unused_macros, reason = "shared with the main test suite, which uses all of it")]
mod stores;

#[path = "../suite/action_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod action_rig;
#[path = "../suite/delivery_rig.rs"]
mod delivery_rig;
#[path = "../suite/forward_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod forward_rig;
#[path = "../suite/gateway_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod gateway_rig;
#[path = "../suite/inbound_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod inbound_rig;
#[path = "../suite/intake_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod intake_rig;
#[path = "../suite/mailbox_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod mailbox_rig;
#[path = "../suite/settings_rig.rs"]
#[expect(dead_code, reason = "shared with the main test suite, which uses all of it")]
mod settings_rig;
#[path = "../suite/user_rig.rs"]
mod user_rig;

use std::sync::Arc;

use eggmail_core::ids;
use eggmail_core::metrics::Counter;
use eggmail_dns::RecordType;
use eggmail_observability::metric_catalog::{MetricCatalog, Readings, single};
use eggmail_server::bounces::metrics::REPORTS_IGNORED;
use eggmail_server::bounces::{BounceProcessor, ReportOutcome};
use eggmail_server::inbound::actions::ActionResult;
use eggmail_server::inbound::actions::metrics as action_metrics;
use eggmail_server::inbound::metrics;
use eggmail_server::inbound::rate_limiter::{InboundRateLimiter, MAX_ENTRIES};
use eggmail_storage::records::{InboundDmarcAction, InboundVerdict};

use crate::action_rig::{ActionRig, simple_message};
use crate::forward_rig::{ForwardRig, foreign_mail, mail_by};
use crate::inbound_rig::{ANYONE, InboundRig, SENDER, SUPPORT, mail, mail_from, mail_of};
use crate::intake_rig::{BOUNCE_DOMAIN, bounce_tokens, complaint, delivery_status, send};
use crate::stores::{HOUR, MINUTE};

fn value(counter: &'static Counter, labels: &[&str]) -> u64 {
    counter.series().iter().filter(|series| series.label_values == labels).map(|series| series.value).sum()
}

fn total(counter: &'static Counter) -> u64 {
    counter.series().iter().map(|series| series.value).sum()
}

on_sqlite_store! {
    async fn a_report_that_changes_nothing_is_counted_with_the_reason(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let tokens = bounce_tokens();
        let clock = store.clock.clone();
        let processor =
            BounceProcessor::new(tokens.clone(), Arc::clone(&store.storage), clock, store.log.clone());
        let token = tokens.local_part(acme.id, ids::new_id(), store.now(), Some("dest.example"));
        let address = format!("{token}@{BOUNCE_DOMAIN}");
        let unknown = "<never-sent@egg.test>";
        let cases = [
            (
                delivery_status(&address, "victim@elsewhere.example", Some(unknown)),
                ["bounce", "outside_destination_domain"],
                ReportOutcome::Bounce,
            ),
            (
                complaint(&address, "victim@elsewhere.example", unknown),
                ["complaint", "outside_destination_domain"],
                ReportOutcome::Complaint,
            ),
            (delivery_status(&address, "gone@dest.example", Some(unknown)), ["bounce", "not_in_history"], ReportOutcome::Bounce),
            (complaint(&address, "reader@dest.example", unknown), ["complaint", "not_in_history"], ReportOutcome::Complaint),
            (delivery_status(&address, "gone@dest.example", None), ["bounce", "no_message_id"], ReportOutcome::Bounce),
        ];
        for (report, labels, expected) in cases {
            let (before, all_before) = (value(&REPORTS_IGNORED, &labels), total(&REPORTS_IGNORED));
            let outcome = processor.process(&token, report.as_bytes()).await.expect("the report is read");
            assert_eq!(outcome, expected, "{labels:?}");
            assert_eq!(value(&REPORTS_IGNORED, &labels), before + 1, "{labels:?}");
            assert_eq!(total(&REPORTS_IGNORED), all_before + 1, "{labels:?}");
        }
    }

    async fn received_mail_is_counted_by_what_became_of_it(store) {
        let settings = [
            ("Inbound:MaxMessageSize", "5000"),
            ("Inbound:Dnsbl:Zones:0", "listed.example"),
            ("Inbound:Dnsbl:Zones:1", "broken.example"),
            ("Inbound:Dnsbl:Zones:2", "clean.example"),
        ];
        let rig = InboundRig::start_with_settings(store, &settings).await;
        rig.dns.address("9.113.0.203.listed.example", "127.0.0.2");
        rig.dns.fail("9.113.0.203.broken.example", RecordType::A);
        rig.publish_spf("sender.test", true);
        rig.publish_spf("forged.test", false);
        rig.publish_dmarc("forged.test", "reject");
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;

        let mut client = rig.connect().await;
        let message = mail();
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &message).await.code(), 250);
        assert_eq!(send(&mut client, SENDER, &["postmaster@example.org"], &mail()).await.code(), 250);
        assert_eq!(send(&mut client, SENDER, &[ANYONE], &mail_of(6000)).await.code(), 552);
        let forged = mail_from("ceo@forged.test");
        assert_eq!(send(&mut client, "ceo@forged.test", &[SUPPORT], &forged).await.code(), 550);
        let recipients = [
            ("nobody@example.org", "unknown_mailbox"),
            ("x@gmail.com", "relay_denied"),
            ("x@pending.example", "domain_unverified"),
            ("x@suspended.example", "tenant_disabled"),
        ];
        for (recipient, outcome) in recipients {
            assert!(send(&mut client, SENDER, &[recipient], &mail()).await.code() >= 400);
            assert_eq!(value(&metrics::RECIPIENTS, &[outcome]), 1, "{outcome}");
        }

        let bounce = rig.bounce_address();
        let rewritten = format!("{}@example.org", rig.rewriter.local_part("sender.test", "bob", rig.store.now()));
        for recipient in [bounce.as_str(), &rewritten] {
            assert_eq!(send(&mut rig.connect().await, "", &[recipient], &mail()).await.code(), 250);
        }

        for (outcome, count) in [("accepted", 3), ("postmaster", 1), ("bounce", 1), ("srs_bounce", 1)] {
            assert_eq!(value(&metrics::RECIPIENTS, &[outcome]), count, "{outcome}");
        }

        for (outcome, count) in [("accepted", 2), ("rejected_size", 1), ("rejected_dmarc", 1)] {
            assert_eq!(value(&metrics::MESSAGES, &[outcome]), count, "{outcome}");
        }

        assert_eq!(value(&metrics::TRANSACTIONS_REFUSED, &["dmarc"]), 1);
        assert_eq!(value(&metrics::AUTHENTICATION, &["spf", "pass"]), 2);
        assert_eq!(value(&metrics::AUTHENTICATION, &["dmarc", "fail"]), 1);
        for (result, count) in [("hit", 1), ("error", 1), ("miss", 1)] {
            assert_eq!(value(&metrics::BLOCKLIST_LOOKUPS, &[result]), count, "{result}");
        }

        assert_eq!(total(&metrics::BYTES), 2 * message.len() as u64);
        assert_eq!(metrics::VERIFICATION_DURATION.series()[0].value.total(), 3);
    }

    async fn the_age_of_the_inbound_configuration_is_shown(store) {
        let rig = InboundRig::start(store).await;
        let limiter = Arc::new(InboundRateLimiter::new(rig.store.clock.clone(), MAX_ENTRIES));
        let observed = metrics::observed(&rig.configuration, &limiter);
        let catalog = MetricCatalog::default().with_observed(observed);
        rig.store.pass(HOUR);
        let readings = catalog.read();
        let age = readings.iter().find(|reading| reading.description.name == "mta.inbound.config.age");
        assert_eq!(age.expect("the age is shown").readings, Readings::Gauge(single(3600.0)));
    }
    async fn route_actions_are_counted_by_kind_and_outcome(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.answers(&[500, 200]);
        rig.receive(simple_message()).await;
        rig.run_due().await;
        rig.store.pass(MINUTE);
        rig.run_due().await;
        for (outcome, count) in [("retry", 1), ("done", 1), ("failed", 0)] {
            assert_eq!(value(&action_metrics::ATTEMPTS, &["webhook", outcome]), count, "{outcome}");
        }

        assert_eq!(action_metrics::DURATION.series()[0].value.total(), 2);
    }

    async fn forwards_that_are_not_queued_are_counted_by_reason(store) {
        let rig = ForwardRig::start(store).await;
        let looping = rig.hop_marker.apply(foreign_mail().as_bytes(), 3).expect("a plain field");
        let looping = String::from_utf8(looping).expect("the message is ASCII");
        assert_eq!(rig.receive_and_forward(&looping).await, ActionResult::Failed("loop_detected"));
        assert_eq!(total(&action_metrics::FORWARD_LOOPS), 1);
        assert_eq!(total(&action_metrics::FORWARDS_REFUSED), 0);

        let ours = mail_by("ceo@example.com", "");
        rig.forward_judged(&ours, InboundVerdict::Fail).await;
        rig.forward_judged(&ours, InboundVerdict::TempError).await;
        rig.forward_judged(&ours, InboundVerdict::PermError).await;
        rig.forward_judged(&foreign_mail(), InboundVerdict::PermError).await;
        rig.forward_judged(&foreign_mail(), InboundVerdict::Fail).await;
        let reasons = [("unauthenticated_local_sender", 1), ("dmarc_unsettled", 1), ("unusable_from", 2)];
        for (reason, count) in reasons {
            assert_eq!(value(&action_metrics::FORWARDS_REFUSED, &[reason]), count, "{reason}");
        }

        assert_eq!(total(&action_metrics::FORWARDS_REFUSED), 4);
    }
}
