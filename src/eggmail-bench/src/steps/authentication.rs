use std::net::IpAddr;
use std::sync::Arc;

use eggmail_auth::arc::{
    ArcChainResult, ArcSealer, ArcSealerOptions, ArcValidator, ArcValidatorOptions, SealOutcome,
};
use eggmail_auth::authentication_results::AuthenticationResults;
use eggmail_auth::dmarc::{DkimOutcome, DmarcEvaluator, DmarcInput, DmarcRecord, SpfOutcome};
use eggmail_auth::spf::{SpfEvaluator, SpfOptions, SpfRecord, SpfRequest, SpfStatus};
use eggmail_core::SystemClock;
use eggmail_dkim::{SigningKey, dns_record};
use eggmail_testkit::StaticDns;

use crate::Result;
use crate::measure::Bench;

const HOPS: usize = 3;
const RESULTS: &str = "mx.hop.example; spf=pass smtp.mailfrom=alice@origin.example";

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    measure_spf(bench).await?;
    measure_dmarc(bench).await?;
    measure_arc(bench).await
}

fn spf_zone() -> StaticDns {
    let dns = StaticDns::default();
    dns.txt("simple.example", "v=spf1 ip4:198.51.100.0/24 ip4:192.0.2.0/24 ip6:2001:db8::/32 -all")
        .txt(
            "chain.example",
            "v=spf1 include:_spf1.chain.example include:_spf2.chain.example include:_spf3.chain.example -all",
        )
        .txt("_spf1.chain.example", "v=spf1 ip4:198.51.100.0/24 a:mail.chain.example -all")
        .txt("_spf2.chain.example", "v=spf1 mx ip4:203.0.113.0/25 -all")
        .txt("_spf3.chain.example", "v=spf1 ip4:192.0.2.0/24 -all")
        .address("mail.chain.example", "198.51.100.10")
        .mx("_spf2.chain.example", 10, "mx1.chain.example")
        .address("mx1.chain.example", "203.0.113.200")
        .txt("macro.example", "v=spf1 exists:%{ir}.%{v}._spf.%{d2} exists:%{l}.%{o}._u.example -all")
        .address("3.2.0.192.in-addr._spf.macro.example", "127.0.0.2");
    dns
}

async fn measure_spf(bench: &mut Bench) -> Result<()> {
    let evaluator = SpfEvaluator::new(Arc::new(spf_zone()), Arc::new(SystemClock), SpfOptions::default());
    let cases = [
        ("spf: one record, pass", "192.0.2.3", "simple.example", SpfStatus::Pass),
        ("spf: one record, fail", "203.0.113.9", "simple.example", SpfStatus::Fail),
        ("spf: three includes with a and mx", "192.0.2.3", "chain.example", SpfStatus::Pass),
        ("spf: exists with macros", "192.0.2.3", "macro.example", SpfStatus::Pass),
    ];
    for (name, client, domain, expected) in cases {
        let client: IpAddr = client.parse()?;
        let request = SpfRequest::for_mail_from(client, &format!("mx.{domain}"), &format!("user@{domain}"));
        let status = evaluator.check(&request).await.status;
        assert_eq!(status, expected, "{name}");
        bench.measure(name, async || evaluator.check(&request).await).await;
    }

    let record = "v=spf1 ip4:198.51.100.0/24 ip4:192.0.2.0/24 ip6:2001:db8::/32 include:_spf.example.org a mx -all";
    bench.measure("spf: parse a record", async || SpfRecord::parse(record, 4096)).await;
    Ok(())
}

async fn measure_dmarc(bench: &mut Bench) -> Result<()> {
    let dns = StaticDns::default();
    let record = "v=DMARC1; p=reject; sp=quarantine; adkim=r; aspf=r; rua=mailto:dmarc@example.com";
    dns.txt("_dmarc.example.com", record).txt("_dmarc.example.co.uk", "v=DMARC1; p=none");
    let evaluator = DmarcEvaluator::new(Arc::new(dns));
    let input = |from: &str, spf: (SpfStatus, &str), dkim: &str, has_passed| DmarcInput {
        from_domain: from.to_owned(),
        spf: SpfOutcome { status: spf.0, domain: Some(spf.1.to_owned()) },
        dkim: vec![DkimOutcome { domain: dkim.to_owned(), selector: Some("s1".to_owned()), has_passed }],
    };
    let direct = input("example.com", (SpfStatus::Pass, "bounce.example.com"), "example.com", true);
    let fallback = input("news.eu.example.co.uk", (SpfStatus::Fail, "other.net"), "esp.net", true);
    bench.measure("dmarc: own record, pass", async || evaluator.evaluate(&direct).await).await;
    bench
        .measure("dmarc: record of the organisation, fail", async || {
            evaluator.evaluate(&fallback).await
        })
        .await;
    let policy = evaluator.find_policy("example.com").await;
    bench.measure("dmarc: known policy", async || evaluator.apply(&direct, &policy)).await;
    let record = "v=DMARC1; p=reject; sp=quarantine; pct=100; adkim=s; aspf=r; \
        rua=mailto:a@example.com!10m,mailto:b@example.net; fo=1";
    bench.measure("dmarc: parse a record", async || DmarcRecord::parse(record)).await;
    Ok(())
}

async fn measure_arc(bench: &mut Bench) -> Result<()> {
    let key = SigningKey::generate()?;
    let dns = StaticDns::default();
    dns.txt("arc1._domainkey.hop.example", &dns_record::value(&key.public_key_base64()?));
    let validator = ArcValidator::new(Arc::new(dns), ArcValidatorOptions::default());
    let sealer = ArcSealer::new(ArcSealerOptions::new("hop.example", "arc1"), key, Arc::new(SystemClock))?;
    let results: AuthenticationResults = RESULTS.parse()?;
    let plain = format!(
        "From: Alice <alice@origin.example>\r\nTo: Bob <bob@dest.example>\r\nSubject: Benchmark\r\n\
         Date: Mon, 12 Oct 2026 12:00:00 +0000\r\nMessage-ID: <1@origin.example>\r\n\r\n{}",
        "The quick brown fox jumps over the lazy dog.\r\n".repeat(40)
    )
    .into_bytes();
    let mut forwarded = plain.clone();
    for _ in 0..HOPS {
        let chain = validator.validate(&forwarded).await;
        let SealOutcome::Sealed { headers, .. } = sealer.seal(&forwarded, &results, &chain)? else {
            return Err("the message is not sealed".into());
        };
        forwarded = [headers, forwarded].concat();
    }

    assert!(validator.validate(&forwarded).await.is_pass(), "the chain passes");
    let no_chain = ArcChainResult::without_sets();
    bench
        .measure("arc: seal the first hop", async || {
            sealer.seal(&plain, &results, &no_chain).expect("a sealed message")
        })
        .await;
    bench.measure("arc: validate without a chain", async || validator.validate(&plain).await).await;
    bench.measure("arc: validate three hops", async || validator.validate(&forwarded).await).await;
    Ok(())
}
