use eggmail_auth::spf::SpfStatus::{self, Fail, Neutral, Pass, PermError, SoftFail, TempError};

use crate::spf::cases::{bare_case, case, check_all};

#[tokio::test]
async fn record_selection() {
    check_all([
        bare_case("no txt nxdomain").ends_in(SpfStatus::None),
        bare_case("domain without txt").with("example.com A 192.0.2.1").ends_in(SpfStatus::None),
        bare_case("non spf txt").with("example.com TXT google-site-verification=abc").ends_in(SpfStatus::None),
        bare_case("empty record is neutral").with("example.com TXT v=spf1").ends_in(Neutral),
        bare_case("uppercase version").with("example.com TXT V=SPF1 -all").matches(Fail, "all"),
        bare_case("version spf10 is not spf1").with("example.com TXT v=spf10 -all").ends_in(SpfStatus::None),
        bare_case("version needs space").with("example.com TXT v=spf1-all").ends_in(SpfStatus::None),
        bare_case("trailing space").with("example.com TXT v=spf1 ").ends_in(Neutral),
        bare_case("tab after version").with("example.com TXT v=spf1\t-all").ends_in(SpfStatus::None),
        case("two spf records", "-all").with("example.com TXT v=spf1 +all").ends_in(PermError),
        case("two identical spf records", "-all").with("example.com TXT v=spf1 -all").ends_in(PermError),
        bare_case("other txt ignored")
            .with("example.com TXT hello")
            .with("example.com TXT v=spf1 -all")
            .with("example.com TXT v=DMARC1; p=none")
            .matches(Fail, "all"),
        bare_case("txt servfail").with("example.com SERVFAIL TXT").ends_in(TempError),
        bare_case("txt refused").with("example.com REFUSED TXT").ends_in(TempError),
        case("invalid domain empty label", "-all").with_domain("bad..example.com").ends_in(SpfStatus::None),
        case("ip literal domain", "-all").with_domain("[192.0.2.1]").ends_in(SpfStatus::None),
        case("numeric domain", "-all").with_domain("192.0.2.1").ends_in(SpfStatus::None),
        case("empty domain", "-all").with_domain("").ends_in(SpfStatus::None),
        case("trailing dot domain", "-all").with_domain("example.com.").matches(Fail, "all"),
        case("uppercase domain", "-all").with_domain("EXAMPLE.COM").matches(Fail, "all"),
        case("long label domain", "-all")
            .with_domain(&format!("{}.example.com", "a".repeat(64)))
            .ends_in(SpfStatus::None),
        bare_case("record too long")
            .with(format!("example.com TXT v=spf1 {}-all", "ip4:10.0.0.1 ".repeat(400)))
            .ends_in(PermError),
        bare_case("multiple spaces")
            .with("example.com TXT v=spf1   ip4:192.0.2.3    -all")
            .matches(Pass, "ip4:192.0.2.3"),
        bare_case("cname to record")
            .with("example.com CNAME real.example.org")
            .with("real.example.org TXT v=spf1 -all")
            .matches(Fail, "all"),
        case("unknown mechanism", "foo -all").ends_in(PermError),
        case("syntax error after match", "ip4:192.0.2.3 foo").ends_in(PermError),
        case("syntax error after all", "-all bogus:x").ends_in(PermError),
    ])
    .await;
}

#[tokio::test]
async fn qualifiers_and_order() {
    check_all([
        case("minus all", "-all").matches(Fail, "all"),
        case("tilde all", "~all").matches(SoftFail, "all"),
        case("question all", "?all").matches(Neutral, "all"),
        case("plus all", "+all").matches(Pass, "all"),
        case("default all", "all").matches(Pass, "all"),
        case("all with argument", "all:foo").ends_in(PermError),
        case("terms after all ignored", "-all ip4:192.0.2.3").matches(Fail, "all"),
        case("mechanism names case insensitive", "IP4:192.0.2.3 -ALL").matches(Pass, "IP4:192.0.2.3"),
        case("minus ip4", "-ip4:192.0.2.3 +all").matches(Fail, "ip4:192.0.2.3"),
        case("tilde ip4", "~ip4:192.0.2.3").matches(SoftFail, "ip4:192.0.2.3"),
        case("question ip4", "?ip4:192.0.2.3").matches(Neutral, "ip4:192.0.2.3"),
        case("plus ip4", "+ip4:192.0.2.3").matches(Pass, "ip4:192.0.2.3"),
        case("no match is neutral", "ip4:10.0.0.0/8").ends_in(Neutral),
        case("first match wins", "~ip4:192.0.2.0/24 -ip4:192.0.2.3 +all").matches(SoftFail, "ip4:192.0.2.0/24"),
    ])
    .await;
}

#[tokio::test]
async fn modifiers() {
    check_all([
        case("unknown ignored", "foo=bar ip4:192.0.2.3 -all").matches(Pass, "ip4:192.0.2.3"),
        case("unknown with macro", "foo=%{d} -all").matches(Fail, "all"),
        case("unknown with bad macro is error", "foo=%{ -all").ends_in(PermError),
        case("unknown with dangling percent is error", "foo=100% -all").ends_in(PermError),
        case("name with punctuation", "foo.bar_baz-1=x -all").matches(Fail, "all"),
        case("name starting with digit is mechanism", "1foo=bar -all").ends_in(PermError),
        case("unknown empty value", "foo= -all").matches(Fail, "all"),
        case("many unknown", "a1=x b2=y c3=z -all").matches(Fail, "all"),
    ])
    .await;
}
