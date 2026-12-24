use std::sync::Arc;

use eggmail_auth::reports::AggregateReport;
use eggmail_mime::{Attachment, Mailbox, MessageBuilder, MessageBuilderOptions, MimeMessage};
use eggmail_server::dmarc_reports::DmarcObserver;
use eggmail_server::dmarc_reports::sender::{DmarcReportSender, DmarcReportServices};
use eggmail_storage::records::{DashboardRole, MessageSource};
use serde_json::json;

use crate::api_rig::{ApiServer, ApiSetup, items_of};
use crate::inbound_rig::{CLIENT, InboundRig, InboundSetup, is_answered, mail};
use crate::intake_rig::address;
use crate::stores::{DAY, only};

const REPORTS: &str = "dmarc@example.org";
const REPORT: &str = r#"<?xml version="1.0"?>
<feedback><report_metadata><org_name>Big Mail</org_name><email>dmarc@big.example</email><report_id>r-1</report_id>
<date_range><begin>1791676800</begin><end>1791763199</end></date_range></report_metadata>
<policy_published><domain>example.org</domain><adkim>r</adkim><aspf>r</aspf><p>quarantine</p><pct>100</pct></policy_published>
<record><row><source_ip>192.0.2.10</source_ip><count>7</count><policy_evaluated><disposition>none</disposition>
<dkim>pass</dkim><spf>fail</spf></policy_evaluated></row><identifiers><header_from>example.org</header_from></identifiers>
<auth_results/></record>
<record><row><source_ip>198.51.100.66</source_ip><count>2</count><policy_evaluated><disposition>quarantine</disposition>
<dkim>fail</dkim><spf>fail</spf></policy_evaluated></row><identifiers><header_from>example.org</header_from></identifiers>
<auth_results/></record></feedback>"#;

fn report_mail(document: &str) -> String {
    let named = |name: &str| Mailbox::new(None, address(name)).expect("an address");
    let mut mail = MessageBuilder::new(MessageBuilderOptions::default());
    mail.from = Some(named("dmarc@big.example"));
    mail.to = vec![named(REPORTS)];
    mail.subject = Some("Report Domain: example.org".to_owned());
    mail.text_body = Some("A report".to_owned());
    let report = AggregateReport::read(document.as_bytes()).expect("the sample is a report");
    let content = report.to_gzip().expect("the sample is compressed");
    mail.attachments = vec![Attachment::new("report.xml.gz", "application/gzip", content).expect("an attachment")];
    String::from_utf8(mail.build().expect("the message is built").content).expect("the message is ASCII")
}

async fn sent_by(rig: &InboundRig, observer: &Arc<DmarcObserver>) -> usize {
    observer.save(&rig.store.config).await.expect("what was seen is saved");
    let sender = DmarcReportSender::new(DmarcReportServices {
        storage: Arc::clone(&rig.store.storage),
        observer: Arc::clone(observer),
        dns: rig.dns.clone(),
        clock: rig.store.clock.clone(),
        log: rig.store.log.clone(),
        wake_delivery: Arc::new(|| {}),
        host_name: "mx.egg.test".to_owned(),
    });
    sender.run_once().await.expect("the run succeeds")
}

on_both_stores! {
    async fn reports_of_other_servers_become_a_picture_of_the_domain(store) {
        let rig = InboundRig::start(store).await;
        rig.store.add_user("alice", DashboardRole::Tenant, Some(&rig.acme)).await;
        let api = ApiServer::start(&rig.store, ApiSetup::default());
        let alice = rig.store.signed_in_to(api.router(), "alice").await;
        for _ in 0..2 {
            is_answered(&rig.deliver("dmarc@big.example", REPORTS, &report_mail(REPORT)).await, 250, "2.0.0");
        }
        let path = format!("/api/v1/domains/{}/dmarc-reports", rig.example_org.id);
        let picture = alice.get(&format!("{path}?days=30")).await.is_ok();
        assert_eq!(picture.string("reportAddress"), REPORTS);
        assert_eq!((&picture["messageCount"], &picture["passed"]), (&json!(9), &json!(7)));
        assert_eq!(items_of(&picture["sources"]).len(), 2);
        let report = only(items_of(&picture["reports"]).to_vec());
        assert_eq!((&report["reporter"], &report["name"]), (&json!("Big Mail"), &json!("r-1")));
        let rows = alice.get(&format!("{path}/{}", report["id"].as_str().expect("an id"))).await.is_ok();
        assert_eq!(rows.items().len(), 2);

        let foreign = REPORT.replace("example.org", "example.net").replace("r-1", "r-2");
        is_answered(&rig.deliver("dmarc@big.example", REPORTS, &report_mail(&foreign)).await, 250, "2.0.0");
        let again = alice.get(&format!("{path}?days=30")).await.is_ok();
        assert_eq!(items_of(&again["reports"]).len(), 1, "a report about another domain does not count");
        assert!(rig.has_received_nothing().await, "a report is no received message");

        for name in ["r-3", "r-4"] {
            let forged = REPORT.replace("r-1", name).replace("<count>7<", &format!("<count>{}<", u64::MAX));
            is_answered(&rig.deliver("dmarc@big.example", REPORTS, &report_mail(&forged)).await, 250, "2.0.0");
        }
        let huge = alice.get(&format!("{path}?days=30")).await.is_ok();
        assert_eq!(huge["messageCount"], json!(2_000_000_013), "absurd numbers do not break the picture");
    }

    async fn a_day_of_received_mail_is_reported_to_the_domain(store) {
        let observer = Arc::<DmarcObserver>::default();
        let setup = InboundSetup { dmarc_observer: Some(Arc::clone(&observer)), ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        rig.publish_spf("sender.test", true);
        rig.dns.txt("_dmarc.sender.test", "v=DMARC1; p=none; rua=mailto:reports@sender.test");
        for _ in 0..3 {
            rig.deliver_to_support(&mail()).await;
        }
        assert_eq!(sent_by(&rig, &observer).await, 0, "the day is not over");
        rig.store.pass(DAY);
        assert_eq!(sent_by(&rig, &observer).await, 1);
        let delivery = only(rig.store.claim_deliveries().await);
        assert_eq!((delivery.recipient.as_str(), delivery.source), ("reports@sender.test", MessageSource::System));
        let raw = rig.store.queued_message(delivery.message_id).await;
        assert!(raw.contains("Report Domain: sender.test"), "{raw}");
        let message = MimeMessage::parse(raw.as_bytes());
        let attached = message.parts().find(|part| part.file_name().is_some()).expect("the report is attached");
        let report = AggregateReport::read(&attached.decoded_body()).expect("the report is readable");
        assert_eq!(report.published_policy.domain, "sender.test");
        let record = only(report.records);
        assert_eq!((record.source_ip.as_str(), record.count, record.is_spf_aligned), (CLIENT, 3, true));
        assert_eq!(sent_by(&rig, &observer).await, 0, "each day is reported once");
    }
}

on_sqlite_store! {
    async fn nobody_is_told_who_did_not_ask(store) {
        let observer = Arc::<DmarcObserver>::default();
        let setup = InboundSetup { dmarc_observer: Some(Arc::clone(&observer)), ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        rig.publish_spf("sender.test", true);
        rig.dns.txt("_dmarc.sender.test", "v=DMARC1; p=none; rua=mailto:someone@victim.example");
        rig.deliver_to_support(&mail()).await;
        rig.store.pass(DAY);
        assert_eq!(sent_by(&rig, &observer).await, 0, "the other domain did not agree to receive reports");
        assert!(rig.store.claim_deliveries().await.is_empty());
    }
}
