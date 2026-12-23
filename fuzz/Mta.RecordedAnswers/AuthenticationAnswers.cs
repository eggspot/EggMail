using System.Net;
using Mta.Auth.Arc;
using Mta.Auth.AuthenticationResults;
using Mta.Auth.Dmarc;
using Mta.Auth.Reports;
using Mta.Auth.Spf;
using Mta.Dkim;

namespace Mta.Fuzz.Recording;

internal static class AuthenticationAnswers
{
    private const string BrokenKey = "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu4uB";

    public static object OfDkim(byte[] input)
    {
        var dns = new SameEverywhereResolver(DkimKeyTools.FormatDnsTxtValue(Shared.Key));
        var results = new DkimVerifier(dns, new DkimVerifierOptions { Clock = Shared.Clock }).VerifyAsync(input).AsTask().Result;
        string text = Shared.Latin1(input.AsSpan(0, Math.Min(input.Length, 20_000)));
        return new
        {
            Signatures = results.Select(result => new
            {
                Status = result.Status.ToString(),
                Failure = Shared.NameUnless(result.Failure, DkimFailure.None),
                result.Domain,
                result.Selector,
                result.Identity,
                result.Algorithm,
                KeyBits = result.KeyBits == 0 ? (int?)null : result.KeyBits,
            }),
            KeyRecord = DkimKeyRecord.TryParse(text, out var record, out _) ? KeyRecord(record!) : null,
            QuotedKeyRecord = DkimKeyTools.TryParseDnsTxtValue(text, out var quoted, out _) ? KeyRecord(quoted!) : null,
        };
    }

    private static object KeyRecord(DkimKeyRecord record) => new
    {
        record.KeyType,
        PublicKey = Convert.ToHexStringLower(record.PublicKeySubjectPublicKeyInfo),
        record.HashAlgorithms,
        record.ServiceTypes,
        record.Flags,
    };

    public static object OfHeaders(byte[] input)
    {
        string text = Shared.Utf8OrLatin1(input);
        var chain = new ArcValidator(new SameEverywhereResolver(BrokenKey)).ValidateAsync(input).AsTask().Result;
        return new
        {
            Dmarc = DmarcRecord.TryParse(text, out var dmarc, out _) ? Dmarc(dmarc) : null,
            ReportUri = DmarcReportUri.TryParse(text, out var uri) ? ReportUri(uri) : null,
            MethodResult = AuthenticationResultsParser.TryParseMethodResult(text, out var method) ? MethodResult(method) : null,
            AuthservId = AuthenticationResultsParser.TryReadAuthservId(text, out string? id) ? id : null,
            Results = AuthenticationResultsParser.TryParse(text, out var header)
                ? new { header.AuthservId, header.Version, Results = header.Results.Select(MethodResult) }
                : null,
            Arc = new { Status = chain.Status.ToString(), Failure = Shared.NameUnless(chain.Failure, ArcFailure.None), chain.InstanceCount },
        };
    }

    private static object Dmarc(DmarcRecord record) => new
    {
        Policy = record.Policy.ToString(),
        SubdomainPolicy = record.SubdomainPolicy?.ToString(),
        DkimAlignment = record.DkimAlignment.ToString(),
        SpfAlignment = record.SpfAlignment.ToString(),
        record.Percentage,
        AggregateReportUris = record.AggregateReportUris.Select(ReportUri),
        FailureReportUris = record.FailureReportUris.Select(ReportUri),
        FailureOptions = record.FailureReportingOptions,
        record.FailureReportFormat,
        ReportIntervalSeconds = record.AggregateReportIntervalSeconds,
        record.IsMonitoringFallback,
    };

    private static object ReportUri(DmarcReportUri uri) => new { uri.Uri, uri.MailAddress, MaxSize = uri.MaxSizeBytes };

    private static object MethodResult(AuthenticationMethodResult result) => new
    {
        result.Method,
        result.MethodVersion,
        result.Result,
        result.Reason,
        result.Comment,
        Properties = result.Properties.Select(property => new[] { property.Ptype, property.Property, property.Value }),
    };

    public static object? OfAggregateReport(byte[] input)
    {
        if (!DmarcAggregateReportReader.TryRead(input, out var report))
        {
            return null;
        }

        var (metadata, policy) = (report.Metadata, report.PolicyPublished);
        return new
        {
            Metadata = new
            {
                metadata.OrganizationName,
                metadata.ContactEmail,
                metadata.ExtraContactInfo,
                metadata.ReportId,
                Begin = metadata.Begin.ToUnixTimeSeconds(),
                End = metadata.End.ToUnixTimeSeconds(),
                Errors = metadata.Errors ?? [],
            },
            Policy = new
            {
                policy.Domain,
                DkimAlignment = policy.DkimAlignment.ToString(),
                SpfAlignment = policy.SpfAlignment.ToString(),
                Policy = policy.Policy.ToString(),
                SubdomainPolicy = policy.SubdomainPolicy.ToString(),
                policy.Percentage,
                FailureOptions = policy.FailureReportingOptions,
            },
            Records = report.Records.Select(record => new
            {
                record.SourceIp,
                record.Count,
                record.HeaderFrom,
                record.EnvelopeFrom,
                record.EnvelopeTo,
                Disposition = record.Disposition.ToString(),
                record.DkimAligned,
                record.SpfAligned,
                Reasons = record.Reasons.Select(reason => new[] { reason.Type.ToString(), reason.Comment }),
                Dkim = record.DkimResults.Select(result => new[] { result.Domain, result.Selector, result.Result.ToString(), result.HumanResult }),
                Spf = record.SpfResults.Select(result => new[] { result.Domain, result.Scope.ToString(), result.Result.ToString() }),
            }),
        };
    }

    public static object OfSpf(byte[] input)
    {
        string text = Shared.Utf8OrLatin1(input);
        var client = IPAddress.Parse("192.0.2.3");
        var context = new SpfMacroContext("strong-bad@email.example.com", "email.example.com", client, "mx.example.org");
        var dns = new SameEverywhereResolver(text.Length > 4000 ? text[..4000] : text, "192.0.2.3");
        var result = new SpfEvaluator(dns, new SpfOptions { Clock = Shared.Clock })
            .CheckHostAsync(SpfCheckRequest.ForMailFrom(client, "mx.example.org", "strong-bad@email.example.com")).AsTask().Result;
        return new
        {
            Record = SpfRecord.TryParse(text, 4096, out var record, out _) ? Record(record) : null,
            Name = SpfMacroString.TryParse(text, SpfMacroKind.DomainSpec, out var name, out _)
                ? new
                {
                    Expanded = name.TryExpand(context, 255, out string? expanded) ? expanded : null,
                    Domain = name.TryExpandDomain(context, 255, out string? domain) ? domain : null,
                }
                : null,
            Explanation = SpfMacroString.TryParse(text, SpfMacroKind.Explanation, out var explanation, out _)
                ? new { Expanded = explanation.TryExpand(context, 512, out string? sentence) ? sentence : null }
                : null,
            NormalizedName = SpfDomainName.TryNormalizeExpanded(text, out string? normalized) ? normalized : null,
            Evaluation = new
            {
                Status = result.Result.ToString(),
                result.Domain,
                result.MatchedMechanism,
                result.Explanation,
                LookupCount = result.DnsLookupCount,
                result.VoidLookupCount,
            },
        };
    }

    private static object Record(SpfRecord record) => new
    {
        Directives = record.Directives.Select(directive => new[] { directive.MatchResult.ToString(), directive.Mechanism.Text }),
        Redirect = record.Redirect?.Source,
        Explanation = record.Explanation?.Source,
        UnknownModifiers = record.UnknownModifiers.Select(modifier => new[] { modifier.Name, modifier.Value }),
    };
}
