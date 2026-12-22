use eggmail_auth::spf::SpfStatus::{self, Fail, Pass};
use eggmail_auth::spf::{SpfOptions, SpfRequest};

use crate::spf::support::{evaluator, ip};

const APPENDIX_A_ZONE: [&str; 23] = [
    "example.com MX 10 mail-a.example.com",
    "example.com MX 20 mail-b.example.com",
    "example.com A 192.0.2.10",
    "example.com A 192.0.2.11",
    "amy.example.com A 192.0.2.65",
    "bob.example.com A 192.0.2.66",
    "mail-a.example.com A 192.0.2.129",
    "mail-b.example.com A 192.0.2.130",
    "www.example.com CNAME example.com",
    "example.org MX 10 mail-c.example.org",
    "mail-c.example.org A 192.0.2.140",
    "10.2.0.192.in-addr.arpa PTR example.com",
    "11.2.0.192.in-addr.arpa PTR example.com",
    "65.2.0.192.in-addr.arpa PTR amy.example.com",
    "66.2.0.192.in-addr.arpa PTR bob.example.com",
    "129.2.0.192.in-addr.arpa PTR mail-a.example.com",
    "130.2.0.192.in-addr.arpa PTR mail-b.example.com",
    "140.2.0.192.in-addr.arpa PTR mail-c.example.org",
    "4.0.0.10.in-addr.arpa PTR bob.example.com",
    "mary.mobile-users._spf.example.com A 127.0.0.2",
    "fred.mobile-users._spf.example.com A 127.0.0.2",
    "15.15.168.192.joel.remote-users._spf.example.com A 127.0.0.2",
    "16.15.168.192.joel.remote-users._spf.example.com A 127.0.0.2",
];

async fn check(records: &[&str], client_ip: &str, sender: &str) -> SpfStatus {
    let lines = [&APPENDIX_A_ZONE, records].concat();
    let request = SpfRequest::for_mail_from(ip(client_ip), "mail.example.org", sender);
    evaluator(&lines, SpfOptions::default()).check(&request).await.status
}

#[tokio::test]
async fn appendix_a_1_simple_examples() {
    let cases: [(&str, SpfStatus, &[&str]); 16] = [
        ("+all", Pass, &["192.0.2.1", "203.0.113.77", "10.0.0.4"]),
        ("a -all", Pass, &["192.0.2.10", "192.0.2.11"]),
        ("a -all", Fail, &["192.0.2.129", "192.0.2.65"]),
        ("a:example.org -all", Fail, &["192.0.2.10", "192.0.2.11", "192.0.2.140"]),
        ("mx -all", Pass, &["192.0.2.129", "192.0.2.130"]),
        ("mx -all", Fail, &["192.0.2.10", "192.0.2.140"]),
        ("mx:example.org -all", Pass, &["192.0.2.140"]),
        ("mx:example.org -all", Fail, &["192.0.2.129"]),
        ("mx mx:example.org -all", Pass, &["192.0.2.129", "192.0.2.130", "192.0.2.140"]),
        ("mx mx:example.org -all", Fail, &["192.0.2.10"]),
        (
            "mx/30 mx:example.org/30 -all",
            Pass,
            &[
                "192.0.2.128",
                "192.0.2.129",
                "192.0.2.130",
                "192.0.2.131",
                "192.0.2.140",
                "192.0.2.141",
                "192.0.2.142",
                "192.0.2.143",
            ],
        ),
        ("mx/30 mx:example.org/30 -all", Fail, &["192.0.2.132", "192.0.2.127", "192.0.2.144", "192.0.2.139"]),
        ("ptr -all", Pass, &["192.0.2.65"]),
        ("ptr -all", Fail, &["192.0.2.140", "10.0.0.4"]),
        ("ip4:192.0.2.128/28 -all", Pass, &["192.0.2.129", "192.0.2.143"]),
        ("ip4:192.0.2.128/28 -all", Fail, &["192.0.2.65", "192.0.2.144"]),
    ];
    for (terms, expected, client_ips) in cases {
        let record = format!("example.com TXT v=spf1 {terms}");
        for client_ip in client_ips {
            let status = check(&[&record], client_ip, "user@example.com").await;
            assert_eq!(status, expected, "{terms} for {client_ip}");
        }
    }
}

#[tokio::test]
async fn appendix_a_2_includes_designate_the_hosts_of_both_domains() {
    let records = [
        "example.org TXT v=spf1 include:example.com include:example.net -all",
        "example.com TXT v=spf1 a -all",
        "example.net TXT v=spf1 ip4:203.0.113.0/24 -all",
        "example.net A 203.0.113.9",
    ];
    for (client_ip, expected) in [("192.0.2.10", Pass), ("203.0.113.5", Pass), ("198.51.100.1", Fail)] {
        assert_eq!(check(&records, client_ip, "user@example.org").await, expected, "{client_ip}");
    }
}

#[tokio::test]
async fn appendix_a_2_the_city_domains_follow_the_record_they_redirect_to() {
    for domain in ["la.example.org", "ny.example.org", "sf.example.org"] {
        let redirect = format!("{domain} TXT v=spf1 redirect=example.org");
        let records = ["example.org TXT v=spf1 ip4:192.0.2.140 -all", &redirect];
        for (client_ip, expected) in [("192.0.2.140", Pass), ("192.0.2.141", Fail)] {
            let status = check(&records, client_ip, &format!("u@{domain}")).await;
            assert_eq!(status, expected, "{domain} from {client_ip}");
        }
    }
}

#[tokio::test]
async fn appendix_a_3_users_are_listed_like_in_a_dns_blocklist() {
    let records = [
        "example.com TXT v=spf1 mx include:mobile-users._spf.%{d} include:remote-users._spf.%{d} -all",
        "mobile-users._spf.example.com TXT v=spf1 exists:%{l1r+}.%{d}",
        "remote-users._spf.example.com TXT v=spf1 exists:%{ir}.%{l1r+}.%{d}",
    ];
    let cases = [
        ("mary@example.com", "203.0.113.1", Pass),
        ("fred@example.com", "198.51.100.1", Pass),
        ("joe@example.com", "198.51.100.1", Fail),
        ("joel@example.com", "192.168.15.15", Pass),
        ("joel@example.com", "192.168.15.16", Pass),
        ("joel@example.com", "192.168.15.17", Fail),
        ("joe@example.com", "192.0.2.129", Pass),
    ];
    for (sender, client_ip, expected) in cases {
        assert_eq!(check(&records, client_ip, sender).await, expected, "{sender} from {client_ip}");
    }
}

#[tokio::test]
async fn appendix_a_4_both_requirements_must_hold_with_the_ptr_target_the_example_leaves_out() {
    let records = [
        "example.com TXT v=spf1 -include:ip4._spf.%{d} -include:ptr._spf.%{d} +all",
        "ip4._spf.example.com TXT v=spf1 -ip4:192.0.2.0/24 +all",
        "ptr._spf.example.com TXT v=spf1 -ptr:example.com +all",
    ];
    for (client_ip, expected) in [("192.0.2.65", Pass), ("192.0.2.140", Fail), ("203.0.113.1", Fail)] {
        assert_eq!(check(&records, client_ip, "user@example.com").await, expected, "{client_ip}");
    }
}
