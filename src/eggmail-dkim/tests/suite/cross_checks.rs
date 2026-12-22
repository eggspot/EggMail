use eggmail_dkim::{Canonicalization, SignerOptions};
use eggmail_testkit::Random;

use crate::messages::{HEAD, key, message_with_body, options, sign_with, signature_field, signer_with, verify};
use crate::reference::{self, Template};

const CANONICALIZATIONS: [Canonicalization; 2] = [Canonicalization::Relaxed, Canonicalization::Simple];

fn pairs() -> impl Iterator<Item = (Canonicalization, Canonicalization)> {
    CANONICALIZATIONS.into_iter().flat_map(|header| CANONICALIZATIONS.map(|body| (header, body)))
}

fn sign(message: &str, header: Canonicalization, body: Canonicalization) -> (String, String) {
    let options = SignerOptions { header_canonicalization: header, body_canonicalization: body, ..options() };
    let signer = signer_with(options, key());
    (sign_with(&signer, message), signature_field(&signer, message))
}

fn shapes() -> Vec<String> {
    let rows: String = (0..200).map(|row| format!("row {row}  \r\n")).collect();
    let parts = "--bound\r\nContent-Type: text/plain\r\n\r\nplain part\r\n\
        --bound\r\nContent-Type: text/html\r\n\r\n<p>html  part</p>\r\n--bound--\r\n";
    let rest = [
        "Subject: Plain\r\n\r\nHello,\r\n\r\nThis is the body.\r\n".to_owned(),
        "Subject: A rather long subject line that will need to be folded\r\n because it is long\r\n\tand uses a tab\r\n\
         \r\nbody\r\n"
            .to_owned(),
        "Subject:\tTabbed   subject  \r\n\r\nbody   with   spaces  \r\nand\ttabs\t\r\n".to_owned(),
        "Subject: t\r\n\r\nline one\r\n\r\nline three\r\n\r\n\r\n\r\n".to_owned(),
        "Subject: t\r\n\r\n\r\n\r\nafter blanks\r\n".to_owned(),
        "Subject: t\r\n\r\ntext\r\n   \r\n\t\r\n".to_owned(),
        "Subject: Empty body\r\n\r\n".to_owned(),
        "Subject: Only a line break\r\n\r\n\r\n".to_owned(),
        "Subject: No final newline\r\n\r\nlast line without a line break".to_owned(),
        "Subject:\r\nX-Empty:\r\n\r\nbody\r\n".to_owned(),
        "Subject: Duplicates\r\nComments: first\r\nComments: second\r\n\r\nbody\r\n".to_owned(),
        format!("Subject: Long\r\n\r\n{}\r\n{rows}", "x".repeat(900)),
        format!("Subject: Multipart\r\nContent-Type: multipart/alternative; boundary=\"bound\"\r\n\r\n{parts}"),
        "Subject: Eight bit\r\nContent-Transfer-Encoding: 8bit\r\n\r\nGrüße aus München\r\n".to_owned(),
        "From: Mallory <mallory@example.net>\r\nSubject: Two From\r\n\r\nbody\r\n".to_owned(),
    ];
    rest.iter().map(|rest| format!("{HEAD}{rest}")).collect()
}

#[tokio::test]
async fn an_independent_reading_of_the_rfc_makes_the_same_signature() {
    for shape in shapes() {
        for (header, body) in pairs() {
            let (signed, field) = sign(&shape, header, body);
            let result = verify(&signed).await;
            let signature = &reference::tags(&field)["b"];
            assert!(result.is_pass(), "{header}/{body} {shape:.300}: {}", result.reason);
            assert_eq!(reference::verify(&signed, key()), [true], "{header}/{body} {shape:.300}");
            assert_eq!(&reference::expected_signature(&signed, &field, key()), signature);
        }
    }
}

#[tokio::test]
async fn signatures_made_by_the_reference_verify() {
    for shape in shapes() {
        for (header, body) in pairs() {
            let template = Template { header, body, ..Template::signing("from:to:subject:date") };
            let result = verify(template.sign(&shape, key())).await;
            assert!(result.is_pass(), "{header}/{body} {shape:.300}: {}", result.reason);
        }
    }
}

#[tokio::test]
async fn changed_messages_are_refused_by_both_readings() {
    let changes = [
        ("This is the body.", "This is the b0dy."),
        ("Subject: Plain", "Subject: Plain!"),
        ("Subject: Plain\r\n", ""),
        ("line three", "line THREE"),
        ("text\r\n   \r\n", "text\r\n x \r\n"),
        ("html  part", "evil  part"),
    ];

    for (find, replacement) in changes {
        let shape = shapes().into_iter().find(|shape| shape.contains(find)).expect("a message with this text");
        for (header, body) in pairs() {
            let changed = sign(&shape, header, body).0.replacen(find, replacement, 1);
            assert!(!verify(&changed).await.is_pass(), "{find} under {header}/{body}");
            assert_eq!(reference::verify(&changed, key()), [false], "{find} under {header}/{body}");
        }
    }
}

#[tokio::test]
async fn blanks_matter_only_to_the_simple_canonicalization() {
    let shape = shapes().into_iter().find(|shape| shape.contains("Tabbed")).expect("the message with tabs");
    let rewrite = |signed: &str| {
        let rewritten = signed
            .replace("Subject:\tTabbed   subject  \r\n", "Subject: Tabbed subject\r\n")
            .replace("body   with   spaces  \r\n", "body with spaces\r\n");
        rewritten + "\r\n\r\n"
    };

    for (canonicalization, is_ignored) in [(Canonicalization::Relaxed, true), (Canonicalization::Simple, false)] {
        let rewritten = rewrite(&sign(&shape, canonicalization, canonicalization).0);
        assert_eq!(verify(&rewritten).await.is_pass(), is_ignored);
        assert_eq!(reference::verify(&rewritten, key()), [is_ignored]);
    }
}

#[tokio::test]
async fn two_from_headers_are_signed_and_a_third_is_caught() {
    let shape = shapes().into_iter().find(|shape| shape.contains("Two From")).expect("the message with two From");
    let (signed, field) = sign(&shape, Canonicalization::Relaxed, Canonicalization::Relaxed);
    let listed = reference::tags(&field)["h"].split(':').filter(|name| *name == "From").count();
    let with_third = format!("From: Eve <eve@example.net>\r\n{signed}");

    assert_eq!(listed, 3);
    assert!(verify(&signed).await.is_pass());
    assert!(!verify(&with_third).await.is_pass());
    assert_eq!(reference::verify(&with_third, key()), [false]);
}

#[tokio::test]
async fn both_readings_agree_on_random_messages() {
    let mut random = Random::new(2026);
    let words = ["alpha", "beta", " ", "  ", "\t", "gamma ", " delta", "x\ty"];

    for _ in 0..100 {
        let mut body = String::new();
        for _ in 0..random.below(12) {
            body.extend((0..random.below(6)).map(|_| *random.pick(&words)).collect::<Vec<_>>());
            body.push_str("\r\n");
        }

        if random.chance(4) {
            body.push_str("no final newline");
        }

        let (header, body_canonicalization) = (*random.pick(&CANONICALIZATIONS), *random.pick(&CANONICALIZATIONS));
        let (signed, _) = sign(&message_with_body(&body), header, body_canonicalization);
        assert!(verify(&signed).await.is_pass(), "{header}/{body_canonicalization} {body:?}");
        assert_eq!(reference::verify(&signed, key()), [true], "{header}/{body_canonicalization} {body:?}");
    }
}
