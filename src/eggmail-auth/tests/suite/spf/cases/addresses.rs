use eggmail_auth::spf::SpfStatus::{Fail, Pass, PermError, TempError};

use crate::spf::cases::{case, check_all, mail_exchangers, reverse_names};

#[tokio::test]
async fn ip4_mechanisms() {
    check_all([
        case("exact", "ip4:192.0.2.3 -all").matches(Pass, "ip4:192.0.2.3"),
        case("slash 32", "ip4:192.0.2.3/32 -all").matches(Pass, "ip4:192.0.2.3/32"),
        case("cidr 24 match", "ip4:192.0.2.0/24 -all").matches(Pass, "ip4:192.0.2.0/24"),
        case("cidr 24 no match", "ip4:192.0.2.0/24 -all").with_client("192.0.3.3").matches(Fail, "all"),
        case("cidr 26 boundary in", "ip4:192.0.2.64/26 -all")
            .with_client("192.0.2.127")
            .matches(Pass, "ip4:192.0.2.64/26"),
        case("cidr 26 boundary out", "ip4:192.0.2.64/26 -all").with_client("192.0.2.128").matches(Fail, "all"),
        case("cidr 31", "ip4:192.0.2.2/31 -all").matches(Pass, "ip4:192.0.2.2/31"),
        case("cidr 0 matches all", "ip4:0.0.0.0/0 -all").with_client("203.0.113.9").matches(Pass, "ip4:0.0.0.0/0"),
        case("cidr 33 is error", "ip4:192.0.2.0/33").ends_in(PermError),
        case("cidr leading zero is error", "ip4:192.0.2.0/024").ends_in(PermError),
        case("cidr empty is error", "ip4:192.0.2.0/").ends_in(PermError),
        case("cidr double is error", "ip4:192.0.2.0/24/24").ends_in(PermError),
        case("octet 256 is error", "ip4:192.0.2.256").ends_in(PermError),
        case("three octets is error", "ip4:192.0.2").ends_in(PermError),
        case("leading zero octet is error", "ip4:192.0.02.1").ends_in(PermError),
        case("missing argument is error", "ip4").ends_in(PermError),
        case("empty argument is error", "ip4:").ends_in(PermError),
        case("hostname is error", "ip4:mail.example.com").ends_in(PermError),
        case("ignores ipv6 client", "ip4:0.0.0.0/0 -all").with_client("2001:db8::3").matches(Fail, "all"),
        case("ipv4 mapped ipv6 client is ipv4", "ip4:192.0.2.0/24 -all")
            .with_client("::ffff:192.0.2.3")
            .matches(Pass, "ip4:192.0.2.0/24"),
        case("multiple networks", "ip4:10.0.0.0/8 ip4:198.51.100.0/24 ip4:192.0.2.0/24 -all")
            .matches(Pass, "ip4:192.0.2.0/24"),
    ])
    .await;
}

#[tokio::test]
async fn ip6_mechanisms() {
    check_all([
        case("prefix match", "ip6:2001:db8::/32 -all").with_client("2001:db8::1").matches(Pass, "ip6:2001:db8::/32"),
        case("exact", "ip6:2001:db8::1 -all").with_client("2001:db8::1").matches(Pass, "ip6:2001:db8::1"),
        case("exact no match", "ip6:2001:db8::1 -all").with_client("2001:db8::2").matches(Fail, "all"),
        case("prefix 64 no match", "ip6:2001:db8::/64 -all").with_client("2001:db8:0:1::5").matches(Fail, "all"),
        case("prefix 127 mid byte", "ip6:2001:db8::1/127 -all")
            .with_client("2001:db8::")
            .matches(Pass, "ip6:2001:db8::1/127"),
        case("prefix 0", "ip6:::/0 -all").with_client("2001:db8::77").matches(Pass, "ip6:::/0"),
        case("prefix 129 is error", "ip6:2001:db8::/129").ends_in(PermError),
        case("garbage is error", "ip6:zzz").ends_in(PermError),
        case("ipv4 text is error", "ip6:192.0.2.1").ends_in(PermError),
        case("bracketed is error", "ip6:[2001:db8::1]").ends_in(PermError),
        case("scope id is error", "ip6:fe80::1%eth0").ends_in(PermError),
        case("ignores ipv4 client", "ip6:::/0 -all").matches(Fail, "all"),
        case("uppercase hex", "ip6:2001:DB8::/32 -all").with_client("2001:db8::9").matches(Pass, "ip6:2001:DB8::/32"),
        case("missing argument is error", "ip6").ends_in(PermError),
    ])
    .await;
}

#[tokio::test]
async fn a_mechanisms() {
    check_all([
        case("current domain", "a -all").with("example.com A 192.0.2.3").matches(Pass, "a"),
        case("other domain", "a:mail.example.org -all")
            .with("mail.example.org A 192.0.2.3")
            .matches(Pass, "a:mail.example.org"),
        case("cidr 24", "a/24 -all").with("example.com A 192.0.2.99").matches(Pass, "a/24"),
        case("cidr 24 no match", "a/24 -all").with("example.com A 198.51.100.1").matches(Fail, "all"),
        case("other domain and cidr", "a:mail.example.org/24 -all")
            .with("mail.example.org A 192.0.2.200")
            .matches(Pass, "a:mail.example.org/24"),
        case("ipv6 client uses aaaa", "a -all")
            .with("example.com AAAA 2001:db8::1")
            .with_client("2001:db8::1")
            .matches(Pass, "a"),
        case("ipv6 client ignores a records", "a -all")
            .with("example.com A 192.0.2.3")
            .with_client("2001:db8::1")
            .matches(Fail, "all"),
        case("ipv6 cidr 64", "a//64 -all")
            .with("example.com AAAA 2001:db8::1")
            .with_client("2001:db8::ffff")
            .matches(Pass, "a//64"),
        case("ipv6 cidr 64 no match", "a//64 -all")
            .with("example.com AAAA 2001:db8::1")
            .with_client("2001:db8:0:1::1")
            .matches(Fail, "all"),
        case("dual cidr ipv4 client", "a/24//64 -all").with("example.com A 192.0.2.50").matches(Pass, "a/24//64"),
        case("dual cidr ipv6 client", "a/24//64 -all")
            .with("example.com AAAA 2001:db8::1")
            .with_client("2001:db8::abcd")
            .matches(Pass, "a/24//64"),
        case("ipv6 cidr only keeps ipv4 exact", "a//64 -all").with("example.com A 192.0.2.50").matches(Fail, "all"),
        case("domain and dual cidr", "a:mail.example.org/24//64 -all")
            .with("mail.example.org A 192.0.2.50")
            .matches(Pass, "a:mail.example.org/24//64"),
        case("cidr 33 is error", "a/33").ends_in(PermError),
        case("cidr6 129 is error", "a//129").ends_in(PermError),
        case("empty domain is error", "a:").ends_in(PermError),
        case("empty cidr is error", "a:mail.example.org/").ends_in(PermError),
        case("bare slash is error", "a/").ends_in(PermError),
        case("double slash only is error", "a//").ends_in(PermError),
        case("triple slash is error", "a///64").ends_in(PermError),
        case("domain without top label is error", "a:foo").ends_in(PermError),
        case("numeric top label is error", "a:example.123").ends_in(PermError),
        case("no address records is void", "a -all").matches(Fail, "all"),
        case("two void lookups allowed", "a:v1.example.org a:v2.example.org -all").matches(Fail, "all"),
        case("three void lookups is permerror", "a:v1.example.org a:v2.example.org a:v3.example.org -all")
            .ends_in(PermError),
        case("servfail is temperror", "a -all").with("example.com SERVFAIL A").ends_in(TempError),
        case("follows cname", "a:mail.example.org -all")
            .with("mail.example.org CNAME real.example.org")
            .with("real.example.org A 192.0.2.3")
            .matches(Pass, "a:mail.example.org"),
        case("overlong label never matches", format!("a:{}.example.org -all", "x".repeat(64))).matches(Fail, "all"),
        case("negative qualifier", "-a +all").with("example.com A 192.0.2.3").matches(Fail, "a"),
        case("multiple addresses", "a -all")
            .with("example.com A 198.51.100.1")
            .with("example.com A 192.0.2.3")
            .matches(Pass, "a"),
    ])
    .await;
}

#[tokio::test]
async fn mx_mechanisms() {
    check_all([
        case("current domain", "mx -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "mx"),
        case("other domain", "mx:example.org -all")
            .with("example.org MX 10 mail.example.org")
            .with("mail.example.org A 192.0.2.3")
            .matches(Pass, "mx:example.org"),
        case("cidr 24", "mx/24 -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com A 192.0.2.99")
            .matches(Pass, "mx/24"),
        case("second exchange", "mx -all")
            .with("example.com MX 10 a.example.com")
            .with("example.com MX 20 b.example.com")
            .with("a.example.com A 198.51.100.1")
            .with("b.example.com A 192.0.2.3")
            .matches(Pass, "mx"),
        case("ipv6", "mx -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com AAAA 2001:db8::25")
            .with_client("2001:db8::25")
            .matches(Pass, "mx"),
        case("ipv6 cidr", "mx//64 -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com AAAA 2001:db8::25")
            .with_client("2001:db8::99")
            .matches(Pass, "mx//64"),
        case("no match", "mx -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com A 198.51.100.1")
            .matches(Fail, "all"),
        case("no mx records is void and no implicit mx", "mx -all")
            .with("example.com A 192.0.2.3")
            .matches(Fail, "all"),
        case("ten exchanges last matches", "mx -all").with_all(mail_exchangers(10)).matches(Pass, "mx"),
        case("eleven exchanges is permerror", "mx -all").with_all(mail_exchangers(11)).ends_in(PermError),
        case("null mx is skipped", "mx -all").with("example.com MX 0 .").matches(Fail, "all"),
        case("servfail on mx query", "mx -all").with("example.com SERVFAIL MX").ends_in(TempError),
        case("servfail on exchange address", "mx -all")
            .with("example.com MX 10 mail.example.com")
            .with("mail.example.com SERVFAIL A")
            .ends_in(TempError),
        case("two void exchanges then match", "mx -all")
            .with("example.com MX 10 n1.example.com")
            .with("example.com MX 20 n2.example.com")
            .with("example.com MX 30 mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "mx"),
        case("void exchanges of one mechanism count once", "mx -all")
            .with("example.com MX 10 n1.example.com")
            .with("example.com MX 20 n2.example.com")
            .with("example.com MX 30 n3.example.com")
            .with("example.com MX 40 mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "mx"),
        case("ipv4 exchanges and an ipv6 client", "mx ip6:2001:db8::/32 -all")
            .with_all(mail_exchangers(5))
            .with_client("2001:db8::25")
            .matches(Pass, "ip6:2001:db8::/32"),
        case("three void mechanisms is permerror", "mx:a.example.org mx:b.example.org mx:c.example.org -all")
            .with("a.example.org MX 10 n1.example.org")
            .with("b.example.org MX 10 n2.example.org")
            .with("c.example.org MX 10 n3.example.org")
            .ends_in(PermError),
        case("cidr 33 is error", "mx/33").ends_in(PermError),
        case("empty domain is error", "mx:").ends_in(PermError),
        case("preference order does not change result", "mx -all")
            .with("example.com MX 50 z.example.com")
            .with("example.com MX 5 a.example.com")
            .with("a.example.com A 192.0.2.3")
            .matches(Pass, "mx"),
    ])
    .await;
}

#[tokio::test]
async fn ptr_mechanisms() {
    check_all([
        case("validated", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "ptr"),
        case("explicit domain", "ptr:example.com -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "ptr:example.com"),
        case("domain differs", "ptr:example.org -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Fail, "all"),
        case("forward does not match", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.99")
            .matches(Fail, "all"),
        case("different domain", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR mail.other.org")
            .with("mail.other.org A 192.0.2.3")
            .matches(Fail, "all"),
        case("suffix without dot boundary", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR evilexample.com")
            .with("evilexample.com A 192.0.2.3")
            .matches(Fail, "all"),
        case("name equals domain", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR example.com")
            .with("example.com A 192.0.2.3")
            .matches(Pass, "ptr"),
        case("no ptr record", "ptr -all").matches(Fail, "all"),
        case("ptr servfail is no match", "ptr -all").with("3.2.0.192.in-addr.arpa SERVFAIL PTR").matches(Fail, "all"),
        case("forward servfail skips name", "ptr -all")
            .with("3.2.0.192.in-addr.arpa PTR bad.example.com")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("bad.example.com SERVFAIL A")
            .with("mail.example.com A 192.0.2.3")
            .matches(Pass, "ptr"),
        case("ipv6", "ptr -all")
            .with("1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6.arpa PTR mail.example.com")
            .with("mail.example.com AAAA 2001:db8::1")
            .with_client("2001:db8::1")
            .matches(Pass, "ptr"),
        case("tenth name is examined", "ptr -all").with_all(reverse_names(10)).matches(Pass, "ptr"),
        case("eleventh name is ignored", "ptr -all").with_all(reverse_names(11)).matches(Fail, "all"),
        case("does not count void", "ptr a:x1.example.org a:x2.example.org -all").matches(Fail, "all"),
        case("negative qualifier", "-ptr +all")
            .with("3.2.0.192.in-addr.arpa PTR mail.example.com")
            .with("mail.example.com A 192.0.2.3")
            .matches(Fail, "ptr"),
        case("with cidr is error", "ptr/24").ends_in(PermError),
    ])
    .await;
}

#[tokio::test]
async fn exists_mechanisms() {
    check_all([
        case("ip macro", "exists:%{ir}.rbl.example.org -all")
            .with("3.2.0.192.rbl.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{ir}.rbl.example.org"),
        case("no record", "exists:%{ir}.rbl.example.org -all").matches(Fail, "all"),
        case("servfail", "exists:%{ir}.rbl.example.org -all")
            .with("3.2.0.192.rbl.example.org SERVFAIL A")
            .ends_in(TempError),
        case("local part macro", "exists:%{l}.example.org -all")
            .with("user.example.org A 127.0.0.2")
            .matches(Pass, "exists:%{l}.example.org"),
        case("ipv6 nibbles", "exists:%{ir}.rbl.example.org -all")
            .with("1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.rbl.example.org A 127.0.0.2")
            .with_client("2001:db8::1")
            .matches(Pass, "exists:%{ir}.rbl.example.org"),
        case("missing argument is error", "exists").ends_in(PermError),
        case("empty argument is error", "exists:").ends_in(PermError),
        case("aaaa only is no match", "exists:x.example.org -all")
            .with("x.example.org AAAA 2001:db8::1")
            .matches(Fail, "all"),
        case("uppercase macro url escapes", "exists:%{L}.example.org -all")
            .with("us%2fer.example.org A 127.0.0.2")
            .with_sender("us/er@example.com")
            .matches(Pass, "exists:%{L}.example.org"),
        case("two void lookups allowed", "exists:a.example.org exists:b.example.org -all").matches(Fail, "all"),
        case("three void lookups is permerror", "exists:a.example.org exists:b.example.org exists:c.example.org -all")
            .ends_in(PermError),
        case("negative qualifier blocklist", "-exists:%{ir}.bl.example.org +all")
            .with("3.2.0.192.bl.example.org A 127.0.0.2")
            .matches(Fail, "exists:%{ir}.bl.example.org"),
    ])
    .await;
}
