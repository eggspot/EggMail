using System.Text;
using MimeKit;
using MimeKit.Cryptography;
using Mta.Auth.Arc;
using Mta.Auth.AuthenticationResults;
using Mta.Dkim;
using Org.BouncyCastle.Security;

namespace Mta.Fuzz.Recording;

internal static class MimeKitArc
{
    private const string Selector = "arc1";
    private const string DefaultBody = "Hello,\r\n\r\nThis is the body.\r\n";
    private static readonly string[] Hops = ["a.example", "b.example", "c.example", "d.example", "e.example"];
    private static readonly string[] SignedHeaders = ["From", "To", "Subject", "Date", "Message-ID", "MIME-Version", "Content-Type"];

    private sealed class Sealer(string sealingDomain, string incoming)
        : ArcSigner(DotNetUtilities.GetRsaKeyPair(Shared.Key).Private, sealingDomain, MimeKitArc.Selector, DkimSignatureAlgorithm.RsaSha256)
    {
        protected override Task<MimeKit.Cryptography.AuthenticationResults> GenerateArcAuthenticationResultsAsync(FormatOptions options, MimeMessage message, CancellationToken cancellationToken) =>
            Task.FromResult(GenerateArcAuthenticationResults(options, message, cancellationToken));

        protected override MimeKit.Cryptography.AuthenticationResults GenerateArcAuthenticationResults(FormatOptions options, MimeMessage message, CancellationToken cancellationToken)
        {
            var results = new MimeKit.Cryptography.AuthenticationResults("mx." + Domain);
            results.Results.Add(new MimeKit.Cryptography.AuthenticationMethodResult("spf", "pass"));
            results.Results.Add(new MimeKit.Cryptography.AuthenticationMethodResult("arc", incoming));
            return results;
        }
    }

    private static string Original(string body = DefaultBody) =>
        "Received: from client (client.example.org [192.0.2.7])\r\n\tby mx.origin.example with ESMTP id abc123;\r\n\tMon, 12 Oct 2026 11:59:59 +0000\r\n"
        + "From: Alice <alice@origin.example>\r\nTo: Bob <bob@dest.example>\r\nSubject: Test message\r\nDate: Mon, 12 Oct 2026 12:00:00 +0000\r\n"
        + "Message-ID: <1234@origin.example>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n" + body;

    private static IEnumerable<string> Bodies() =>
    [
        DefaultBody,
        "body   with   spaces  \r\nand\ttabs\t\r\n\r\n\r\n",
        new string('x', 900) + "\r\n" + string.Join("\r\n", Enumerable.Range(0, 200).Select(row => "row " + row + "  ")) + "\r\n",
        "",
    ];

    private static string MimeKitHop(string message, string domain, string incoming)
    {
        var parsed = MimeKitDkim.Load(message);
        new Sealer(domain, incoming).Sign(MimeKitDkim.Wire, parsed, SignedHeaders);
        return MimeKitDkim.OnTheWire(parsed);
    }

    private static async Task<ArcChainResult> ValidateAsync(string message) =>
        await new ArcValidator(new SameEverywhereResolver(DkimKeyTools.FormatDnsTxtValue(Shared.Key))).ValidateAsync(Encoding.Latin1.GetBytes(message));

    private static async Task<string> OurHopAsync(string message, string domain)
    {
        var incoming = await ValidateAsync(message);
        var results = new AuthenticationResultsBuilder("mx." + domain)
            .AddFragment("spf=pass smtp.mailfrom=alice@origin.example")
            .AddFragment("dkim=pass header.d=origin.example")
            .AddFragment(ArcAuthenticationResults.Format(incoming));
        using var key = System.Security.Cryptography.RSA.Create(Shared.Key.ExportParameters(true));
        using var sealer = new Auth.Arc.ArcSealer(new ArcSealerOptions { Domain = domain, Selector = Selector, Clock = Shared.Clock }, key);
        var sealing = sealer.Seal(Encoding.Latin1.GetBytes(message), results, incoming);
        MimeKitDkim.Require(sealing.IsSealed, "not sealed: " + sealing.NotSealedReason);
        return sealing.Headers + message;
    }

    private static string MimeKitVerdict(string message) =>
        new ArcVerifier(new SameKeyLocator()).Verify(MimeKitDkim.Wire, MimeKitDkim.Load(message)).Chain.ToString();

    private static async Task<object> RecordedAsync(string name, string message)
    {
        var ours = await ValidateAsync(message);
        string theirs = MimeKitVerdict(message);
        MimeKitDkim.Require(ours.Status.ToString() == theirs, $"{name}: ours {ours.Status}, MimeKit {theirs}");
        return new
        {
            Name = name,
            Status = ours.Status.ToString(),
            Failure = Shared.NameUnless(ours.Failure, ArcFailure.None),
            ours.InstanceCount,
            ours.SealDomains,
            Message = message,
        };
    }

    private static string Changed(string text, string find, string replacement)
    {
        int start = text.IndexOf(find, StringComparison.Ordinal);
        MimeKitDkim.Require(start >= 0, "not found: " + find);
        return text[..start] + replacement + text[(start + find.Length)..];
    }

    public static async Task<object> RecordAsync()
    {
        var chains = new List<object>();
        foreach (var (body, index) in Bodies().Select((body, index) => (body, index)))
        {
            chains.Add(await RecordedAsync($"one hop of MimeKit, body {index + 1}", MimeKitHop(Original(body), Hops[0], "none")));
        }

        string five = Original();
        foreach (string hop in Hops)
        {
            five = MimeKitHop(five, hop, hop == Hops[0] ? "none" : "pass");
        }

        chains.Add(await RecordedAsync("five hops of MimeKit", five));
        string first = MimeKitHop(Original(), Hops[0], "none");
        chains.Add(await RecordedAsync("our hop between two of MimeKit", MimeKitHop(await OurHopAsync(first, Hops[1]), Hops[2], "pass")));
        chains.Add(await RecordedAsync("MimeKit seals a chain that was already broken", MimeKitHop(Changed(await OurHopAsync(Original(), Hops[0]), "Hello,", "Hullo,"), Hops[1], "fail")));

        var ours = new List<object>();
        foreach (string body in Bodies())
        {
            string message = Original(body);
            for (int count = 1; count <= Hops.Length; count++)
            {
                string sealedMessage = await OurHopAsync(message, Hops[count - 1]);
                MimeKitDkim.Require(MimeKitVerdict(sealedMessage) == "Pass", "MimeKit refused our chain");
                ours.Add(new { Hop = Hops[count - 1], Headers = sealedMessage[..^message.Length], Message = message });
                message = sealedMessage;
                if (body != DefaultBody)
                {
                    break;
                }
            }
        }

        string three = await OurHopAsync(await OurHopAsync(await OurHopAsync(Original(), Hops[0]), Hops[1]), Hops[2]);
        chains.Add(await RecordedAsync("a changed body", Changed(three, "This is the body.", "This is the BODY.")));
        chains.Add(await RecordedAsync("a changed subject", Changed(three, "Subject: Test message", "Subject: Other")));
        chains.Add(await RecordedAsync("changed results of the first hop", Changed(three, "ARC-Authentication-Results: i=1; mx.a.example; spf=pass", "ARC-Authentication-Results: i=1; mx.a.example; spf=fail")));
        return new { Chains = chains, AcceptedByMimeKit = ours };
    }
}
