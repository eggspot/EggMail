use eggmail_auth::spf::SpfStatus::{Fail, Pass, PermError};

use crate::spf::cases::{a_terms, case, check_all, hosts, include_terms, includes_of_hosts, numbered};

#[tokio::test]
async fn macros_in_evaluation() {
    let long_tail = format!("{}.org", ["abcdefghi"; 25].join("."));
    check_all([
        case("helo", "exists:%{h}.hosts.example.org -all")
            .with("helo.example.net.hosts.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{h}.hosts.example.org"),
        case("version ipv4", "exists:%{v}.example.org -all")
            .with("in-addr.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{v}.example.org"),
        case("version ipv6", "exists:%{v}.example.org -all")
            .with("ip6.example.org A 127.0.0.2")
            .with_client("2001:db8::1")
            .matches(Pass, "exists:%{v}.example.org"),
        case("validated domain", "exists:%{p}.example.org -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .with("mail.example.com.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{p}.example.org"),
        case("validated domain unknown", "exists:%{p}.example.org -all")
            .with("unknown.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{p}.example.org"),
        case("sender without at uses postmaster", "exists:%{l}.example.org -all")
            .with("postmaster.example.org A 127.0.0.2")
            .with_sender("example.com")
            .matches(Pass, "exists:%{l}.example.org"),
        case("sender domain differs from current", "exists:%{o}.example.org -all")
            .with("sender.example.net.example.org A 127.0.0.2")
            .with_sender("u@sender.example.net")
            .matches(Pass, "exists:%{o}.example.org"),
        case("rfc example domain spec", "exists:%{ir}.%{v}._spf.%{d2} -all")
            .with("3.2.0.192.in-addr._spf.example.com A 127.0.0.2")
            .matches(Pass, "exists:%{ir}.%{v}._spf.%{d2}"),
        case("rfc example lp", "exists:%{lr-}.lp._spf.%{d2} -all")
            .with("user.lp._spf.example.com A 127.0.0.2")
            .matches(Pass, "exists:%{lr-}.lp._spf.%{d2}"),
        case("reverse with delimiter", "exists:%{lr-}.x.example.org -all")
            .with("bad.strong.x.example.org A 127.0.0.2")
            .with_sender("strong-bad@example.com")
            .matches(Pass, "exists:%{lr-}.x.example.org"),
        case("explanation only letter in domain spec is error", "exists:%{c}.example.org").ends_in(PermError),
        case("unknown letter is error", "exists:%{x}.example.org").ends_in(PermError),
        case("zero digits is error", "exists:%{d0}.example.org").ends_in(PermError),
        case("unterminated is error", "exists:%{d.example.org").ends_in(PermError),
        case("bad escape is error", "exists:%x.example.org").ends_in(PermError),
        case("percent escape", "exists:a%%b.example.org -all")
            .with("a%b.example.org A 127.0.0.2")
            .matches(Pass, "exists:a%%b.example.org"),
        case("expansion too long is permerror", format!("exists:{}.example.org", "%{s}".repeat(600)))
            .with_sender(&format!("{}@example.com", "u".repeat(60)))
            .ends_in(PermError),
        case("expansion over 253 truncates from left", format!("exists:%{{d}}.{long_tail} -all"))
            .with(format!("{long_tail} A 127.0.0.2"))
            .matches(Pass, &format!("exists:%{{d}}.{long_tail}")),
        case("local part in redirect", "redirect=%{l}.%{d}")
            .with("user.example.com TXT v=spf1 +all")
            .matches(Pass, "all"),
        case("macro in a with cidr", "a:%{d}/24 -all").with("example.com A 192.0.2.77").matches(Pass, "a:%{d}/24"),
        case("delimiter slash in braces is not cidr", "a:%{d/}.example.org -all")
            .with("example.com.example.org A 192.0.2.3")
            .matches(Pass, "a:%{d/}.example.org"),
    ])
    .await;
}

#[tokio::test]
async fn lookup_limits() {
    check_all([
        case("ten a terms ok", format!("{} -all", a_terms(10))).with_all(hosts(10)).matches(Fail, "all"),
        case("eleven a terms is permerror", format!("{} -all", a_terms(11))).with_all(hosts(11)).ends_in(PermError),
        case(
            "ip4 and all do not count",
            format!("{} -all", numbered(1..41, |i| format!("ip4:10.0.{i}.0/24")).join(" ")),
        )
        .matches(Fail, "all"),
        case("match before limit skips rest", format!("ip4:192.0.2.3{}", " include:x.example.org".repeat(30)))
            .matches(Pass, "ip4:192.0.2.3"),
        case("shared across include depth", format!("{} -all", include_terms(5)))
            .with_all(includes_of_hosts(5))
            .with_all(hosts(5))
            .matches(Fail, "all"),
        case("shared across include depth exceeded", format!("{} -all", include_terms(6)))
            .with_all(includes_of_hosts(6))
            .with_all(hosts(6))
            .ends_in(PermError),
        case("mx and ptr count", format!("mx ptr {} -all", a_terms(8)))
            .with_all(hosts(8))
            .with("example.com MX 10 m.example.com")
            .with("m.example.com A 198.51.100.200")
            .matches(Fail, "all"),
        case("mx and ptr count exceeded", format!("mx ptr {} -all", a_terms(9)))
            .with_all(hosts(9))
            .with("example.com MX 10 m.example.com")
            .with("m.example.com A 198.51.100.200")
            .ends_in(PermError),
        case("void lookups across include", "include:i.example.org exists:z.example.org -all")
            .with("i.example.org TXT v=spf1 exists:x.example.org exists:y.example.org -all")
            .ends_in(PermError),
        case("nodata counts as void", "a:n1.example.org a:n2.example.org a:n3.example.org -all")
            .with("n1.example.org TXT x")
            .with("n2.example.org TXT x")
            .with("n3.example.org TXT x")
            .ends_in(PermError),
    ])
    .await;
}
