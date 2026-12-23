using System.Buffers;
using Mta.Smtp.Protocol;

namespace Mta.Fuzz.Recording;

internal static class SmtpAnswers
{
    private const string ReadyForTls = "220 2.0.0 Ready to start TLS\r\n";
    private const string StartTls = "STARTTLS\r\n";
    private const string Reset = "RSET\r\n";
    private const string Quit = "QUIT\r\n";

    private static readonly SmtpParseOptions Options = new() { MaxLineLength = 512 };

    public static object OfClient(byte[] input)
    {
        var (outcome, sent) = SmtpClientTarget.Exchange(input);
        return new
        {
            Outcome = outcome is "delivered" or "not delivered" ? outcome : "gave up",
            Sent = QuittingWithoutReset(UpTo(Shared.Latin1(sent), StartTls)),
        };
    }

    public static object OfSession(byte[] input) => new { Transcript = UpTo(Shared.Latin1(SmtpSessionTarget.Exchange(input)), ReadyForTls) };

    private static string QuittingWithoutReset(string sent)
    {
        string transaction = sent.EndsWith(Reset + Quit, StringComparison.Ordinal) ? sent[..^Quit.Length] : sent;
        return transaction.EndsWith(Reset, StringComparison.Ordinal) ? transaction[..^Reset.Length] + Quit : sent;
    }

    private static string UpTo(string text, string last) =>
        text.IndexOf(last, StringComparison.Ordinal) is >= 0 and int start ? text[..(start + last.Length)] : text;

    public static object OfProtocol(byte[] input)
    {
        string text = Shared.Latin1(input);
        return new
        {
            Lines = Lines(input),
            WholeInput = Command(input),
            Reply = Reply(input),
            Data = Data(input),
            Plain = Sasl.TryParsePlain(input, out string authorizationId, out string userName, out string password) ? new[] { authorizationId, userName, password } : null,
            Xtext = Sasl.TryDecodeXtext(text, out string decoded) ? decoded : null,
            Capabilities = Capabilities(SmtpCapabilities.Parse(text.Split('\n').Select(line => line.TrimEnd('\r')))),
        };
    }

    private static object Lines(byte[] input)
    {
        var commands = new List<object>();
        var remaining = new ReadOnlySequence<byte>(input);
        byte[] scratch = new byte[Options.MaxLineLength + 1];
        while (!remaining.IsEmpty)
        {
            var status = SmtpLineScanner.TryGetLine(remaining, Options.MaxLineLength, scratch, out var line, out int consumed);
            if (status != LineStatus.Ok)
            {
                return new { Commands = commands, Ending = status.ToString() };
            }

            commands.Add(Command(line));
            remaining = remaining.Slice(consumed);
        }

        return new { Commands = commands, Ending = nameof(LineStatus.Incomplete) };
    }

    private static object Command(ReadOnlySpan<byte> line)
    {
        var error = SmtpCommandParser.TryParse(line, Options, out var command);
        if (error != SmtpParseError.None)
        {
            return new { Error = error.ToString() };
        }

        string verb = command.Verb.ToString();
        return command.Verb switch
        {
            SmtpVerb.Helo or SmtpVerb.Ehlo => new { Verb = verb, ClientName = command.Argument },
            SmtpVerb.Auth => new { Verb = verb, Mechanism = command.Argument, command.InitialResponse },
            SmtpVerb.Bdat => new { Verb = verb, Size = command.ChunkSize, IsLast = command.LastChunk },
            SmtpVerb.Mail => new
            {
                Verb = verb,
                Sender = Path(command),
                command.Mail.Size,
                BodyType = command.Mail.BodyType.ToString(),
                command.Mail.SmtpUtf8,
                command.Mail.Auth,
                command.Mail.EnvelopeId,
                ReturnsHeadersOnly = command.Mail.ReturnHeadersOnly,
            },
            SmtpVerb.Rcpt => new { Verb = verb, Recipient = Path(command), command.Rcpt.Notify, command.Rcpt.OriginalRecipient },
            _ => new { Verb = verb },
        };
    }

    private static string Path(SmtpCommand command) => command.Path.IsNull ? "" : command.Path.ToString();

    private static object Reply(byte[] input)
    {
        var buffer = new ReadOnlySequence<byte>(input);
        return SmtpReplyParser.TryParse(buffer, out var reply, out var consumed) switch
        {
            ReplyParseStatus.Ok => new { reply!.Code, reply.EnhancedCode, reply.Lines, Consumed = buffer.Slice(buffer.Start, consumed).Length },
            var status => new { Ending = status == ReplyParseStatus.Invalid ? "Invalid" : "NeedsMore" },
        };
    }

    private static object Data(byte[] input)
    {
        var message = new ArrayBufferWriter<byte>();
        var status = new DataScanner(rejectNul: true).Scan(input, message, out int consumed);
        return status switch
        {
            DataScanStatus.NeedMoreData => new { Ending = "NeedsMore", Message = Shared.Latin1(message.WrittenSpan) },
            DataScanStatus.Complete => new { Consumed = consumed, Message = Shared.Latin1(message.WrittenSpan) },
            _ => new { Ending = status.ToString() },
        };
    }

    private static object Capabilities(SmtpCapabilities capabilities) => new
    {
        capabilities.Pipelining,
        capabilities.EightBitMime,
        capabilities.BinaryMime,
        capabilities.EnhancedStatusCodes,
        capabilities.StartTls,
        capabilities.SmtpUtf8,
        capabilities.Chunking,
        DeliveryReports = capabilities.Dsn,
        capabilities.RequireTls,
        MaxMessageSize = capabilities.Size,
        capabilities.AuthMechanisms,
    };
}
