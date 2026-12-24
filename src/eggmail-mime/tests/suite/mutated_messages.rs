use std::panic::{AssertUnwindSafe, catch_unwind};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mime::ContentTransferEncoding::{Base64, QuotedPrintable, Unknown};
use eggmail_mime::transfer_encoding::decode_to;
use eggmail_mime::{Attachment, MimeLimits};
use eggmail_testkit::{Random, finishes_within_a_minute};

use crate::pipeline::run_everything;
use crate::support::{SIMPLE_MESSAGE, build, builder, crlf, latin1, multipart};

const TOKENS: [&str; 56] = [
    "\r",
    "\n",
    "\r\n",
    "\0",
    "--",
    "boundary=",
    "=?",
    "?=",
    "=?utf-8?B?",
    "=?utf-8?Q?",
    "?Q?",
    "?B?",
    ":",
    ";",
    "\"",
    "(",
    ")",
    "<",
    ">",
    "=\r\n",
    "\t",
    " ",
    "\u{ff}",
    "\u{80}",
    "multipart/mixed",
    "multipart/alternative",
    "message/rfc822",
    "Content-Type:",
    "Content-Transfer-Encoding:",
    "base64",
    "quoted-printable",
    "Content-Disposition: attachment; filename=",
    "--B",
    "--B--",
    "\r\n--B\r\n",
    "\r\n\r\n",
    "name*0*=",
    "name*1=",
    "''",
    "@",
    ",",
    "Received: x\r\n",
    "From: x@y.example\r\n",
    "Subject: ",
    "charset=",
    "utf-7",
    "=3D",
    "=ZZ",
    "%41",
    "\\",
    "[",
    "]",
    "message/global",
    "8bit",
    "Date: ",
    "To: ",
];

const NESTED_MESSAGE: &str = "From: =?utf-8?Q?J=C3=BCrgen?= <j@example.com>\n\
    To: \"Doe, John\" <john@example.com>, Team: a@example.org, b@example.org;\nSubject: =?utf-8?B?SGVsbG8=?=\n\
    Date: Mon, 05 Oct 2026 14:03:09 +0200\nContent-Type: multipart/alternative; boundary=\"B\"\n\n\
    --B\nContent-Type: text/plain; charset=utf-8\n\nplain\n\
    --B\nContent-Type: multipart/related; boundary=R\n\n--R\nContent-Type: text/html\n\n<img src=cid:x>\n\
    --R\nContent-Type: message/rfc822\n\nFrom: z@example.com\nSubject: inner\n\ninner\n--R--\n--B--\n";

fn seeds() -> Vec<Vec<u8>> {
    let mut builder = builder();
    builder.subject = Some("Grüße 世界".to_owned());
    builder.text_body = Some("text é".to_owned());
    builder.html_body = Some("<p>html</p>".to_owned());
    let payload = Random::new(4).bytes(300);
    let file = Attachment::new("résumé.bin", "application/octet-stream", payload);
    builder.attachments.push(file.expect("a valid attachment"));
    let three_parts = multipart(
        "B",
        &[
            "Content-Type: text/plain\n\nfirst",
            "Content-Type: text/html\nContent-Transfer-Encoding: quoted-printable\n\n<b>caf=C3=A9</b>",
            "Content-Type: application/pdf; name=\"a.pdf\"\nContent-Disposition: attachment; filename=\"a.pdf\"\n\
             Content-Transfer-Encoding: base64\n\nQUJDREVGRw==",
        ],
    );
    vec![crlf(SIMPLE_MESSAGE), crlf(&three_parts), crlf(NESTED_MESSAGE), build(&builder)]
}

fn random_slice<'a>(random: &mut Random, data: &'a [u8], max_length: usize) -> &'a [u8] {
    let start = random.below(data.len());
    let length = random.in_range(1..max_length).min(data.len() - start);
    &data[start..start + length]
}

fn insert(random: &mut Random, data: &mut Vec<u8>, piece: &[u8]) {
    let at = random.below(data.len() + 1);
    data.splice(at..at, piece.iter().copied());
}

fn replace_line_ends(data: &[u8], replacement: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let mut rest = data;
    while let Some(at) = rest.windows(2).position(|pair| pair == b"\r\n") {
        output.extend_from_slice(&rest[..at]);
        output.extend_from_slice(replacement);
        rest = &rest[at + 2..];
    }

    output.extend_from_slice(rest);
    output
}

fn mutate(random: &mut Random, seeds: &[Vec<u8>]) -> Vec<u8> {
    let mut data = random.pick(seeds).clone();
    for _ in 0..random.in_range(1..8) {
        if data.is_empty() {
            break;
        }

        match random.below(9) {
            0 => {
                for _ in 0..random.in_range(1..6) {
                    let at = random.below(data.len());
                    data[at] = random.byte();
                }
            }
            1 => {
                let start = random.below(data.len());
                let end = (start + random.in_range(1..60)).min(data.len());
                data.drain(start..end);
            }
            2 => {
                let piece = random_slice(random, &data, 100).to_vec();
                insert(random, &mut data, &piece);
            }
            3 | 4 => {
                let token = latin1(random.pick(&TOKENS));
                insert(random, &mut data, &token);
            }
            5 => data.truncate(random.below(data.len())),
            6 => {
                let other = random.pick(seeds).clone();
                let piece = random_slice(random, &other, 300).to_vec();
                insert(random, &mut data, &piece);
            }
            7 => {
                let times = random.in_range(2..400);
                let piece = random_slice(random, &data, 40).repeat(times);
                insert(random, &mut data, &piece);
            }
            _ => {
                let replacement: &[u8] = random.pick(&[b"\n".as_slice(), b"\r", b"\r\r\n"]);
                data = replace_line_ends(&data, replacement);
            }
        }
    }

    data
}

fn survives(raw: &[u8]) {
    let limits = MimeLimits::default();
    if catch_unwind(AssertUnwindSafe(|| run_everything(raw, &limits))).is_err() {
        panic!("failed on this message in base64: {}", STANDARD.encode(raw));
    }
}

#[test]
fn mutated_messages_are_handled() {
    for seed in [1, 2, 3, 20_260_101] {
        finishes_within_a_minute(move || {
            let mut random = Random::new(seed);
            let seeds = seeds();
            for _ in 0..1000 {
                survives(&mutate(&mut random, &seeds));
            }
        });
    }
}

#[test]
fn random_bytes_are_handled() {
    let mut random = Random::new(99);
    for _ in 0..500 {
        let length = random.below(2000);
        survives(&random.bytes(length));
    }
}

#[test]
fn every_prefix_of_a_nested_message_is_handled() {
    let message = crlf(NESTED_MESSAGE);
    for end in 0..=message.len() {
        survives(&message[..end]);
    }
}

#[test]
fn a_message_without_any_one_of_its_bytes_is_handled() {
    let message = &seeds()[1];
    for missing in 0..message.len() {
        survives(&[&message[..missing], &message[missing + 1..]].concat());
    }
}

#[test]
fn decoders_handle_random_input_and_limits() {
    let mut random = Random::new(5);
    for encoding in [Base64, QuotedPrintable, Unknown] {
        for _ in 0..300 {
            let length = random.below(500);
            let body = random.text("=0123456789ABCDEFabcdef \t\r\n+/_-AZaz", length);
            let max_bytes = random.below(600);
            let mut decoded = Vec::new();
            let result = decode_to(body.as_bytes(), encoding, max_bytes, &mut decoded);
            assert_eq!(result.bytes_written, decoded.len());
            assert!(decoded.len() <= max_bytes);
        }
    }
}
