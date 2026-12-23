using Mta.Mime;

namespace Mta.Fuzz.Recording;

internal static class Program
{
    private static readonly Dictionary<string, Func<byte[], object?>> Targets = new()
    {
        ["auth-headers"] = AuthenticationAnswers.OfHeaders,
        ["dkim"] = AuthenticationAnswers.OfDkim,
        ["dmarc-aggregate"] = AuthenticationAnswers.OfAggregateReport,
        ["spf"] = AuthenticationAnswers.OfSpf,
        ["dns-message"] = NetworkAnswers.OfDnsMessage,
        ["mta-sts"] = NetworkAnswers.OfMtaSts,
        ["tls-rpt"] = NetworkAnswers.OfTlsReporting,
        ["dsn-arf"] = MessageAnswers.OfInboundReport,
        ["eightbit-downgrade"] = MessageAnswers.OfDowngrade,
        ["message-builder"] = MessageAnswers.OfBuilder,
        ["mime"] = MessageAnswers.OfMime,
        ["smtp-client"] = SmtpAnswers.OfClient,
        ["smtp-protocol"] = SmtpAnswers.OfProtocol,
        ["smtp-session"] = SmtpAnswers.OfSession,
        ["verp"] = TokenAnswers.OfBounceAddress,
    };

    private static async Task Main(string[] arguments)
    {
        string root = Path.GetFullPath(arguments[0]);
        MimeCharsets.RegisterCodePages();
        Shared.LoadKey(Path.Combine(root, "src/eggmail-auth/tests/fixtures/keys/test-rsa-2048.key"));

        string fuzz = Path.Combine(root, "fuzz");
        foreach (var (name, answer) in Targets)
        {
            var answers = Inputs(fuzz, name).Select(input => new { input.File, Answer = answer(input.Content) }).ToList();
            Shared.Write(Path.Combine(fuzz, "answers", name + ".json"), answers);
            Console.WriteLine($"{name}: {answers.Count}");
        }

        Shared.Write(Path.Combine(fuzz, "answers", "names-and-tokens.json"), TokenAnswers.OfNamesAndTokens());
        Shared.Write(Path.Combine(root, "src/eggmail-dkim/tests/fixtures/mimekit.json"), await MimeKitDkim.RecordAsync());
        Shared.Write(Path.Combine(root, "src/eggmail-auth/tests/fixtures/mimekit.json"), await MimeKitArc.RecordAsync());
        Shared.Write(Path.Combine(root, "src/eggmail-mime/tests/fixtures/mimekit.json"), MimeKitMessages.Record());
    }

    private static IEnumerable<(string File, byte[] Content)> Inputs(string fuzz, string target) =>
        from kind in new[] { "corpus", "regressions" }
        let folder = Path.Combine(fuzz, kind, target)
        where Directory.Exists(folder)
        from path in Directory.GetFiles(folder).Order(StringComparer.Ordinal)
        select (kind + "/" + Path.GetFileName(path), File.ReadAllBytes(path));
}
