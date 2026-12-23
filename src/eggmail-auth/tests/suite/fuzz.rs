use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use eggmail_auth::PublicSuffixList;
use eggmail_auth::authentication_results::AuthenticationResults;
use eggmail_auth::dmarc::record::MAX_REPORT_URIS;
use eggmail_auth::dmarc::{DmarcEvaluator, DmarcRecord, ReportUri};
use eggmail_auth::spf::domain_names::{normalize_checked, normalize_expanded};
use eggmail_auth::spf::{MacroContext, MacroKind, MacroString, SpfOptions, SpfRecord, SpfRequest, SpfStatus};
use eggmail_testkit::{Random, StaticDns};

use crate::dmarc::support::{dkim, input_with_spf};
use crate::spf::support::{evaluator_with, ip, request, usual_request};
use crate::zone::add_line;

const SPF_FRAGMENTS: &[&str] = &[
    "v=spf1",
    " ",
    " ",
    " ",
    "+",
    "-",
    "~",
    "?",
    "all",
    "include:",
    "a",
    "mx",
    "ptr",
    "ip4:",
    "ip6:",
    "exists:",
    "redirect=",
    "exp=",
    "192.0.2.0",
    "/24",
    "//64",
    "/33",
    "/",
    ":",
    "=",
    "example.com",
    "_spf.example.org",
    ".",
    "%{",
    "%{d}",
    "%{ir}",
    "%{l1r-}",
    "%{S}",
    "%%",
    "%_",
    "%-",
    "}",
    "2001:db8::",
    "::1",
    "1.2.3.4",
    "foo",
    "\t",
    "\u{e9}",
    "%",
    "99999999999",
    ";",
];

fn compose(random: &mut Random, fragments: &[&str], max_count: usize) -> String {
    (0..random.in_range(1..max_count)).map(|_| *random.pick(fragments)).collect()
}

fn mutate(random: &mut Random, text: &str, alphabet: &str) -> String {
    let mut characters: Vec<char> = text.chars().collect();
    for _ in 0..random.in_range(1..6) {
        let replacement = random.text(alphabet, 1).remove(0);
        let position = random.below(characters.len());
        match random.below(3) {
            0 if characters.len() > 1 => {
                characters.remove(position);
            }
            1 => characters.insert(position, replacement),
            _ => characters[position] = replacement,
        }
    }

    characters.into_iter().collect()
}

fn random_text(random: &mut Random, alphabet: &str, max_length: usize) -> String {
    let length = random.below(max_length);
    random.text(alphabet, length)
}

#[test]
fn composed_spf_records_are_read_or_rejected() {
    let mut random = Random::new(7001);
    let mut valid_count = 0;
    for _ in 0..30_000 {
        let text = format!("v=spf1 {}", compose(&mut random, SPF_FRAGMENTS, 12));
        match SpfRecord::parse(&text, 4096) {
            Ok(_) => valid_count += 1,
            Err(error) => assert!(!error.to_string().is_empty(), "{text:?}"),
        }
    }

    assert!(valid_count > 100, "only {valid_count} valid records");
}

#[test]
fn changed_spf_records_are_read_or_rejected() {
    let records = [
        "v=spf1 ip4:192.0.2.0/24 ip6:2001:db8::/32 a mx:mail.example.com/24//64 include:_spf.example.org \
         exists:%{ir}.%{v}._spf.%{d2} ptr -all",
        "v=spf1 redirect=_spf.%{d} exp=explain._spf.%{d}",
        "v=spf1 a:%{l1r+-}.%{o}/28 ?all",
    ];
    let mut random = Random::new(7002);
    for record in records.into_iter().cycle().take(30_000) {
        let text = mutate(&mut random, record, " :/=.%{}-+~?0129abcxyz\u{e9}");
        let is_valid = SpfRecord::parse(&text, 4096).is_ok();
        assert!(!is_valid || text[..6].eq_ignore_ascii_case("v=spf1"), "{text:?}");
    }
}

#[test]
fn macro_expansions_respect_the_length_limit() {
    let pieces = [
        "%{",
        "}",
        "s",
        "l",
        "o",
        "d",
        "i",
        "p",
        "v",
        "h",
        "c",
        "r",
        "t",
        "S",
        "D",
        "0",
        "1",
        "2",
        "9",
        "r",
        ".",
        "-",
        "+",
        ",",
        "/",
        "_",
        "=",
        "%%",
        "%_",
        "%-",
        "%",
        "x",
        "example.com",
        " ",
        "%{d}",
        "%{ir}",
    ];
    let contexts = [
        MacroContext::new("us.er+tag@mail.example.co.uk", "mail.example.co.uk", ip("2001:db8::1"), "helo.example.net"),
        MacroContext::new("a b@c", "d", ip("192.0.2.3"), "h"),
    ];
    let mut random = Random::new(7003);
    let mut expansion_count = 0;
    for kind in [MacroKind::DomainSpec, MacroKind::Explanation, MacroKind::ModifierValue] {
        for _ in 0..20_000 {
            let text = compose(&mut random, &pieces, 14);
            let Ok(macros) = MacroString::parse(&text, kind) else {
                continue;
            };
            for expanded in contexts.iter().filter_map(|context| macros.expand(context, 200)) {
                expansion_count += 1;
                assert!(expanded.len() <= 200, "{text:?}");
            }
        }
    }

    assert!(expansion_count > 1000, "only {expansion_count} expansions");
}

#[test]
fn normalized_domain_names_fit_in_a_query() {
    let mut random = Random::new(7004);
    for _ in 0..20_000 {
        let text = random_text(&mut random, "abc.-_%\u{e9} \t\0XYZ019", 300);
        for domain in [normalize_expanded(&text), normalize_checked(&text)].into_iter().flatten() {
            assert!(domain.len() <= 253, "{text:?}");
        }
    }
}

#[tokio::test]
async fn spf_checks_over_random_zones_respect_the_lookup_limits() {
    let client_ips = ["192.0.2.3", "198.51.100.77", "2001:db8::25", "::ffff:192.0.2.3", "0.0.0.0", "255.255.255.255"];
    let names = ["example.com", "a.example.com", "b.example.com", "c.example.org", "mail.example.com"];
    let terms = [
        "a",
        "mx",
        "ptr",
        "-all",
        "~all",
        "?all",
        "+all",
        "ip4:192.0.2.0/24",
        "ip6:2001:db8::/32",
        "a:a.example.com",
        "a:b.example.com/24//64",
        "mx:c.example.org",
        "include:a.example.com",
        "include:b.example.com",
        "include:c.example.org",
        "include:example.com",
        "redirect=a.example.com",
        "redirect=example.com",
        "exists:%{ir}.a.example.com",
        "exists:%{l}.%{d}",
        "exp=mail.example.com",
        "ptr:example.com",
        "include:%{d}",
        "a:%{p}.example.com",
        "bogus",
        "ip4:999.0.0.1",
    ];
    let mut random = Random::new(7005);
    let mut seen = Vec::new();
    for _ in 0..1500 {
        let dns = StaticDns::default();
        for name in names {
            if random.chance(5) {
                continue;
            }

            let record: String = (0..random.below(9)).map(|_| format!(" {}", random.pick(&terms))).collect();
            add_line(&dns, &format!("{name} TXT v=spf1{record}"));
            if random.chance(2) {
                add_line(&dns, &format!("{name} A 192.0.2.{}", random.in_range(1..6)));
            }

            if random.chance(3) {
                let preference = random.in_range(1..20);
                add_line(&dns, &format!("{name} MX {preference} {}", random.pick(&names)));
            }

            if random.chance(10) {
                add_line(&dns, &format!("{name} SERVFAIL A"));
            }

            if random.chance(10) {
                add_line(&dns, &format!("3.2.0.192.in-addr.arpa PTR {name}"));
            }
        }

        let domain = *random.pick(&names);
        let request = request(random.pick(&client_ips), domain, &format!("user@{domain}"));
        let result = evaluator_with(dns, SpfOptions::default()).check(&request).await;
        assert!(result.lookup_count <= 11 && result.void_lookup_count <= 3, "{result:?}");
        if !seen.contains(&result.status) {
            seen.push(result.status);
        }
    }

    assert!(seen.len() >= 5, "only {seen:?}");
}

#[tokio::test]
async fn spf_checks_survive_any_txt_record() {
    let mut random = Random::new(7006);
    for _ in 0..3000 {
        let version = if random.chance(4) { "" } else { "v=spf1 " };
        let text = format!("{version}{}", compose(&mut random, SPF_FRAGMENTS, 14));
        let dns = StaticDns::default();
        dns.txt("example.com", &text).txt("a.example.com", &text);
        let result = evaluator_with(dns, SpfOptions::default()).check(&usual_request()).await;
        assert!(result.lookup_count <= 11, "{text:?}: {result:?}");
    }
}

#[tokio::test]
async fn ipv4_networks_of_every_prefix_length_match_exactly() {
    let mut random = Random::new(7013);
    for _ in 0..5000 {
        let address = Ipv4Addr::from([random.byte(), random.byte(), random.byte(), random.byte()]);
        let prefix = random.below(33);
        let dns = StaticDns::default();
        dns.txt("example.com", &format!("v=spf1 ip4:{address}/{prefix} -all"));
        let evaluator = evaluator_with(dns, SpfOptions::default());
        let request_from = |client_ip: Ipv4Addr| SpfRequest { client_ip: IpAddr::V4(client_ip), ..usual_request() };
        let inside = evaluator.check(&request_from(address)).await;
        assert_eq!(inside.status, SpfStatus::Pass, "{address}/{prefix}");
        if prefix > 0 {
            let changed = Ipv4Addr::from(u32::from(address) ^ (0x8000_0000 >> random.below(prefix)));
            let outside = evaluator.check(&request_from(changed)).await;
            assert_eq!(outside.status, SpfStatus::Fail, "{changed} in {address}/{prefix}");
        }
    }
}

#[test]
fn dmarc_records_from_anywhere_stay_in_bounds() {
    const ALPHABET: &str = "vDMARC1=; pquarantinerejectnoneskfodiriuaftpsmailto:@.!,mgktx0123456789%-_\t";
    let fragments = [
        "v=DMARC1",
        ";",
        " ",
        "p=reject",
        "p=none",
        "p=quarantine",
        "sp=reject",
        "pct=",
        "50",
        "adkim=s",
        "aspf=r",
        "rua=mailto:a@example.com",
        ",",
        "!10m",
        "ruf=",
        "fo=1:d",
        "ri=86400",
        "=",
        "x=y",
        "%",
        "\u{e9}",
    ];
    let record = "v=DMARC1; p=reject; sp=none; pct=50; rua=mailto:a@example.com!5m,mailto:b@example.net; adkim=s";
    let mut random = Random::new(7007);
    let mut valid_count = 0;
    for _ in 0..30_000 {
        let text = if random.chance(3) {
            mutate(&mut random, record, ALPHABET)
        } else {
            let version = if random.chance(2) { "v=DMARC1;" } else { "" };
            format!("{version}{}", compose(&mut random, &fragments, 12))
        };
        if let Ok(parsed) = DmarcRecord::parse(&text) {
            valid_count += 1;
            assert!(parsed.percentage <= 100, "{text:?}");
            assert!(parsed.aggregate_report_uris.len() <= MAX_REPORT_URIS, "{text:?}");
        }
    }

    assert!(valid_count > 500, "only {valid_count} valid records");
}

#[test]
fn report_uris_from_anywhere_have_a_domain_when_they_have_an_address() {
    let fragments = [
        "mailto:",
        "MAILTO:",
        "http://",
        "a@example.com",
        "@",
        "!",
        "10",
        "m",
        "k",
        "g",
        "t",
        "%2C",
        "%",
        "%zz",
        "?subject=x",
        " ",
        ",",
        "\u{e9}",
        "example.com",
        "[",
        "]",
    ];
    let mut random = Random::new(7008);
    for _ in 0..30_000 {
        let text = compose(&mut random, &fragments, 8);
        if let Some(uri) = ReportUri::parse(&text) {
            assert_eq!(uri.is_mailbox(), uri.mail_domain().is_some_and(|domain| !domain.is_empty()), "{text:?}");
        }
    }
}

#[tokio::test]
async fn dmarc_checks_survive_any_txt_record() {
    let fragments = [
        "v=DMARC1",
        ";",
        " ",
        "p=reject",
        "p=none",
        "sp=quarantine",
        "pct=50",
        "adkim=s",
        "rua=mailto:a@example.com",
        "junk",
        "=",
        "%",
    ];
    let mut random = Random::new(7009);
    for round in 0..3000 {
        let dns = StaticDns::default();
        for _ in 0..random.below(4) {
            let name = if random.chance(2) { "_dmarc.example.com" } else { "_dmarc.mail.example.com" };
            dns.txt(name, &compose(&mut random, &fragments, 10));
        }

        let mut message = input_with_spf("mail.example.com", SpfStatus::Pass, "example.com");
        message.dkim.push(dkim("x.example", round % 3 == 0));
        let evaluation = DmarcEvaluator::new(Arc::new(dns)).evaluate(&message).await;
        assert_eq!(evaluation.record.is_some(), evaluation.applied_policy.is_some(), "{evaluation:?}");
    }
}

#[test]
fn public_suffixes_of_any_text_are_part_of_it() {
    let list = PublicSuffixList::bundled();
    let mut random = Random::new(7010);
    for _ in 0..20_000 {
        let text = random_text(&mut random, "abc.-_\u{e9}\u{3042} xn--0123", 120);
        let organizational_domain = list.organizational_domain(&text);
        if let Some(suffix) = list.public_suffix(&text) {
            assert!(organizational_domain.ends_with(&suffix), "{text:?}");
        }
    }
}

#[test]
fn authentication_results_that_can_be_read_can_be_written_again() {
    const ALPHABET: &str = "abcdefg012 \t\r\n;=.()\"\\/-@:_,pass dkim spf header smtp";
    let fields = [
        "mx.example.org 1; spf=pass (domain of x designates 192.0.2.1 as permitted sender) \
         smtp.mailfrom=x@example.com; dkim=pass header.d=example.com header.s=s1; dmarc=fail (p=REJECT) \
         header.from=example.com",
        "example.com;\r\n\tdkim=pass reason=\"good signature\"\r\n\t  header.i=@mail-router.example.net;\r\n\t\
         dkim=fail header.i=@newyork.example.com",
        "example.org; none",
    ];
    let mut random = Random::new(7011);
    let mut read_count = 0;
    for field in fields.into_iter().cycle().take(30_000) {
        let text = if random.chance(4) {
            random_text(&mut random, ALPHABET, 60)
        } else {
            mutate(&mut random, field, ALPHABET)
        };
        let Ok(parsed) = text.parse::<AuthenticationResults>() else {
            continue;
        };
        read_count += 1;
        let written = parsed.to_field_body();
        let again: AuthenticationResults = written.parse().unwrap_or_else(|error| panic!("{written:?}: {error}"));
        assert_eq!(again.results.len(), parsed.results.len(), "{text:?} became {written:?}");
        assert!(!written.replace("\r\n\t", "").contains(['\r', '\n']), "{written:?}");
    }

    assert!(read_count > 100, "only {read_count} readable fields");
}
