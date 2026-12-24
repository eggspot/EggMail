use std::collections::BTreeMap;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_dkim::{Canonicalization, SigningKey};

pub(crate) struct Field {
    raw: String,
    name: String,
}

pub(crate) struct Template<'a> {
    pub(crate) header: Canonicalization,
    pub(crate) body: Canonicalization,
    pub(crate) signed_headers: &'a str,
    pub(crate) extra_tags: &'a str,
    pub(crate) body_length: Option<usize>,
}

impl<'a> Template<'a> {
    pub(crate) fn signing(signed_headers: &'a str) -> Self {
        Self {
            header: Canonicalization::Relaxed,
            body: Canonicalization::Relaxed,
            signed_headers,
            extra_tags: "",
            body_length: None,
        }
    }

    pub(crate) fn with_tags(self, extra_tags: &'a str) -> Self {
        Self { extra_tags, ..self }
    }

    pub(crate) fn covering(self, body_length: usize) -> Self {
        Self { body_length: Some(body_length), ..self }
    }

    pub(crate) fn sign(&self, message: &str, key: &SigningKey) -> String {
        let length = self.body_length.map(|length| format!("l={length}; ")).unwrap_or_default();
        let body_hash = hash_of_body(&split(message).1, self.body, self.body_length);
        let unsigned = format!(
            "DKIM-Signature: v=1; a=rsa-sha256; c={}/{}; d=example.com; s=sel; {}{length}h={}; bh={body_hash}; b=",
            self.header, self.body, self.extra_tags, self.signed_headers
        );
        let input = signing_input(&format!("{unsigned}\r\n{message}"), &format!("{unsigned}\r\n"));
        let signature = key.sign(&digest(&SHA256, input.as_bytes())).expect("a signature");
        format!("{unsigned}{}\r\n{message}", STANDARD.encode(signature))
    }
}

pub(crate) fn header(raw: &str, canonicalization: Canonicalization) -> String {
    let raw = raw.strip_suffix("\r\n").unwrap_or(raw);
    if canonicalization == Canonicalization::Simple {
        return format!("{raw}\r\n");
    }

    let (name, value) = raw.split_once(':').expect("a header field");
    let value = collapse_blanks(&value.replace("\r\n", ""));
    format!("{}:{}\r\n", name.trim_matches([' ', '\t']).to_lowercase(), value.trim_matches(' '))
}

pub(crate) fn body(body: &str, canonicalization: Canonicalization) -> String {
    let is_relaxed = canonicalization == Canonicalization::Relaxed;
    let mut lines: Vec<String> = body.split("\r\n").map(str::to_owned).collect();
    if is_relaxed {
        lines = lines.iter().map(|line| collapse_blanks(line).trim_end_matches(' ').to_owned()).collect();
    }

    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }

    match lines.is_empty() {
        true if is_relaxed => String::new(),
        true => "\r\n".to_owned(),
        false => lines.join("\r\n") + "\r\n",
    }
}

fn collapse_blanks(text: &str) -> String {
    let mut collapsed = String::new();
    for character in text.chars() {
        let character = if character == '\t' { ' ' } else { character };
        if character != ' ' || !collapsed.ends_with(' ') {
            collapsed.push(character);
        }
    }

    collapsed
}

pub(crate) fn split(message: &str) -> (Vec<Field>, String) {
    let (head, body) = match message.split_once("\r\n\r\n") {
        Some((head, body)) => (head, body),
        None => (message.trim_end_matches("\r\n"), ""),
    };
    let mut fields: Vec<String> = Vec::new();
    for line in head.split("\r\n") {
        match fields.last_mut() {
            Some(field) if line.starts_with([' ', '\t']) => {
                field.push_str(line);
                field.push_str("\r\n");
            }
            _ => fields.push(format!("{line}\r\n")),
        }
    }

    let fields = fields
        .into_iter()
        .map(|raw| {
            let name = raw.split(':').next().unwrap_or_default().trim().to_lowercase();
            Field { raw, name }
        })
        .collect();
    (fields, body.to_owned())
}

pub(crate) fn tags(signature_field: &str) -> BTreeMap<String, String> {
    let (_, value) = signature_field.split_once(':').expect("a header field");
    value
        .split(';')
        .filter_map(|part| part.split_once('='))
        .map(|(name, value)| (name.trim().to_owned(), value.split_ascii_whitespace().collect()))
        .collect()
}

pub(crate) fn signing_input(message: &str, signature_field: &str) -> String {
    let tags = tags(signature_field);
    let canonicalization = canonicalization_of(&tags, 0);
    let (fields, _) = split(message);
    let mut unused: Vec<&Field> = fields.iter().filter(|field| field.raw != signature_field).collect();
    let mut input = String::new();
    for name in tags["h"].to_lowercase().split(':') {
        if let Some(index) = unused.iter().rposition(|field| field.name == name) {
            input.push_str(&header(&unused.remove(index).raw, canonicalization));
        }
    }

    let last = header(&without_signature_value(signature_field), canonicalization);
    input.push_str(last.trim_end_matches("\r\n"));
    input
}

fn without_signature_value(signature_field: &str) -> String {
    let parts = signature_field.split(';').map(|part| match part.split_once('=') {
        Some((name, _)) if name.trim() == "b" => format!("{name}="),
        _ => part.to_owned(),
    });
    parts.collect::<Vec<_>>().join(";")
}

fn canonicalization_of(tags: &BTreeMap<String, String>, index: usize) -> Canonicalization {
    let name = tags.get("c").and_then(|names| names.split('/').nth(index));
    name.and_then(Canonicalization::parse).unwrap_or_default()
}

fn hash_of_body(text: &str, canonicalization: Canonicalization, length: Option<usize>) -> String {
    let body = body(text, canonicalization);
    let covered = &body.as_bytes()[..length.unwrap_or(body.len()).min(body.len())];
    sha256_base64(covered)
}

pub(crate) fn sha256_base64(data: &[u8]) -> String {
    STANDARD.encode(digest(&SHA256, data))
}

pub(crate) fn expected_signature(message: &str, signature_field: &str, key: &SigningKey) -> String {
    let input = signing_input(message, signature_field);
    STANDARD.encode(key.sign(&digest(&SHA256, input.as_bytes())).expect("a signature"))
}

pub(crate) fn verify(message: &str, key: &SigningKey) -> Vec<bool> {
    let public_key = key.public_key().expect("a public key");
    let public_key = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public_key);
    let (fields, text) = split(message);
    let signatures = fields.iter().filter(|field| field.name == "dkim-signature");
    signatures
        .map(|field| {
            let tags = tags(&field.raw);
            let length = tags.get("l").and_then(|length| length.parse().ok());
            let signature = STANDARD.decode(&tags["b"]).unwrap_or_default();
            tags["bh"] == hash_of_body(&text, canonicalization_of(&tags, 1), length)
                && public_key.verify(signing_input(message, &field.raw).as_bytes(), &signature).is_ok()
        })
        .collect()
}
