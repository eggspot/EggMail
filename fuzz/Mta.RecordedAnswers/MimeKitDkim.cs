using System.Security.Cryptography;
using System.Text;
using MimeKit;
using MimeKit.Cryptography;
using Mta.Dkim;
using Org.BouncyCastle.Crypto;
using Org.BouncyCastle.Security;
using MkSigner = MimeKit.Cryptography.DkimSigner;
using MkVerifier = MimeKit.Cryptography.DkimVerifier;

namespace Mta.Fuzz.Recording;

internal sealed class SameKeyLocator : DkimPublicKeyLocatorBase
{
    public override AsymmetricKeyParameter LocatePublicKey(string methods, string domain, string selector, CancellationToken cancellationToken = default) =>
        PublicKeyFactory.CreateKey(Shared.Key.ExportSubjectPublicKeyInfo());

    public override Task<AsymmetricKeyParameter> LocatePublicKeyAsync(string methods, string domain, string selector, CancellationToken cancellationToken = default) =>
        Task.FromResult(LocatePublicKey(methods, domain, selector, cancellationToken));
}

internal static class MimeKitDkim
{
    public static readonly FormatOptions Wire = WithCrlf();

    private const string Head = "From: Alice <alice@example.com>\r\nTo: Bob <bob@example.net>\r\nDate: Mon, 12 Oct 2026 12:00:00 +0000\r\nMessage-ID: <m1@example.com>\r\nMIME-Version: 1.0\r\n";
    private static readonly string[] SignedHeaders = ["From", "To", "Subject", "Date", "Message-ID", "MIME-Version", "Content-Type", "In-Reply-To", "References", "Reply-To"];
    private static readonly DkimCanonicalization[] Canonicalizations = [DkimCanonicalization.Relaxed, DkimCanonicalization.Simple];

    private static FormatOptions WithCrlf()
    {
        var options = FormatOptions.Default.Clone();
        options.NewLineFormat = NewLineFormat.Dos;
        return options;
    }

    public static MimeMessage Load(string message)
    {
        using var stream = new MemoryStream(Encoding.Latin1.GetBytes(message));
        return MimeMessage.Load(stream);
    }

    public static string OnTheWire(MimeMessage message)
    {
        using var stream = new MemoryStream();
        message.WriteTo(Wire, stream);
        return Encoding.Latin1.GetString(stream.ToArray());
    }

    private static IEnumerable<string> Shapes() => new[]
    {
        "Subject: Plain\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello,\r\n\r\nThis is the body.\r\n",
        "Subject: A rather long subject line that will need to be folded because it is longer than seventy eight characters\r\nContent-Type: text/plain\r\n\r\nbody\r\n",
        "Subject:\tTabbed   subject  \r\nContent-Type: text/plain\r\n\r\nbody   with   spaces  \r\nand\ttabs\t\r\n",
        "Subject: Trailing blank lines\r\nContent-Type: text/plain\r\n\r\nline one\r\n\r\nline three\r\n\r\n\r\n\r\n",
        "Subject: Leading blank lines\r\nContent-Type: text/plain\r\n\r\n\r\n\r\nafter blanks\r\n",
        "Subject: Whitespace-only trailing lines\r\nContent-Type: text/plain\r\n\r\ntext\r\n   \r\n\t\r\n",
        "Subject: Empty body\r\nContent-Type: text/plain\r\n\r\n",
        "Subject: Multipart\r\nContent-Type: multipart/alternative; boundary=\"bound\"\r\n\r\n--bound\r\nContent-Type: text/plain\r\n\r\nplain part\r\n--bound\r\nContent-Type: text/html\r\n\r\n<p>html  part</p>\r\n--bound--\r\n",
        "Subject: Duplicates\r\nComments: first\r\nComments: second\r\nContent-Type: text/plain\r\n\r\nbody\r\n",
        "Subject: Long lines\r\nContent-Type: text/plain\r\n\r\n" + new string('x', 900) + "\r\n" + string.Join("\r\n", Enumerable.Range(0, 40).Select(row => "row " + row + "  ")) + "\r\n",
        "Subject: Reply\r\nIn-Reply-To: <a@example.org>\r\nReferences: <a@example.org>\r\n <b@example.org>\r\nReply-To: Alice <alice@example.com>\r\nContent-Type: text/plain\r\n\r\nreply body\r\n",
    }.Select(rest => Head + rest);

    private static IEnumerable<string> RandomMessages()
    {
        var random = new Random(2026);
        string[] words = ["alpha", "beta", " ", "  ", "\t", "gamma ", " delta", "x\ty"];
        for (int message = 0; message < 100; message++)
        {
            var body = new StringBuilder();
            int lines = random.Next(0, 12);
            for (int line = 0; line < lines; line++)
            {
                int count = random.Next(0, 6);
                for (int word = 0; word < count; word++)
                {
                    body.Append(words[random.Next(words.Length)]);
                }

                body.Append("\r\n");
            }

            if (random.Next(4) == 0)
            {
                body.Append("no final newline");
            }

            yield return Head + "Subject: Random\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n" + body;
        }
    }

    private static IEnumerable<(string Message, DkimCanonicalization Header, DkimCanonicalization Body)> Cases() =>
        (from shape in Shapes() from header in Canonicalizations from body in Canonicalizations select (shape, header, body))
        .Concat(RandomMessages().Select((message, index) => (message, Canonicalizations[index % 2], Canonicalizations[index / 2 % 2])));

    public static async Task<object> RecordAsync()
    {
        var verifier = new Dkim.DkimVerifier(new SameEverywhereResolver(DkimKeyTools.FormatDnsTxtValue(Shared.Key)), new DkimVerifierOptions { Clock = Shared.Clock });
        var cases = new List<object>();
        foreach (var (message, header, body) in Cases())
        {
            string signed = SignedByMimeKit(message, header, body);
            var result = (await verifier.VerifyAsync(Encoding.Latin1.GetBytes(signed))).Single();
            Require(result.IsPass, "our verifier refused a signature of MimeKit: " + result.Reason);
            string[] fields = [Field(message, header, body, oversigns: true), Field(message, header, body, oversigns: false)];
            foreach (string field in fields)
            {
                var parsed = Load(field + message);
                Require(new MkVerifier(new SameKeyLocator()).Verify(Wire, parsed, parsed.Headers.First(candidate => candidate.Id == HeaderId.DkimSignature)), "MimeKit refused our signature");
            }

            cases.Add(new
            {
                Header = header.ToString(),
                Body = body.ToString(),
                Message = message,
                SignedByMimeKit = signed,
                OversignedByUs = fields[0],
                SignedByUs = fields[1],
            });
        }

        return cases;
    }

    private static string Field(string message, DkimCanonicalization header, DkimCanonicalization body, bool oversigns)
    {
        using var key = RSA.Create(Shared.Key.ExportParameters(true));
        using var signer = new Dkim.DkimSigner(
            new DkimSignerOptions
            {
                Domain = "example.com",
                Selector = "sel",
                HeaderCanonicalization = header,
                BodyCanonicalization = body,
                OversignHeaders = oversigns,
                Clock = Shared.Clock,
            },
            key);
        return signer.Sign(Encoding.Latin1.GetBytes(message));
    }

    private static string SignedByMimeKit(string message, DkimCanonicalization header, DkimCanonicalization body)
    {
        using var key = new MemoryStream(Encoding.ASCII.GetBytes(Shared.Key.ExportRSAPrivateKeyPem()));
        var signer = new MkSigner(key, "example.com", "sel", DkimSignatureAlgorithm.RsaSha256)
        {
            HeaderCanonicalizationAlgorithm = (DkimCanonicalizationAlgorithm)(int)header,
            BodyCanonicalizationAlgorithm = (DkimCanonicalizationAlgorithm)(int)body,
        };
        var parsed = Load(message);
        signer.Sign(Wire, parsed, SignedHeaders);
        return OnTheWire(parsed);
    }

    public static void Require(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }
}
