using System.Text;
using Mk = MimeKit;

namespace Mta.Fuzz.Recording;

internal static class MimeKitMessages
{
    private static readonly Dictionary<string, string> Messages = new()
    {
        ["simple"] =
            "From: Alice <alice@example.com>\nTo: bob@example.net\nSubject: Hello\nDate: Mon, 05 Oct 2026 14:03:09 +0200\nMessage-ID: <abc@example.com>\nMIME-Version: 1.0\nContent-Type: text/plain; charset=utf-8\n\nHello world\n",
        ["qp-utf8-and-encoded-subject"] =
            "From: =?utf-8?Q?J=C3=BCrgen_M=C3=BCller?= <jm@example.com>\nTo: \"Doe, John\" <john@example.com>, jane@example.org (Jane)\nSubject: =?utf-8?B?SGVsbG8gV8O2cmxk?=\nDate: Tue, 06 Oct 2026 10:00:00 +0000\nMessage-ID: <1@example.com>\nMIME-Version: 1.0\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\nGr=C3=BC=C3=9Fe aus M=C3=BCnchen =\nund mehr text\nzweite zeile=\n",
        ["alternative"] =
            "From: a@example.com\nTo: b@example.net\nSubject: alt\nMIME-Version: 1.0\nContent-Type: multipart/alternative; boundary=\"=_alt\"\n\nThis is a multi-part message.\n--=_alt\nContent-Type: text/plain; charset=us-ascii\n\nplain text\n--=_alt\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: base64\n\nPHA+aHRtbCBib2R5PC9wPg==\n--=_alt--\n",
        ["mixed-with-attachment"] =
            "From: a@example.com\nTo: b@example.net\nSubject: att\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=outer\n\n--outer\nContent-Type: multipart/alternative; boundary=inner\n\n--inner\nContent-Type: text/plain\n\nplain\n--inner\nContent-Type: text/html\n\n<b>html</b>\n--inner--\n--outer\nContent-Type: application/pdf; name=\"report.pdf\"\nContent-Disposition: attachment; filename=\"report.pdf\"\nContent-Transfer-Encoding: base64\n\nJVBERi0xLjQKJcOkw7zDtsOfCjIgMCBvYmoKPDwvTGVuZ3RoIDMgMCBSPj4Kc3RyZWFt\nZW5kc3RyZWFtCg==\n--outer--\n",
        ["related-inline-image"] =
            "From: a@example.com\nSubject: rel\nMIME-Version: 1.0\nContent-Type: multipart/related; boundary=rel; type=\"text/html\"\n\n--rel\nContent-Type: text/html\n\n<img src=\"cid:x\">\n--rel\nContent-Type: image/gif\nContent-ID: <x>\nContent-Disposition: inline; filename=x.gif\nContent-Transfer-Encoding: base64\n\nR0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7\n--rel--\n",
        ["rfc2231-filename-continuations"] =
            "From: a@example.com\nSubject: 2231\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: application/octet-stream\nContent-Disposition: attachment;\n filename*0*=utf-8''long%20na;\n filename*1*=me%20%E2%82%AC.bin\nContent-Transfer-Encoding: base64\n\nAAEC\n--b--\n",
        ["iso-8859-1-qp"] =
            "From: a@example.com\nSubject: =?iso-8859-1?Q?caf=E9?=\nMIME-Version: 1.0\nContent-Type: text/plain; charset=iso-8859-1\nContent-Transfer-Encoding: quoted-printable\n\ncaf=E9 cr=E8me\n",
        ["embedded-rfc822"] =
            "From: a@example.com\nSubject: fwd\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain\n\nsee attached\n--b\nContent-Type: message/rfc822\n\nFrom: inner@example.org\nSubject: inner\nContent-Type: multipart/alternative; boundary=ib\n\n--ib\nContent-Type: text/plain\n\ninner plain\n--ib\nContent-Type: text/html\n\n<i>inner</i>\n--ib--\n--b--\n",
        ["folded-headers-and-comments"] =
            "From: Alice (the sender)\n <alice@example.com>\nTo: bob@example.net,\n carol@example.org\nSubject: a very long subject line that is folded\n over several lines\n\tand tabs\nContent-Type: text/plain;\n charset=\"utf-8\";\n format=flowed\n\nbody\n",
        ["no-headers-but-body"] = "\nbody only\n",
        ["epilogue-and-preamble"] =
            "From: a@example.com\nContent-Type: multipart/mixed; boundary=\"b b\"\n\npreamble text\n--b b\nContent-Type: text/plain\n\none\n--b b\n\ntwo (default type)\n--b b--\nepilogue text\n",
        ["digest"] =
            "From: a@example.com\nContent-Type: multipart/digest; boundary=d\n\n--d\n\nFrom: x@example.com\nSubject: one\n\nbody one\n--d--\n",
        ["base64-with-crlf-lines-and-padding"] =
            "From: a@example.com\nContent-Type: application/octet-stream\nContent-Transfer-Encoding: base64\n\nSGVsbG8sIHdvcmxkIQ==\n",
        ["8bit-utf8-body"] =
            "From: a@example.com\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\nCafé 世界\n",
        ["qp-soft-breaks"] =
            "From: a@example.com\nContent-Type: text/plain\nContent-Transfer-Encoding: quoted-printable\n\nline one\nsoft =\nbreak and =3D sign\n",
        ["text-calendar-attachment"] =
            "From: a@example.com\nContent-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain\n\nhi\n--b\nContent-Type: text/calendar; method=REQUEST\nContent-Disposition: attachment; filename=invite.ics\n\nBEGIN:VCALENDAR\nEND:VCALENDAR\n--b--\n",
    };

    private static readonly string[] Addresses =
    [
        "alice@example.com",
        "Alice <alice@example.com>",
        "\"Alice Smith\" <alice@example.com>",
        "\"Smith, Alice\" <alice@example.com>, bob@example.net",
        "alice@example.com (Alice)",
        "Alice Smith <alice@example.com>, Bob <bob@example.net>, carol@example.org",
        "=?utf-8?Q?Alice_M=C3=BCller?= <alice@example.com>",
        "=?iso-8859-1?Q?Andr=E9?= <andre@example.com>",
        "\"=?utf-8?B?QWxpY2U=?=\" <alice@example.com>",
        "<alice@example.com>",
        "Alice <alice@example.com>, ",
        "\"Quoted \\\"inner\\\" Name\" <q@example.com>",
        "First Last <first.last+tag@sub.example.co.uk>",
        "user@[192.0.2.1]",
        "\"local part\"@example.com",
        "Team: a@example.com, b@example.com;",
        "Alice <alice@example.com> (comment)",
        "(leading comment) Alice <alice@example.com>",
        "Route <@relay.example:alice@example.com>",
        "Alice\n <alice@example.com>,\n Bob <bob@example.net>",
    ];

    private static readonly string[] EncodedWords =
    [
        "=?utf-8?B?SGVsbG8=?=",
        "=?UTF-8?Q?Hello_World?=",
        "=?iso-8859-1?Q?caf=E9?=",
        "=?windows-1252?Q?=80uro?=",
        "=?utf-8?Q?a?= =?utf-8?Q?b?=",
        "=?utf-8?Q?a?=  \t =?utf-8?Q?b?=",
        "plain =?utf-8?Q?encoded?= plain",
        "=?utf-8?B?4g==?= =?utf-8?B?gqw=?=",
        "=?utf-8*en?Q?language?=",
        "no encoded words at all",
        "=?shift_jis?B?k/qWe4zq?=",
        "=?gb2312?B?1tDOxA==?=",
        "=?koi8-r?B?8NLJx9XQ?=",
        "text =?utf-8?Q?one?=\r\n =?utf-8?Q?two?= end",
        "=?utf-8?Q?under_score_and_=3D?=",
        "=?utf-8?q?lower?= =?UTF-8?Q?UPPER?=",
    ];

    private static readonly string[] Dates =
    [
        "Mon, 05 Oct 2026 14:03:09 +0200",
        "5 Oct 2026 14:03 +0000",
        "Mon, 5 Oct 2026 14:03:09 -0530",
        "Mon, 05 Oct 2026 14:03:09 GMT",
        "Mon, 05 Oct 2026 14:03:09 EST",
        "Mon, 05 Oct 2026 14:03:09 PDT",
        "Mon, 05 Oct 26 14:03:09 +0000",
        "Mon, 05 Oct 99 14:03:09 +0000",
        "Mon, 05 Oct 2026 14:03:09 +0200 (CEST)",
        "Tue, 6 Oct 2026 01:02:03 UT",
    ];

    private static readonly string[] Base64 =
    [
        "SGVsbG8sIHdvcmxkIQ==",
        "SGVsbG8sIHdvcmxkIQ",
        "SGVs\r\nbG8s\r\nIHdv\r\ncmxk\r\nIQ==\r\n",
        "SGVs bG8s",
        "====",
        "",
        "QUJD",
        "QUJDRA==",
        "QUJDREU=",
        "QUJD!!!REVG",
    ];

    private static readonly string[] QuotedPrintable =
    [
        "plain text",
        "caf=C3=A9",
        "soft =\r\nbreak",
        "a=3Db",
        "tab\there",
        "lowercase =c3=a9",
        "two\r\nlines\r\n",
        "bare\nlf",
    ];

    private static readonly string[] ContentTypes =
    [
        "text/plain; charset=utf-8",
        "multipart/mixed; boundary=\"a b\"",
        "application/octet-stream; name=\"a;b.txt\"",
        "application/x; name*0=abc; name*1=def",
        "application/x; name*=utf-8''caf%C3%A9",
        "application/x; name*0*=utf-8''caf%C3; name*1*=%A9",
        "text/html; Charset=ISO-8859-1; format=flowed",
        "application/x; a=1; b=\"two words\"; c=3",
    ];

    public static object Record() => new
    {
        Messages = Messages.Select(message => Message(message.Key, message.Value.Replace("\n", "\r\n", StringComparison.Ordinal))),
        Addresses = Addresses.Select(text => text.Replace("\n", "\r\n", StringComparison.Ordinal)).Select(text => new { Text = text, Items = Mk.InternetAddressList.Parse(text).Select(Address) }),
        EncodedWords = EncodedWords.Select(text => new[] { text, Mk.Utils.Rfc2047.DecodeText(Encoding.ASCII.GetBytes(text)) }),
        Dates = Dates.Select(text => new { Text = text, Time = Time(Date(text)) }),
        Base64 = Base64.Select(text => new[] { text, Decoded(new Mk.Encodings.Base64Decoder(), text) }),
        QuotedPrintable = QuotedPrintable.Select(text => new[] { text, Decoded(new Mk.Encodings.QuotedPrintableDecoder(), text) }),
        ContentTypes = ContentTypes.Select(text => new { Text = text, Type = Type(Mk.ContentType.Parse(text)) }),
    };

    private static DateTimeOffset Date(string text) =>
        Mk.Utils.DateUtils.TryParse(text, out var date) ? date : throw new FormatException(text);

    private static object Time(DateTimeOffset time) => new { Unix = time.ToUnixTimeSeconds(), OffsetMinutes = (int)time.Offset.TotalMinutes };

    private static string Decoded(Mk.Encodings.IMimeDecoder decoder, string text)
    {
        byte[] input = Encoding.ASCII.GetBytes(text);
        byte[] output = new byte[decoder.EstimateOutputLength(input.Length) + 8];
        return Encoding.Latin1.GetString(output, 0, decoder.Decode(input, 0, input.Length, output));
    }

    private static object Address(Mk.InternetAddress address) => address switch
    {
        Mk.GroupAddress group => new { group.Name, Members = group.Members.Select(Address) },
        Mk.MailboxAddress mailbox => new { Name = string.IsNullOrEmpty(mailbox.Name) ? null : mailbox.Name, mailbox.Address },
        _ => throw new InvalidOperationException(address.GetType().Name),
    };

    private static object Type(Mk.ContentType type) => new
    {
        type.MimeType,
        Parameters = type.Parameters.Select(parameter => new[] { parameter.Name.ToLowerInvariant(), parameter.Value }),
    };

    private static object Message(string name, string text)
    {
        using var stream = new MemoryStream(Encoding.UTF8.GetBytes(text));
        var message = Mk.MimeMessage.Load(Mk.ParserOptions.Default, stream);
        return new
        {
            Name = name,
            Text = text,
            Headers = message.Headers
                .Where(header => !header.Field.StartsWith("Content-", StringComparison.OrdinalIgnoreCase))
                .Select(header => new[] { header.Field, Encoding.UTF8.GetString(header.RawValue).TrimEnd('\r', '\n') }),
            Subject = message.Headers.Contains(Mk.HeaderId.Subject) ? message.Subject : null,
            Date = message.Headers.Contains(Mk.HeaderId.Date) ? Time(message.Date) : null,
            From = message.From.Select(Address),
            To = message.To.Select(Address),
            Root = Part(message.Body!),
        };
    }

    private static object Part(Mk.MimeEntity entity)
    {
        IEnumerable<Mk.MimeEntity> children = entity switch
        {
            Mk.Multipart multipart => multipart,
            Mk.MessagePart { Message.Body: { } body } => [body],
            _ => [],
        };
        return new
        {
            Type = Type(entity.ContentType),
            Disposition = entity.ContentDisposition?.Disposition.ToLowerInvariant(),
            entity.ContentDisposition?.FileName,
            entity.ContentId,
            Preamble = entity is Mk.Multipart { Preamble: { } preamble } ? preamble.ReplaceLineEndings("\n").Trim() : "",
            Content = entity is Mk.MimePart leaf ? Content(leaf) : null,
            Children = children.Select(Part),
        };
    }

    private static string Content(Mk.MimePart part)
    {
        using var stream = new MemoryStream();
        part.Content?.DecodeTo(stream);
        return Encoding.Latin1.GetString(stream.ToArray());
    }
}
