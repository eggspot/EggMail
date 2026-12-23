using System.Text;
using Mta.Dns;
using Mta.Tls.MtaSts;
using Mta.Tls.TlsRpt;

namespace Mta.Fuzz.Recording;

internal static class NetworkAnswers
{
    public static object OfDnsMessage(byte[] input)
    {
        string text = Shared.Latin1(input.AsSpan(0, Math.Min(input.Length, 600)));
        return new
        {
            Message = Attempt(() => Message(DnsMessageReader.Parse(input))),
            NormalizedName = DnsName.TryNormalize(text, out string? normalized) ? normalized : null,
            Query = Attempt(() => Convert.ToHexStringLower(DnsMessageWriter.BuildQuery(0x1234, text, DnsRecordType.TXT, DnsQueryOptions.Default))),
        };
    }

    private static T? Attempt<T>(Func<T> work) where T : class
    {
        try
        {
            return work();
        }
        catch (DnsException)
        {
            return null;
        }
    }

    private static object Message(DnsMessage message) => new
    {
        message.Id,
        Code = (int)message.Rcode,
        IsTruncated = message.Truncated,
        HasAuthenticData = message.AuthenticData,
        Question = message.QuestionName is null ? null : new { Name = message.QuestionName, Type = (int)message.QuestionType },
        Answers = message.Answers.Select(Record),
        Authority = message.Authority.Select(Record),
        message.NegativeTtl,
    };

    private static object Record(DnsRecord record) => new { record.Name, Type = (int)(record is UnknownRecord unknown ? (DnsRecordType)unknown.RawType : record.Type), record.Ttl, Data = Data(record) };

    private static string Data(DnsRecord record) => record switch
    {
        ARecord a => a.Address.ToString(),
        AaaaRecord aaaa => aaaa.Address.ToString(),
        CnameRecord cname => cname.Target,
        PtrRecord ptr => ptr.Target,
        NsRecord ns => ns.Target,
        MxRecord mx => $"{mx.Preference} {mx.Exchange}",
        TxtRecord txt => txt.Text,
        SoaRecord soa => $"{soa.MName} {soa.RName} {soa.Serial} {soa.Refresh} {soa.Retry} {soa.Expire} {soa.Minimum}",
        TlsaRecord tlsa => $"{tlsa.Usage} {tlsa.Selector} {tlsa.MatchingType} {Convert.ToHexStringLower(tlsa.Data)}",
        UnknownRecord unknown => Convert.ToHexStringLower(unknown.Data),
        _ => throw new InvalidOperationException(record.GetType().Name),
    };

    public static object OfMtaSts(byte[] input) => new
    {
        Policy = MtaStsPolicyParser.TryParse(input, out var policy, out _)
            ? new { Mode = policy!.Mode.ToString(), policy.MxPatterns, MaxAge = policy.MaxAgeSeconds, AllowsAnMx = policy.IsMxAllowed("mx1.example.com") }
            : null,
        Id = MtaStsTxtParser.TryParse(Encoding.UTF8.GetString(input), out var record) ? record!.Id : null,
    };

    public static object OfTlsReporting(byte[] input)
    {
        string text = Shared.Utf8OrLatin1(input);
        return new
        {
            Endpoints = TlsRptRecordParser.TryParse(text, out var record) ? record!.Endpoints.Select(Endpoint) : null,
            Endpoint = TlsRptRecordParser.TryParseEndpoint(text, out var endpoint) ? Endpoint(endpoint!) : null,
        };
    }

    private static string Endpoint(TlsRptEndpoint endpoint) =>
        endpoint.Kind == TlsRptEndpointKind.Mailto ? "mailto:" + endpoint.MailtoAddress : endpoint.Uri;
}
