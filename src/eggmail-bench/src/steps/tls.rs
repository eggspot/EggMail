use eggmail_tls::MtaStsPolicy;

use crate::Result;
use crate::measure::Bench;

const SMALL_POLICY: &str = "version: STSv1\r\nmode: enforce\r\nmx: mail.example.com\r\nmx: *.example.net\r\n\
    max_age: 604800\r\n";

fn large_policy() -> String {
    let hosts = (0..50).map(|index| format!("mx: mx{index}.mail{}.example.com\r\n", index % 7));
    let hosts: String = hosts.collect();
    format!("version: STSv1\r\nmode: enforce\r\nmax_age: 86400\r\n{hosts}mx: *.wildcard.example.org\r\n")
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let large_text = large_policy();
    let small = MtaStsPolicy::parse(SMALL_POLICY.as_bytes())?;
    let large = MtaStsPolicy::parse(large_text.as_bytes())?;
    for (name, text) in [("2", SMALL_POLICY), ("51", large_text.as_str())] {
        bench
            .measure(&format!("mta-sts: parse a policy with {name} hosts"), async || {
                MtaStsPolicy::parse(text.as_bytes()).expect("a policy")
            })
            .await;
    }

    let cases = [
        ("the same name", &small, "mail.example.com", true),
        ("a wildcard", &small, "mx1.example.net", true),
        ("no name", &small, "mail.evil.example.org", false),
        ("the last of 51 names", &large, "x.wildcard.example.org", true),
        ("none of 51 names", &large, "mail.nowhere.example.org", false),
    ];
    for (name, policy, host, is_allowed) in cases {
        assert_eq!(policy.allows(host), is_allowed, "{name}");
        bench.measure(&format!("mta-sts: match {name}"), async || policy.allows(host)).await;
    }

    Ok(())
}
