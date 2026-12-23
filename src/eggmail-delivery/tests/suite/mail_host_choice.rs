use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_dns::{AddressPreference, RecordType};
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{FakeMailHost, HostAnswer, HostBehaviour, Moment};
use tokio::net::TcpSocket;

use crate::lab::{Lab, LabOptions};
use crate::rig::{MINUTE, RECIPIENT, SENDER, eventually};

async fn lab_with_hosts(names: &[&str]) -> (Lab, Vec<FakeMailHost>) {
    let lab = Lab::start(LabOptions::default()).await;
    let mut hosts = Vec::new();
    for (index, name) in (1_u16..).zip(names) {
        hosts.push(lab.add_host(name, HostBehaviour::default()).await);
        lab.rig.dns.mx("multi.example", 10 * index, name);
    }

    (lab, hosts)
}

#[tokio::test]
async fn hosts_are_tried_in_the_order_of_their_preference_until_one_answers() {
    let lab = Lab::start(LabOptions::default()).await;
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut hosts = Vec::new();
    for (preference, name) in [(30, "c.multi.example"), (20, "b.multi.example"), (40, "d.multi.example")] {
        let host = lab.add_host(name, HostBehaviour::default()).await;
        let order = Arc::clone(&order);
        host.answer_with(move |moment| {
            if moment == Moment::Greeting {
                order.lock().unwrap_or_else(PoisonError::into_inner).push(name);
            }

            (moment == Moment::Greeting && name.starts_with('b')).then(HostAnswer::close)
        });
        lab.rig.dns.mx("multi.example", preference, name);
        hosts.push(host);
    }

    lab.rig.add_hosts("multi.example", &[(10, "down.multi.example")]);
    let delivered = lab.deliver("rcpt@multi.example").await;
    assert_eq!(delivered.mx_host.as_deref(), Some("c.multi.example"));
    let order = order.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(order, ["b.multi.example", "c.multi.example"]);
    assert_eq!(hosts[0].messages().len(), 1);
}

#[tokio::test]
async fn a_healthy_first_host_gets_everything_and_its_temporary_refusal_is_final() {
    let (lab, hosts) = lab_with_hosts(&["a.multi.example", "b.multi.example"]).await;
    for recipient in ["one@multi.example", "two@multi.example", "three@multi.example"] {
        lab.deliver(recipient).await;
    }

    hosts[0].answer_with(|moment| {
        matches!(moment, Moment::Recipient(_)).then(|| HostAnswer::reply("450 4.2.0 Greylisted"))
    });
    lab.defer("four@multi.example").await;
    assert_eq!((hosts[0].messages().len(), hosts[1].connection_count()), (3, 0));
}

#[tokio::test]
async fn an_unreachable_domain_is_retried_after_a_minute_and_reached_when_a_host_is_back() {
    let lab = Lab::start(LabOptions::default()).await;
    lab.rig.add_hosts("away.example", &[(10, "down.a.away.example"), (20, "down.b.away.example")]);
    let (message_id, deferred) = lab.defer("rcpt@away.example").await;
    assert_eq!(deferred.smtp_code, Some(421));
    let revived = FakeMailHost::start("down.a.away.example", HostBehaviour::default()).await;
    lab.ports.set("down.a.away.example", revived.port());
    assert_eq!(lab.retry(message_id).await, MINUTE);
    lab.rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(revived.messages().len(), 1);
}

#[tokio::test]
async fn hosts_with_equal_preference_share_the_mail() {
    let lab = Lab::start(LabOptions::default()).await;
    let first = lab.add_host("a.multi.example", HostBehaviour::default()).await;
    let second = lab.add_host("b.multi.example", HostBehaviour::default()).await;
    lab.rig.dns.mx("multi.example", 10, "a.multi.example").mx("multi.example", 10, "b.multi.example");
    for index in 0..40 {
        let message_id = lab.rig.send_to(&[&format!("r{index}@multi.example")]).await;
        lab.advance_until_delivered(message_id, 1, Duration::from_secs(2)).await;
    }

    let (first, second) = (first.messages().len(), second.messages().len());
    assert_eq!(first + second, 40);
    assert!(first >= 5 && second >= 5, "{first} and {second}");
}

#[tokio::test]
async fn a_domain_that_refuses_all_mail_is_never_contacted_and_its_recipient_is_suppressed() {
    let lab = Lab::start(LabOptions::default()).await;
    lab.rig.route_bounces_to_the_remote();
    lab.rig.dns.mx("nomail.example", 0, ".");
    let message_id = lab.rig.send_to(&["rcpt@nomail.example"]).await;
    let bounced = lab.rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!((bounced.smtp_code, bounced.enhanced_code.as_deref()), (Some(556), Some("5.1.10")));
    assert!(lab.rig.is_suppressed("rcpt@nomail.example").await);
    eventually("the sender is told", async || !lab.rig.remote.messages_to(SENDER).is_empty()).await;
    assert!(lab.rig.remote.messages_to(SENDER)[0].text().contains("556"));
}

#[tokio::test]
async fn the_shape_of_the_dns_answer_decides_between_delivery_bounce_and_delay() {
    let lab = Lab::start(LabOptions::default()).await;
    let host = lab.add_host("plain.example", HostBehaviour::default()).await;
    let delivered = lab.deliver("rcpt@plain.example").await;
    assert_eq!((delivered.mx_host.as_deref(), host.messages().len()), (Some("plain.example"), 1));

    lab.rig.dns.txt("empty.example", "v=spf1 -all");
    for recipient in ["rcpt@empty.example", "rcpt@no-such-domain.example"] {
        let message_id = lab.rig.send_to(&[recipient]).await;
        let bounced = lab.rig.event(message_id, MessageEventType::Bounced).await;
        assert_eq!(bounced.enhanced_code.as_deref(), Some("5.1.2"), "{recipient}");
    }

    lab.rig.dns.fail("dest.example", RecordType::MX);
    let (message_id, deferred) = lab.defer(RECIPIENT).await;
    assert_eq!(deferred.smtp_code, Some(451));
    lab.rig.dns.repair("dest.example", RecordType::MX);
    lab.retry_and_deliver(message_id).await;
    assert_eq!(lab.rig.remote.messages_to(RECIPIENT).len(), 1);
}

#[tokio::test]
async fn an_alias_is_followed_and_a_host_without_an_address_is_skipped() {
    let lab = Lab::start(LabOptions::default()).await;
    let provider = lab.add_host("real.provider.example", HostBehaviour::default()).await;
    lab.ports.set("alias.multi.example", provider.port());
    lab.rig.dns.cname("alias.multi.example", "real.provider.example");
    lab.rig.dns.mx("multi.example", 10, "nowhere.multi.example").mx("multi.example", 20, "alias.multi.example");
    let delivered = lab.deliver("rcpt@multi.example").await;
    assert_eq!(delivered.mx_host.as_deref(), Some("alias.multi.example"));
    assert_eq!(provider.messages().len(), 1);
}

#[tokio::test]
async fn an_address_that_does_not_answer_leads_to_the_other_address_family_of_the_same_host() {
    let cases = [
        (AddressPreference::Ipv4First, "127.0.0.1", "::1"),
        (AddressPreference::Ipv6First, "::1", "127.0.0.1"),
    ];
    for (address_preference, dead, alive) in cases {
        let lab = Lab::start(LabOptions { address_preference, ..LabOptions::default() }).await;
        let host = lab.add_host_at(alive, "mx.multi.example", HostBehaviour::default()).await;
        let socket = if alive == "::1" { TcpSocket::new_v4() } else { TcpSocket::new_v6() }.expect("a socket");
        let same_port = (dead.parse::<std::net::IpAddr>().expect("an IP address"), host.port());
        socket.bind(same_port.into()).expect("the same port of the other address family is free");
        lab.rig.dns.address("mx.multi.example", dead).mx("multi.example", 10, "mx.multi.example");
        lab.deliver("rcpt@multi.example").await;
        assert_eq!(host.messages().len(), 1, "{alive}");
    }
}
