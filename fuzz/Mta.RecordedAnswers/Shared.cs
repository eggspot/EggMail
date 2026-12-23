using System.Security.Cryptography;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using Mta.Dns;

namespace Mta.Fuzz.Recording;

internal static class Shared
{
    public static readonly FixedClock Clock = new(new DateTimeOffset(2026, 10, 12, 12, 0, 0, TimeSpan.Zero));

    private static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        WriteIndented = true,
        IndentSize = 1,
        NewLine = "\n",
    };

    public static RSA Key { get; } = RSA.Create();

    public static void LoadKey(string path) => Key.ImportFromPem(File.ReadAllText(path));

    public static void Write(string path, object value)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, JsonSerializer.Serialize(value, Json) + "\n", new UTF8Encoding(false));
    }

    public static string Latin1(ReadOnlySpan<byte> bytes) => Encoding.Latin1.GetString(bytes);

    public static string Utf8OrLatin1(byte[] input) =>
        input.Length > 0 && (input[0] & 1) == 1 ? Encoding.Latin1.GetString(input) : Encoding.UTF8.GetString(input);

    public static string? NameUnless<T>(T value, T none) where T : struct, Enum =>
        EqualityComparer<T>.Default.Equals(value, none) ? null : value.ToString();

    public static string Sha256(ReadOnlySpan<byte> bytes) => Convert.ToHexStringLower(SHA256.HashData(bytes));
}

internal sealed class SameEverywhereResolver(string text, string? address = null) : IDnsResolver
{
    public ValueTask<DnsResponse> QueryAsync(string name, DnsRecordType type, CancellationToken cancellationToken = default)
    {
        var dns = new StaticDnsResolver();
        if (type == DnsRecordType.TXT)
        {
            dns.AddTxt(name, text);
        }
        else if (type == DnsRecordType.A && address is not null)
        {
            dns.AddA(name, address);
        }

        return dns.QueryAsync(name, type, cancellationToken);
    }
}
