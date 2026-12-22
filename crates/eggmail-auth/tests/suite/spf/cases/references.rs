use eggmail_auth::spf::SpfStatus::{Fail, Neutral, Pass, PermError, SoftFail, TempError};

use crate::spf::cases::{DEFAULT_TEXT, case, check_all, include_targets, include_terms};

#[tokio::test]
async fn include_mechanisms() {
    check_all([
        case("pass", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 ip4:192.0.2.0/24 -all")
            .matches(Pass, "include:_spf.example.org"),
        case("fail is no match continues", "include:_spf.example.org ip4:192.0.2.3 -all")
            .with("_spf.example.org TXT v=spf1 -all")
            .matches(Pass, "ip4:192.0.2.3"),
        case("softfail is no match", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 ~all")
            .matches(Fail, "all"),
        case("neutral is no match", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 ?all")
            .matches(Fail, "all"),
        case("inner no match is no match", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 ip4:10.0.0.0/8")
            .matches(Fail, "all"),
        case("target without record is permerror", "include:_spf.example.org -all").ends_in(PermError),
        case("target without spf txt is permerror", "include:_spf.example.org -all")
            .with("_spf.example.org TXT hello")
            .ends_in(PermError),
        case("inner permerror propagates", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 foo")
            .ends_in(PermError),
        case("inner temperror propagates", "include:_spf.example.org -all")
            .with("_spf.example.org SERVFAIL TXT")
            .ends_in(TempError),
        case("nested pass", "include:b.example.org -all")
            .with("b.example.org TXT v=spf1 include:c.example.org -all")
            .with("c.example.org TXT v=spf1 ip4:192.0.2.3 -all")
            .matches(Pass, "include:b.example.org"),
        case("negative qualifier", "-include:_spf.example.org +all")
            .with("_spf.example.org TXT v=spf1 +all")
            .matches(Fail, "include:_spf.example.org"),
        case("softfail qualifier", "~include:_spf.example.org")
            .with("_spf.example.org TXT v=spf1 +all")
            .matches(SoftFail, "include:_spf.example.org"),
        case("missing argument is error", "include").ends_in(PermError),
        case("empty argument is error", "include:").ends_in(PermError),
        case("loop hits lookup limit", "include:example.com -all").ends_in(PermError),
        case("mutual loop hits lookup limit", "include:b.example.org")
            .with("b.example.org TXT v=spf1 include:example.com")
            .ends_in(PermError),
        case("ten lookups allowed", format!("{} -all", include_terms(10)))
            .with_all(include_targets(10))
            .matches(Fail, "all"),
        case("eleven lookups is permerror", format!("{} -all", include_terms(11)))
            .with_all(include_targets(11))
            .ends_in(PermError),
        case("inner exp is ignored", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 -all exp=why.example.org")
            .with("why.example.org TXT inner explanation")
            .explained_as("domain of example.com does not designate 192.0.2.3 as permitted sender")
            .matches(Fail, "all"),
        case("inner redirect works", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 redirect=r.example.org")
            .with("r.example.org TXT v=spf1 ip4:192.0.2.3 -all")
            .matches(Pass, "include:_spf.example.org"),
        case("uses macros", "include:%{d}.spf.example.org -all")
            .with("example.com.spf.example.org TXT v=spf1 +all")
            .matches(Pass, "include:%{d}.spf.example.org"),
        case("domain macro refers to included domain", "include:_spf.example.org -all")
            .with("_spf.example.org TXT v=spf1 exists:%{d}.x.example.org -all")
            .with("_spf.example.org.x.example.org A 127.0.0.2")
            .matches(Pass, "include:_spf.example.org"),
        case("overlong label is permerror", format!("include:{}.example.org", "x".repeat(64))).ends_in(PermError),
    ])
    .await;
}

#[tokio::test]
async fn redirect_modifiers() {
    check_all([
        case("basic", "redirect=other.example.org")
            .with("other.example.org TXT v=spf1 ip4:192.0.2.3 -all")
            .matches(Pass, "ip4:192.0.2.3"),
        case("ignored when all present", "-all redirect=other.example.org")
            .with("other.example.org TXT v=spf1 +all")
            .matches(Fail, "all"),
        case("not evaluated after match", "ip4:192.0.2.3 redirect=missing.example.org")
            .matches(Pass, "ip4:192.0.2.3"),
        case("evaluated after mechanisms regardless of position", "redirect=other.example.org ip4:192.0.2.3")
            .with("other.example.org TXT v=spf1 -all")
            .matches(Pass, "ip4:192.0.2.3"),
        case("no match then redirect", "ip4:10.0.0.0/8 redirect=other.example.org")
            .with("other.example.org TXT v=spf1 ~all")
            .matches(SoftFail, "all"),
        case("target without record is permerror", "redirect=other.example.org").ends_in(PermError),
        case("chain", "redirect=b.example.org")
            .with("b.example.org TXT v=spf1 redirect=c.example.org")
            .with("c.example.org TXT v=spf1 -all")
            .matches(Fail, "all"),
        case("target neutral", "redirect=b.example.org")
            .with("b.example.org TXT v=spf1 ?all")
            .matches(Neutral, "all"),
        case("target empty record is neutral", "redirect=b.example.org")
            .with("b.example.org TXT v=spf1")
            .ends_in(Neutral),
        case("duplicate is permerror", "redirect=a.example.org redirect=b.example.org").ends_in(PermError),
        case("empty is permerror", "redirect=").ends_in(PermError),
        case("macro", "redirect=_spf.%{d}").with("_spf.example.com TXT v=spf1 +all").matches(Pass, "all"),
        case("servfail is temperror", "redirect=b.example.org").with("b.example.org SERVFAIL TXT").ends_in(TempError),
        case("loop is permerror", "redirect=example.com").ends_in(PermError),
        case("target permerror", "redirect=b.example.org").with("b.example.org TXT v=spf1 bogus").ends_in(PermError),
        case("target exp is used", "redirect=b.example.org")
            .with("b.example.org TXT v=spf1 -all exp=why.example.org")
            .with("why.example.org TXT Go away %{i}")
            .explained_as("Go away 192.0.2.3")
            .matches(Fail, "all"),
        case("domain macro is redirect target", "redirect=b.example.org")
            .with("b.example.org TXT v=spf1 exists:%{d}.x.example.org -all")
            .with("b.example.org.x.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{d}.x.example.org"),
        case("counts as lookup", format!("{} redirect=b.example.org", include_terms(10)))
            .with_all(include_targets(10))
            .with("b.example.org TXT v=spf1 -all")
            .ends_in(PermError),
        case("uppercase modifier name", "REDIRECT=b.example.org")
            .with("b.example.org TXT v=spf1 -all")
            .matches(Fail, "all"),
    ])
    .await;
}

#[tokio::test]
async fn explanations() {
    check_all([
        case("basic", "-all exp=why.example.org")
            .with("why.example.org TXT See http://example.com/why")
            .explained_as("See http://example.com/why")
            .matches(Fail, "all"),
        case("macros expanded", "-all exp=why.example.org")
            .with("why.example.org TXT %{i} is not allowed to send for %{d}")
            .explained_as("192.0.2.3 is not allowed to send for example.com")
            .matches(Fail, "all"),
        case("escapes", "-all exp=why.example.org")
            .with("why.example.org TXT a%_b%-c%%d")
            .explained_as("a b%20c%d")
            .matches(Fail, "all"),
        case("ipv6 client macro", "-all exp=why.example.org")
            .with("why.example.org TXT %{c}")
            .with_client("2001:db8::1")
            .explained_as("2001:db8::1")
            .matches(Fail, "all"),
        case("sender macros", "-all exp=why.example.org")
            .with("why.example.org TXT %{s} %{l} %{o}")
            .explained_as("user@example.com user example.com")
            .matches(Fail, "all"),
        case("spaces allowed in text", "-all exp=why.example.org")
            .with("why.example.org TXT no   way")
            .explained_as("no   way")
            .matches(Fail, "all"),
        case("only for fail softfail", "~all exp=why.example.org")
            .with("why.example.org TXT nope")
            .matches(SoftFail, "all"),
        case("only for fail neutral", "?all exp=why.example.org")
            .with("why.example.org TXT nope")
            .matches(Neutral, "all"),
        case("missing record uses default", "-all exp=why.example.org")
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("multiple txt uses default", "-all exp=why.example.org")
            .with("why.example.org TXT one")
            .with("why.example.org TXT two")
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("servfail uses default", "-all exp=why.example.org")
            .with("why.example.org SERVFAIL TXT")
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("non ascii uses default", "-all exp=why.example.org")
            .with("why.example.org TXT café")
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("bad macro uses default", "-all exp=why.example.org")
            .with("why.example.org TXT %{q}")
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("too long uses default", "-all exp=why.example.org")
            .with(format!("why.example.org TXT {}", "x".repeat(600)))
            .explained_as(DEFAULT_TEXT)
            .matches(Fail, "all"),
        case("invalid domain spec is permerror", "-all exp=nodot").ends_in(PermError),
        case("duplicate is permerror", "-all exp=a.example.org exp=b.example.org").ends_in(PermError),
        case("empty is permerror", "-all exp=").ends_in(PermError),
        case("default explanation without exp", "-all").explained_as(DEFAULT_TEXT).matches(Fail, "all"),
        case("fail from mechanism", "-ip4:192.0.2.3 exp=why.example.org")
            .with("why.example.org TXT blocked %{i}")
            .explained_as("blocked 192.0.2.3")
            .matches(Fail, "ip4:192.0.2.3"),
        case("validated domain unknown", "-all exp=why.example.org")
            .with("why.example.org TXT %{p}")
            .explained_as("unknown")
            .matches(Fail, "all"),
        case("url escaped uppercase", "-all exp=why.example.org")
            .with("why.example.org TXT %{S}")
            .with_sender("us er@example.com")
            .explained_as("us%20er%40example.com")
            .matches(Fail, "all"),
        case("exp not counted as lookup", format!("{} -all exp=why.example.org", include_terms(10)))
            .with_all(include_targets(10))
            .with("why.example.org TXT ok")
            .explained_as("ok")
            .matches(Fail, "all"),
    ])
    .await;
}
