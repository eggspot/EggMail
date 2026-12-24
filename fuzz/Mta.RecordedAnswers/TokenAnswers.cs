using Mta.Core;
using Mta.Dns;
using Mta.Dsn;

namespace Mta.Fuzz.Recording;

internal static class TokenAnswers
{
    private static readonly DateTimeOffset Now = new(2026, 10, 13, 12, 0, 0, TimeSpan.Zero);
    private static readonly byte[] ActiveKey = Enumerable.Range(0, 32).Select(index => (byte)(index * 7 + 1)).ToArray();
    private static readonly byte[] RetiredKey = Enumerable.Range(0, 32).Select(index => (byte)(255 - index)).ToArray();
    private static readonly VerpCodec Ring = new(new Dictionary<int, byte[]> { [0] = ActiveKey, [3] = RetiredKey }, 0);
    private static readonly VerpCodec RetiredRing = new(new Dictionary<int, byte[]> { [3] = RetiredKey }, 3);

    private static readonly string[] Names =
    [
        "example.com", "EXAMPLE.Com", "example.com.", "sub.example.co.uk", "bücher.example", "BÜCHER.example", "faß.de", "straße.example", "münchen.example.",
        "日本語.jp", "例え.テスト", "пример.рф", "παράδειγμα.δοκιμή", "ви́ка.example", "tiếng-việt.vn", "thưđiệntử.vn", "đặt-hàng.example", "ｅｘａｍｐｌｅ.com", "example。com",
        "xn--bcher-kva.example", "XN--BCHER-KVA.example", "xn--a.example", "a_b.example", "_dmarc.example.com", "-a.example", "a-.example", "a..example", "", ".",
        "1.2.3.4", "example.123", "example.0x1f", "a\u200Db.example", "a\u00ADb.example", "نامه‌ای.com", "☃.example", "💌.example", "İstanbul.example", "ⓔgg.example",
        new string('a', 63) + ".example", new string('a', 64) + ".example", string.Join('.', Enumerable.Repeat("abcdefghi", 25)) + ".abc", string.Join('.', Enumerable.Repeat("abcdefghi", 26)),
    ];

    private static readonly string[] Mailboxes =
    [
        "alice@example.com", "Alice.Smith+tag@Example.COM", "\"quoted local\"@example.com", "\"a\\\"b\"@example.com", "björn@example.com", "alice@[192.0.2.1]", "alice@[IPv6:2001:db8::1]",
        "a..b@example.com", ".a@example.com", "a@b", "@example.com", "alice@", "alice", "a@b@example.com", "nguyễn@thư.vn", new string('l', 64) + "@example.com", new string('l', 65) + "@example.com",
    ];

    public static object OfBounceAddress(byte[] input)
    {
        string text = Shared.Utf8OrLatin1(input);
        int at = text.LastIndexOf('@');
        if (!Ring.TryDecode(at >= 0 ? text[..at] : text, Now, TimeSpan.FromDays(14), out var token))
        {
            return new { Token = (object?)null };
        }

        return new
        {
            Token = new
            {
                token.TenantId,
                DomainIdPrefix = token.DomainIdPrefix.ToString("x16"),
                IssuedAt = token.IssuedAt.ToUnixTimeSeconds(),
                token.KeyId,
                DestinationTag = token.BoundToDestination ? token.DestinationTag : (uint?)null,
            },
            Destination = at >= 0 ? Ring.CheckDestination(token, text[(at + 1)..]).ToString() : null,
        };
    }

    public static object OfNamesAndTokens() => new
    {
        DnsNames = Names.Select(name => new[] { name, DnsName.TryNormalize(name, out string? normalized) ? normalized : null }),
        MailDomains = Names.Select(name => new[] { name, EmailAddress.TryParse("a@" + name, true, out var address) ? address.Domain : null }),
        Mailboxes = Mailboxes.Select(mailbox => new { Mailbox = mailbox, Ascii = Address(mailbox, false), Utf8 = Address(mailbox, true) }),
        BounceTokens = Bounces(),
        RewrittenSenders = Senders(),
        HopMarkers = Hops(),
    };

    private static string? Address(string mailbox, bool allowUtf8) => EmailAddress.TryParse(mailbox, allowUtf8, out var address) ? address.ToString() : null;

    private static IEnumerable<object> Bounces() =>
        from ring in new[] { Ring, RetiredRing }
        from tenant in new[] { "0192a5c0-0000-7000-8000-000000000001", "f1e2d3c4-b5a6-4978-8697-a5b4c3d2e1f0" }
        from destination in new[] { null, "gmail.com", "GMAIL.com.", "bücher.example" }
        from hours in new[] { 0, 311 }
        let domain = "0192a5c0-1111-7000-8000-00000000000a"
        select new
        {
            KeyId = ring.ActiveKeyId,
            Tenant = tenant,
            Domain = domain,
            Destination = destination,
            IssuedAt = Now.AddHours(-hours).ToUnixTimeSeconds(),
            LocalPart = ring.CreateLocalPart(Guid.Parse(tenant), Guid.Parse(domain), Now.AddHours(-hours), destination),
        };

    private static IEnumerable<object> Senders() =>
        from ring in new[] { Ring, RetiredRing }
        from sender in new[] { ("sender.test", "bob"), ("Sender.TEST", "Bob.Smith+tag"), ("sender.test", "björn"), ("sender.test", "a=b"), (new string('d', 40) + ".example", new string('l', 40)) }
        from days in new[] { 0, 700 }
        select new
        {
            KeyId = ring.ActiveKeyId,
            Domain = sender.Item1,
            LocalPart = sender.Item2,
            At = Now.AddDays(days).ToUnixTimeSeconds(),
            Rewritten = new SrsCodec(ring).CreateLocalPart(sender.Item1, sender.Item2, Now.AddDays(days)),
        };

    private static IEnumerable<object> Hops() =>
        from ring in new[] { Ring, RetiredRing }
        from body in new[] { "", "body\r\n" }
        from hops in new[] { 1, 2, 3 }
        select new { KeyId = ring.ActiveKeyId, Body = body, Hops = hops, Value = new ForwardHopMarker(ring).CreateValue(hops, System.Text.Encoding.ASCII.GetBytes(body)) };
}
